//! Translating a whole subtitle track ahead of playback.
//!
//! mpv only exposes the line on screen, so translating line by line means
//! every translation arrives late and without context. When the track comes
//! from a file or URL (external subtitles, ani-cli, downloads), a background
//! worker reads all of it, works out its language once from many lines, and
//! translates from the playhead onwards: DeepL in batches with the
//! surrounding lines as context, Apple line by line. Results are saved per
//! track, so watching again costs nothing.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::deepl;
use crate::subtitles::{self, Cue};
use crate::translate::{self, Outcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Apple,
    DeepL,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Apple, Provider::DeepL];

    pub fn key(self) -> &'static str {
        match self {
            Provider::Apple => "apple",
            Provider::DeepL => "deepl",
        }
    }

    pub fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == v)
    }
}

#[derive(Debug, Clone)]
pub struct Params {
    pub provider: Provider,
    pub deepl_key: String,
    /// Language of the track ("ja"), or "" to detect it from the track.
    pub source: String,
    /// Apple's target code ("en", "zh-Hans").
    pub target: String,
    /// DeepL's target code ("EN-US").
    pub deepl_target: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    DeepL(deepl::Error),
    Apple(Outcome),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The track's language, worked out from many lines.
    Language(String),
    /// Translated lines: (original, translation), originals as in the file.
    Lines(Vec<(String, String)>),
    /// The translator can't go on; the caller falls back or shows originals.
    Failed(Failure),
    /// The file couldn't be read or has no lines: translate line by line instead.
    Unreadable,
}

/// Lines from the file and from mpv's `sub-text` match after this.
pub fn norm(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A running read-ahead. Dropping it stops the worker.
pub struct ReadAhead {
    cancel: Arc<AtomicBool>,
    /// Playback position (subtitle time, f64 bits) to translate from.
    focus: Arc<AtomicU64>,
}

impl ReadAhead {
    pub fn set_focus(&self, time: f64) {
        self.focus.store(time.to_bits(), Ordering::Relaxed);
    }
}

impl Drop for ReadAhead {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Starts translating the subtitles at `source` (a path or an http(s) URL).
/// `on_event` runs on the worker thread.
pub fn start(
    source: String,
    params: Params,
    cache_dir: PathBuf,
    time: f64,
    on_event: impl Fn(Event) + Send + 'static,
) -> ReadAhead {
    let cancel = Arc::new(AtomicBool::new(false));
    let focus = Arc::new(AtomicU64::new(time.to_bits()));
    let job = ReadAhead { cancel: Arc::clone(&cancel), focus: Arc::clone(&focus) };
    std::thread::Builder::new()
        .name("vega-translate".into())
        .spawn(move || run(&source, params, &cache_dir, &cancel, &focus, &on_event))
        .ok();
    job
}

/// The bytes of a subtitle file, from a path or an http(s) URL.
pub fn read_source(source: &str) -> Option<Vec<u8>> {
    if source.starts_with("http://") || source.starts_with("https://") {
        let out = std::process::Command::new("/usr/bin/curl")
            .args(["-sSL", "--max-time", "30", "--max-filesize", "10000000", "--fail", source])
            .output()
            .ok()?;
        out.status.success().then_some(out.stdout)
    } else {
        let path = source.strip_prefix("file://").unwrap_or(source);
        fs::read(path).ok()
    }
}

/// FNV-1a, for cache file names.
fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

fn cache_path(dir: &Path, source: &str, params: &Params) -> PathBuf {
    let target = match params.provider {
        Provider::Apple => params.target.as_str(),
        Provider::DeepL => params.deepl_target.as_str(),
    };
    dir.join(format!("{:016x}.tsv", hash(&format!("{source}\n{}\n{target}", params.provider.key()))))
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

pub fn load_cache(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(a, b)| (unescape(a), unescape(b)))
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        .collect()
}

fn append_cache(path: &Path, lines: &[(String, String)]) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) else { return };
    let text: String = lines.iter().map(|(a, b)| format!("{}\t{}\n", escape(a), escape(b))).collect();
    let _ = file.write_all(text.as_bytes());
}

