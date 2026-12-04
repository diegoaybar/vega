//! On-device subtitle translation through Apple's Translation framework
//! (see swift/Translate.swift). Results are cached per line and delivered on
//! the main thread.

use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::sys::main_async;

extern "C" {
    fn vega_translation_available() -> i32;
    fn vega_translate(
        id: u64,
        text: *const c_char,
        source: *const c_char,
        target: *const c_char,
        callback: extern "C" fn(u64, i32, *const c_char),
    );
    fn vega_translation_reset();
    fn vega_detect_language(text: *const c_char) -> *mut c_char;
    fn vega_free_string(s: *mut c_char);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(String),
    /// The language pair is supported but its pack is not installed. Holds "source>target".
    NeedsDownload(String),
    Unsupported(String),
    Unavailable,
    Failed(String),
}

type Reply = Box<dyn FnOnce(Outcome) + Send>;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static PENDING: Mutex<Option<HashMap<u64, Reply>>> = Mutex::new(None);

extern "C" fn on_translated(id: u64, status: i32, text: *const c_char) {
    let text =
        if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() };
    let outcome = match status {
        0 => Outcome::Done(text),
        1 => Outcome::NeedsDownload(text),
        2 => Outcome::Unsupported(text),
        3 => Outcome::Unavailable,
        _ => Outcome::Failed(text),
    };
    let reply = PENDING.lock().ok().and_then(|mut p| p.as_mut().and_then(|m| m.remove(&id)));
    if let Some(reply) = reply {
        reply(outcome);
    }
}

pub fn available() -> bool {
    unsafe { vega_translation_available() == 1 }
}

/// Forgets cached sessions so newly installed language packs are picked up.
pub fn reset() {
    unsafe { vega_translation_reset() };
}

/// Translates on a background thread and runs `done` on the main thread.
/// An empty `source` means "detect".
pub fn translate(text: &str, source: &str, target: &str, done: impl FnOnce(Outcome) + Send + 'static) {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let reply: Reply = Box::new(move |outcome| main_async(move || done(outcome)));
    if let Ok(mut pending) = PENDING.lock() {
        pending.get_or_insert_with(HashMap::new).insert(id, reply);
    }
    let c = |s: &str| CString::new(s.replace('\0', "")).unwrap_or_default();
    let (text, source, target) = (c(text), c(source), c(target));
    unsafe { vega_translate(id, text.as_ptr(), source.as_ptr(), target.as_ptr(), on_translated) };
}

/// Like `translate`, but waits for the answer on the calling (background) thread.
pub fn translate_blocking(text: &str, source: &str, target: &str) -> Outcome {
    let (tx, rx) = std::sync::mpsc::channel();
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let reply: Reply = Box::new(move |outcome| {
        let _ = tx.send(outcome);
    });
    if let Ok(mut pending) = PENDING.lock() {
        pending.get_or_insert_with(HashMap::new).insert(id, reply);
    }
    let c = |s: &str| CString::new(s.replace('\0', "")).unwrap_or_default();
    let (text, source, target) = (c(text), c(source), c(target));
    unsafe { vega_translate(id, text.as_ptr(), source.as_ptr(), target.as_ptr(), on_translated) };
    rx.recv_timeout(std::time::Duration::from_secs(30))
        .unwrap_or_else(|_| Outcome::Failed("translation timed out".into()))
}

/// The dominant language of a block of text ("ja", "en", "zh-Hans"), or "".
/// Give it many lines at once: single subtitle lines are often misread.
pub fn detect_language(text: &str) -> String {
    let Ok(text) = CString::new(text.replace('\0', "")) else { return String::new() };
    unsafe {
        let p = vega_detect_language(text.as_ptr());
        if p.is_null() {
            return String::new();
        }
        let code = CStr::from_ptr(p).to_string_lossy().into_owned();
        vega_free_string(p);
        code
    }
}

/// mpv track languages are often ISO 639-2 ("jpn"); Apple's frameworks want
/// 639-1 ("ja"). Unknown or undetermined codes give "".
pub fn short_language(code: &str) -> String {
    // "en-US", "pt_BR" → their base language.
    let code = code.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    let short = match code.as_str() {
        "eng" => "en",
        "jpn" => "ja",
        "spa" => "es",
        "por" => "pt",
        "fre" | "fra" => "fr",
        "ger" | "deu" => "de",
        "ita" => "it",
        "rus" => "ru",
        "chi" | "zho" => "zh",
        "kor" => "ko",
        "ara" => "ar",
        "ind" => "id",
        "tha" => "th",
        "vie" => "vi",
        "tur" => "tr",
        "pol" => "pl",
        "dut" | "nld" => "nl",
        "hin" => "hi",
        "yue" => "yue",
        c if c.len() == 2 => c,
        _ => "",
    };
    short.to_owned()
}

/// Line cache with a bound so long sessions don't grow without limit.
#[derive(Default)]
pub struct Cache {
    lines: HashMap<String, String>,
}

impl Cache {
    const LIMIT: usize = 4000;

    pub fn get(&self, line: &str) -> Option<&str> {
        self.lines.get(line).map(String::as_str)
    }

    pub fn insert(&mut self, line: String, translation: String) {
        if self.lines.len() >= Self::LIMIT {
            self.lines.clear();
        }
        self.lines.insert(line, translation);
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }
}

/// Language code to translate into: the setting, or the first system language.
pub fn resolve_target(setting: &str, preferred: &[String]) -> String {
    if setting != "auto" && !setting.is_empty() {
        return setting.to_owned();
    }
    preferred.first().cloned().unwrap_or_else(|| "en".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_resolution() {
        assert_eq!(resolve_target("es", &["en-US".into()]), "es");
        assert_eq!(resolve_target("auto", &["pt-BR".into()]), "pt-BR");
        assert_eq!(resolve_target("auto", &[]), "en");
    }

    #[test]
    fn cache_is_bounded() {
        let mut cache = Cache::default();
        for i in 0..Cache::LIMIT + 1 {
            cache.insert(i.to_string(), "x".into());
        }
        assert!(cache.lines.len() <= Cache::LIMIT);
    }
}