/// Keeps the cache folder from growing forever: the newest `keep` files stay.
fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> =
        entries.filter_map(Result::ok).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if files.len() <= keep {
        return;
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (_, path) in files.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

/// The language of a track, from up to 80 of its lines.
pub fn detect_track_language(cues: &[Cue]) -> String {
    let sample: Vec<&str> = cues.iter().take(80).map(|c| c.text.as_str()).collect();
    translate::detect_language(&sample.join("\n"))
}

/// Index of the first line, at or after the one at `time`, still to translate;
/// then the earliest one left.
fn next_index(cues: &[Cue], done: &[bool], time: f64) -> Option<usize> {
    let from = subtitles::cue_at(cues, time).unwrap_or(0);
    (from..cues.len()).chain(0..from).find(|&i| !done[i])
}

fn run(
    source: &str,
    mut params: Params,
    cache_dir: &Path,
    cancel: &AtomicBool,
    focus: &AtomicU64,
    on_event: &impl Fn(Event),
) {
    let cues = read_source(source).map(|b| subtitles::parse(&subtitles::decode(&b))).unwrap_or_default();
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    if cues.is_empty() {
        on_event(Event::Unreadable);
        return;
    }
    if params.source.is_empty() {
        params.source = detect_track_language(&cues);
        if !params.source.is_empty() {
            on_event(Event::Language(params.source.clone()));
        }
    }
    let base = |c: &str| c.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    if !params.source.is_empty() && base(&params.source) == base(&params.target) {
        return; // Already in the wanted language.
    }

    let cache = cache_path(cache_dir, source, &params);
    let cached = load_cache(&cache);
    let known: HashSet<String> = cached.iter().map(|(a, _)| norm(a)).collect();
    if !cached.is_empty() {
        on_event(Event::Lines(cached));
    } else {
        prune(cache_dir, 300);
    }
    let mut done: Vec<bool> = cues.iter().map(|c| known.contains(&norm(&c.text))).collect();

    let mut busy_retries = 0;
    while !cancel.load(Ordering::Relaxed) {
        let time = f64::from_bits(focus.load(Ordering::Relaxed));
        let Some(first) = next_index(&cues, &done, time) else { return };
        // A run of consecutive lines still to translate, starting at `first`.
        let limit = if params.provider == Provider::DeepL { deepl::BATCH } else { 4 };
        let batch: Vec<usize> = (first..cues.len()).take_while(|&i| !done[i]).take(limit).collect();
        let texts: Vec<String> = batch.iter().map(|&i| cues[i].text.clone()).collect();
        let result = match params.provider {
            Provider::DeepL => {
                let before = first.saturating_sub(8)..first;
                let after = (first + batch.len())..(first + batch.len() + 4).min(cues.len());
                let context: Vec<&str> = before.chain(after).map(|i| cues[i].text.as_str()).collect();
                let source = deepl::source_code(&params.source);
                deepl::translate(
                    &params.deepl_key,
                    &texts,
                    source.as_deref(),
                    &params.deepl_target,
                    &context.join("\n"),
                )
                .map(|(t, _)| t)
                .map_err(Failure::DeepL)
            }
            Provider::Apple => {
                let mut out = Vec::new();
                let mut failure = None;
                for text in &texts {
                    match translate::translate_blocking(text, &params.source, &params.target) {
                        Outcome::Done(t) => out.push(t),
                        // One odd line: keep it as it is.
                        Outcome::Failed(_) => out.push(String::new()),
                        other => {
                            failure = Some(Failure::Apple(other));
                            break;
                        }
                    }
                }
                match failure {
                    Some(f) => Err(f),
                    None => Ok(out),
                }
            }
        };
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        match result {
            Ok(translations) => {
                busy_retries = 0;
                let lines: Vec<(String, String)> =
                    texts.into_iter().zip(translations).filter(|(_, t)| !t.is_empty()).collect();
                for &i in &batch {
                    done[i] = true;
                }
                // Mark repeats of the same line elsewhere as done too.
                let new: HashSet<String> = lines.iter().map(|(a, _)| norm(a)).collect();
                for (i, cue) in cues.iter().enumerate() {
                    if !done[i] && new.contains(&norm(&cue.text)) {
                        done[i] = true;
                    }
                }
                if !lines.is_empty() {
                    append_cache(&cache, &lines);
                    on_event(Event::Lines(lines));
                }
            }
            Err(Failure::DeepL(deepl::Error::Busy)) if busy_retries < 5 => {
                busy_retries += 1;
                std::thread::sleep(Duration::from_secs(2 * busy_retries));
            }
            Err(Failure::DeepL(deepl::Error::Other(e))) => {
                // A bad batch shouldn't stop the rest; skip it.
                eprintln!("vega: DeepL: {e}");
                for &i in &batch {
                    done[i] = true;
                }
            }
            Err(failure) => {
                on_event(Event::Failed(failure));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(start: f64, text: &str) -> Cue {
        Cue { start, end: start + 1.0, text: text.into() }
    }

    #[test]
    fn normalizes_lines() {
        assert_eq!(norm("  Why\nnot?  "), "Why not?");
    }

    #[test]
    fn cache_round_trip() {
        let dir = std::env::temp_dir().join(format!("vega-tcache-{}", std::process::id()));
        let path = dir.join("x.tsv");
        let lines = vec![("a\tb\nc\\".to_owned(), "x".to_owned()), ("d".to_owned(), "y\nz".to_owned())];
        append_cache(&path, &lines);
        assert_eq!(load_cache(&path), lines);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn translates_from_the_playhead() {
        let cues = vec![cue(0.0, "a"), cue(10.0, "b"), cue(20.0, "c")];
        let mut done = vec![false; 3];
        assert_eq!(next_index(&cues, &done, 12.0), Some(1));
        done[1] = true;
        done[2] = true;
        assert_eq!(next_index(&cues, &done, 12.0), Some(0));
        done[0] = true;
        assert_eq!(next_index(&cues, &done, 12.0), None);
    }

    #[test]
    fn cache_depends_on_target_and_provider() {
        let p = |provider, target: &str| Params {
            provider,
            deepl_key: String::new(),
            source: String::new(),
            target: target.into(),
            deepl_target: target.to_uppercase(),
        };
        let dir = Path::new("/c");
        assert_ne!(cache_path(dir, "s", &p(Provider::Apple, "en")), cache_path(dir, "s", &p(Provider::Apple, "es")));
        assert_ne!(cache_path(dir, "s", &p(Provider::Apple, "en")), cache_path(dir, "s", &p(Provider::DeepL, "en")));
    }
}
