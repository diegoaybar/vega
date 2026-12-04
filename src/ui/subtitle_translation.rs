//! Translated subtitles, as part of the controller.
//!
//! Reads `sub-text`, translates it (Apple on the Mac, or DeepL) and draws the
//! result through an mpv OSD overlay styled like Vega's subtitles; mpv's own
//! rendering of the track is hidden meanwhile. Tracks that come from a file
//! or URL are translated ahead of playback by `crate::translation`.

use objc2_foundation::{NSLocale, NSString, NSURL};

use super::{ActionKind, Controller};
use crate::deepl;
use crate::i18n::{tr, trf, T};
use crate::mpv::Value;
use crate::settings::{Provider, Settings, TranslateMode};
use crate::sys::main_async;
use crate::translate::{self, Outcome};
use crate::translation::{self, norm, Event, Failure};
use crate::ui::settings_window::SettingsTab;

pub const PROP_SUB_TEXT: u64 = 100;
pub const PROP_TRACKS: u64 = 102;
pub const PROP_SID: u64 = 103;

const OVERLAY_ID: &str = "4711";
const OSD_HEIGHT: f64 = 720.0;
const SUB_MARGIN: f64 = 34.0;
const LANGUAGE_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.Localization-Settings.extension";

#[derive(Default)]
pub struct SubtitleTranslation {
    sub_text: String,
    /// mpv's own subtitle rendering is hidden while translations are drawn.
    hid_subs: bool,
    /// Text currently drawn in the OSD overlay.
    overlay: Option<String>,
    pending: Option<String>,
    /// Translation can't work for this track (no pack / old macOS); show originals.
    blocked: bool,
    /// Translates the whole track ahead of playback when it comes from a file or URL.
    read_ahead: Option<translation::ReadAhead>,
    /// What the read-ahead was started for; when it changes, it starts over.
    read_ahead_key: String,
    /// The track's language: from its metadata, or worked out from many lines.
    track_language: String,
    /// Lines seen so far, to work out the language of a track with no file.
    seen: String,
    /// The last lines shown, sent to DeepL as context.
    recent: Vec<String>,
    /// DeepL failed (key, quota, offline): Apple translates for the rest of the session.
    deepl_off: bool,
    pub translations: translate::Cache,
    /// Languages worked out for external subtitle files that don't say:
    /// file → code, "" while still reading.
    file_languages: std::collections::HashMap<String, String>,
}

struct SubTrack {
    id: i64,
    lang: String,
    /// Path or URL of an external track.
    file: Option<String>,
}

/// mpv track languages are often ISO 639-2; Translation wants 639-1.
pub fn translation_language(code: &str) -> String {
    translate::short_language(code)
}

/// "es-PE" → "es", but keep Chinese scripts ("zh-Hans").
fn target_language(code: &str) -> String {
    let mut parts = code.split(['-', '_']);
    let base = parts.next().unwrap_or("en");
    match (base, parts.next()) {
        ("zh", Some(script)) if script.len() == 4 => format!("zh-{script}"),
        _ => base.to_owned(),
    }
}

fn ass_escape(text: &str) -> String {
    text.replace('\\', "\\\u{200B}").replace('{', "\\{").replace('}', "\\}").replace('\n', "\\N")
}

fn ass_color(hex: &str) -> String {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 {
        return "&HFFFFFF&".into();
    }
    format!("&H{}{}{}&", &h[4..6], &h[2..4], &h[0..2])
}

/// ASS event text for the translated subtitle, styled like Vega's subtitles.
pub fn overlay_ass(translated: &str, original: Option<&str>, s: &Settings, res_x: f64) -> String {
    let y = OSD_HEIGHT * s.sub_position as f64 / 100.0 - SUB_MARGIN;
    let mut out = format!(
        "{{\\an2\\pos({:.0},{:.0})\\fn{}\\fs{}\\b{}\\bord{:.1}\\shad1\\1c{}\\3c&H000000&\\4c&H000000&\\4a&H80&}}{}",
        res_x / 2.0,
        y,
        s.sub_font,
        s.sub_size,
        u8::from(s.sub_bold),
        if s.sub_background { 0.0 } else { s.sub_outline },
        ass_color(&s.sub_color),
        ass_escape(translated)
    );
    if let Some(original) = original.filter(|o| !o.trim().is_empty()) {
        let small = (s.sub_size as f64 * 0.72).round();
        out.push_str(&format!("\\N{{\\fs{small}\\1a&H40&\\b0}}{}", ass_escape(original)));
    }
    out
}

impl Controller {
    pub(super) fn translation_property(&self, id: u64, value: &Value) -> bool {
        match id {
            PROP_SUB_TEXT => {
                let text = value.as_str().unwrap_or("").to_owned();
                {
                    let mut t = self.translation.borrow_mut();
                    if t.sub_text == text {
                        return true;
                    }
                    let line = text.trim();
                    if !line.is_empty() {
                        if t.track_language.is_empty() && t.seen.len() < 4000 {
                            t.seen.push_str(line);
                            t.seen.push('\n');
                        }
                        t.recent.push(line.to_owned());
                        if t.recent.len() > 4 {
                            t.recent.remove(0);
                        }
                    }
                    t.sub_text = text;
                }
                self.refresh_translation();
            }
            PROP_TRACKS => {
                self.detect_subtitle_languages();
                self.refresh_subtitle_translation();
            }
            PROP_SID => self.refresh_subtitle_translation(),
            _ => return false,
        }
        true
    }

    fn sub_tracks(&self) -> Vec<SubTrack> {
        let count = self.mpv.get_i64("track-list/count").unwrap_or(0);
        (0..count)
            .filter_map(|i| {
                let p = |f: &str| format!("track-list/{i}/{f}");
                if self.mpv.get_string(&p("type")).as_deref() != Some("sub") {
                    return None;
                }
                Some(SubTrack {
                    id: self.mpv.get_i64(&p("id")).unwrap_or(0),
                    lang: self.mpv.get_string(&p("lang")).unwrap_or_default(),
                    file: self.mpv.get_string(&p("external-filename")).filter(|f| !f.is_empty()),
                })
            })
            .collect()
    }

    /// Reads external subtitle files that don't name their language and works
    /// it out from their lines, so the subtitle menu can show "English"
    /// rather than a file name.
    fn detect_subtitle_languages(&self) {
        for track in self.sub_tracks() {
            let Some(file) = track.file else { continue };
            if !translate::short_language(&track.lang).is_empty()
                || self.translation.borrow().file_languages.contains_key(&file)
            {
                continue;
            }
            self.translation.borrow_mut().file_languages.insert(file.clone(), String::new());
            std::thread::spawn(move || {
                let cues = translation::read_source(&file)
                    .map(|b| crate::subtitles::parse(&crate::subtitles::decode(&b)))
                    .unwrap_or_default();
                let language = translation::detect_track_language(&cues);
                main_async(move || {
                    crate::ui::with_controller(|c| {
                        c.translation.borrow_mut().file_languages.insert(file, language);
                    })
                });
            });
        }
    }

    /// The language detected for an external subtitle file, if known.
    pub(super) fn file_language(&self, file: &str) -> Option<String> {
        self.translation.borrow().file_languages.get(file).filter(|l| !l.is_empty()).cloned()
    }

    fn track_id(&self, property: &str) -> Option<i64> {
        self.mpv.get_string(property).and_then(|v| v.parse().ok())
    }

    /// Hides mpv's subtitles while translating and (re)starts the read-ahead.
    pub(super) fn refresh_subtitle_translation(&self) {
        let translating = self.settings.borrow().translate != TranslateMode::Off;
        let was = std::mem::replace(&mut self.translation.borrow_mut().hid_subs, translating);
        if was != translating {
            self.mpv.set_bool("sub-visibility", !translating);
        }
        self.restart_read_ahead();
        self.refresh_translation();
    }

    /// Apple's target language ("en") and DeepL's ("EN-GB").
    fn translation_targets(&self) -> (String, String) {
        let preferred: Vec<String> = NSLocale::preferredLanguages().iter().map(|l| l.to_string()).collect();
        let resolved = translate::resolve_target(&self.settings.borrow().translate_to, &preferred);
        let region = preferred
            .first()
            .and_then(|l| l.split(['-', '_']).nth(1).filter(|r| r.len() == 2).map(str::to_owned))
            .unwrap_or_default();
        (target_language(&resolved), deepl::target_code(&resolved, &region))
    }

    /// The DeepL key when DeepL translates; None when Apple does.
    fn deepl_key(&self) -> Option<String> {
        let s = self.settings.borrow();
        let key = s.deepl_key.trim();
        (s.translate_provider == Provider::DeepL && !key.is_empty() && !self.translation.borrow().deepl_off)
            .then(|| key.to_owned())
    }

    /// Playback time in the subtitle file's clock.
    fn subtitle_time(&self) -> f64 {
        self.mpv.get_f64("time-pos").unwrap_or(0.0) - self.mpv.get_f64("sub-delay").unwrap_or(0.0)
    }

    /// Starts translating the main subtitle track ahead of playback, or
    /// starts over when the track, the language or the translator changed.
    pub(super) fn restart_read_ahead(&self) {
        let mode = self.settings.borrow().translate;
        let sid = self.track_id("sid");
        let track = sid.and_then(|id| self.sub_tracks().into_iter().find(|t| t.id == id));
        let lang = track.as_ref().map(|t| translation_language(&t.lang)).unwrap_or_default();
        let file = track.as_ref().and_then(|t| t.file.clone());
        let api_key = self.deepl_key();
        let (target, deepl_target) = self.translation_targets();
        let id = if mode == TranslateMode::Off || sid.is_none() {
            String::new()
        } else {
            format!(
                "{}\n{}\n{lang}\n{target}\n{deepl_target}\n{}",
                sid.unwrap_or(0),
                file.as_deref().unwrap_or(""),
                api_key.is_some()
            )
        };
        {
            let mut l = self.translation.borrow_mut();
            if l.read_ahead_key == id {
                return;
            }
            l.read_ahead = None;
            l.read_ahead_key = id.clone();
            l.track_language = lang.clone();
            l.seen.clear();
            l.recent.clear();
            l.pending = None;
            l.blocked = false;
        }
        let Some(file) = file.filter(|_| !id.is_empty()) else { return };
        let provider = if api_key.is_some() { translation::Provider::DeepL } else { translation::Provider::Apple };
        if provider == translation::Provider::Apple && !translate::available() {
            return;
        }
        let params = translation::Params {
            provider,
            deepl_key: api_key.unwrap_or_default(),
            source: lang,
            target,
            deepl_target,
        };
        let job = translation::start(
            file,
            params,
            self.paths.data_dir.join("translations"),
            self.subtitle_time(),
            move |event| {
                let id = id.clone();
                main_async(move || crate::ui::with_controller(|c| c.read_ahead_event(&id, event)));
            },
        );
        self.translation.borrow_mut().read_ahead = Some(job);
    }

    fn read_ahead_event(&self, id: &str, event: Event) {
        if self.translation.borrow().read_ahead_key != id {
            return; // From a job that was replaced.
        }
        match event {
            Event::Language(lang) => self.translation.borrow_mut().track_language = lang,
            Event::Lines(lines) => {
                let current = norm(&self.translation.borrow().sub_text);
                let mut shown = false;
                {
                    let mut l = self.translation.borrow_mut();
                    for (original, translated) in lines {
                        let key = norm(&original);
                        shown |= key == current;
                        l.translations.insert(key, translated);
                    }
                }
                if shown {
                    self.refresh_translation();
                }
            }
            Event::Unreadable => {
                self.translation.borrow_mut().read_ahead = None;
                self.refresh_translation();
            }
            Event::Failed(failure) => {
                self.translation.borrow_mut().read_ahead = None;
                self.translation_failed(failure);
            }
        }
    }

    fn refresh_translation(&self) {
        let mode = self.settings.borrow().translate;
        let line = self.translation.borrow().sub_text.trim().to_owned();
        if mode == TranslateMode::Off || line.is_empty() {
            self.draw_overlay(None, None);
            return;
        }
        let key = norm(&line);
        if let Some(job) = self.translation.borrow().read_ahead.as_ref() {
            job.set_focus(self.subtitle_time());
        }
        let cached = self.translation.borrow().translations.get(&key).map(str::to_owned);
        if let Some(done) = cached {
            let original = (mode == TranslateMode::Both && norm(&done) != key).then_some(line.as_str());
            self.draw_overlay(Some(&done), original);
            return;
        }
        // Until the translation arrives, show this line as it is, never the last one's translation.
        self.draw_overlay(Some(&line), None);
        let waiting = {
            let l = self.translation.borrow();
            l.blocked || l.read_ahead.is_some() || l.pending.as_deref() == Some(key.as_str())
        };
        if !waiting {
            self.translate_line(line, key);
        }
    }

    /// The track's language, once enough lines were seen to tell; "" until then.
    fn line_source(&self) -> String {
        let mut l = self.translation.borrow_mut();
        if l.track_language.is_empty() && l.seen.chars().count() >= 80 {
            let lang = translate::detect_language(&l.seen);
            l.track_language = lang;
        }
        l.track_language.clone()
    }

    /// Translates the line on screen on its own, for tracks with no file to read ahead.
    fn translate_line(&self, line: String, key: String) {
        let (target, deepl_target) = self.translation_targets();
        let source = self.line_source();
        let base = |c: &str| c.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
        if !source.is_empty() && base(&source) == base(&target) {
            return; // Already in the wanted language.
        }
        self.translation.borrow_mut().pending = Some(key.clone());
        if let Some(api_key) = self.deepl_key() {
            let context = self.translation.borrow().recent.join("\n");
            let source = deepl::source_code(&source);
            std::thread::spawn(move || {
                let result = deepl::translate(&api_key, &[line], source.as_deref(), &deepl_target, &context)
                    .map(|(t, _)| t.into_iter().next().unwrap_or_default())
                    .map_err(Failure::DeepL);
                main_async(move || crate::ui::with_controller(|c| c.line_translated(key, result, true)));
            });
        } else {
            // With no track language yet, Apple guesses from this line alone: a
            // wrong guess only affects this line.
            let track_level = !source.is_empty();
            translate::translate(&line, &source, &target, move |outcome| {
                let result = match outcome {
                    Outcome::Done(t) => Ok(t),
                    other => Err(Failure::Apple(other)),
                };
                crate::ui::with_controller(|c| c.line_translated(key, result, track_level));
            });
        }
    }

    fn line_translated(&self, key: String, result: Result<String, Failure>, track_level: bool) {
        {
            let mut l = self.translation.borrow_mut();
            if l.pending.as_deref() == Some(key.as_str()) {
                l.pending = None;
            }
        }
        match result {
            Ok(text) if !text.trim().is_empty() => self.translation.borrow_mut().translations.insert(key.clone(), text),
            Ok(_) => {}
            Err(Failure::Apple(Outcome::Failed(e))) => eprintln!("vega: translation failed: {e}"),
            Err(Failure::DeepL(e @ (deepl::Error::Busy | deepl::Error::Other(_)))) => {
                eprintln!("vega: DeepL: {e:?}")
            }
            Err(Failure::Apple(Outcome::NeedsDownload(_) | Outcome::Unsupported(_))) if !track_level => {
                // A guess from one short line; leave this line as it is.
                self.translation.borrow_mut().translations.insert(key.clone(), key.clone());
            }
            Err(failure) => self.translation_failed(failure),
        }
        if norm(&self.translation.borrow().sub_text) == key {
            self.refresh_translation();
        }
    }

    /// The translator can't go on: DeepL hands over to Apple, Apple shows originals.
    fn translation_failed(&self, failure: Failure) {
        match failure {
            Failure::DeepL(error) => {
                let message = match error {
                    deepl::Error::Rejected => T::DeepLRejected,
                    deepl::Error::Quota => T::DeepLQuota,
                    deepl::Error::Unsupported(_) => T::DeepLUnsupported,
                    deepl::Error::Network(_) => T::DeepLOffline,
                    deepl::Error::Busy | deepl::Error::Other(_) => return,
                };
                {
                    let mut l = self.translation.borrow_mut();
                    l.deepl_off = true;
                    l.read_ahead_key.clear();
                    l.pending = None;
                }
                self.show_toast(tr(message), 6.0);
                if error == deepl::Error::Rejected || error == deepl::Error::Quota {
                    self.show_action_button(
                        tr(T::OpenTranslationTab),
                        ActionKind::OpenSettings(SettingsTab::Translation),
                        12.0,
                    );
                }
                self.restart_read_ahead();
                self.refresh_translation();
            }
            Failure::Apple(outcome) => {
                self.translation.borrow_mut().blocked = true;
                match outcome {
                    Outcome::NeedsDownload(pair) => {
                        self.show_toast(&trf(T::TranslationDownload, &pair.replace('>', " → ")), 6.0);
                        self.show_action_button(
                            tr(T::OpenTranslationSettings),
                            ActionKind::OpenUrl(LANGUAGE_SETTINGS_URL.into()),
                            12.0,
                        );
                    }
                    Outcome::Unsupported(pair) => {
                        self.show_toast(&trf(T::TranslationUnsupported, &pair.replace('>', " → ")), 5.0)
                    }
                    Outcome::Unavailable => self.show_toast(tr(T::TranslationNeedsMacos), 5.0),
                    Outcome::Done(_) | Outcome::Failed(_) => {}
                }
                self.refresh_translation();
            }
        }
    }

    fn draw_overlay(&self, text: Option<&str>, original: Option<&str>) {
        let wanted = text.map(|t| format!("{t}\u{0}{}", original.unwrap_or("")));
        if self.translation.borrow().overlay == wanted {
            return;
        }
        match text {
            Some(t) => {
                let b = self.root.bounds();
                let aspect = if b.size.height > 0.0 { b.size.width / b.size.height } else { 16.0 / 9.0 };
                let res_x = (OSD_HEIGHT * aspect).round();
                let data = overlay_ass(t, original, &self.settings.borrow(), res_x);
                self.command(&[
                    "osd-overlay",
                    OVERLAY_ID,
                    "ass-events",
                    &data,
                    &res_x.to_string(),
                    "720",
                    "0",
                    "no",
                    "no",
                ]);
                self.translation.borrow_mut().overlay = wanted;
            }
            None => {
                self.command(&["osd-overlay", OVERLAY_ID, "none", ""]);
                self.translation.borrow_mut().overlay = None;
            }
        }
    }

    /// The window changed shape: the overlay's coordinate space must follow.
    pub(super) fn relayout_overlay(&self) {
        let shown = self.translation.borrow_mut().overlay.take();
        if let Some(shown) = shown {
            let (t, o) = shown.split_once('\u{0}').unwrap_or((&shown, ""));
            let (t, o) = (t.to_owned(), o.to_owned());
            self.draw_overlay(Some(&t), (!o.is_empty()).then_some(o.as_str()));
        }
    }

    pub(super) fn apply_translation_settings(&self, previous: &Settings) {
        let next = self.settings.borrow().clone();
        if previous.translate_to != next.translate_to
            || previous.translate != next.translate
            || previous.translate_provider != next.translate_provider
            || previous.deepl_key != next.deepl_key
        {
            {
                let mut t = self.translation.borrow_mut();
                t.translations.clear();
                t.blocked = false;
                t.pending = None;
                t.deepl_off = false;
                t.read_ahead_key.clear();
            }
            translate::reset();
            self.draw_overlay(None, None);
        }
        self.refresh_subtitle_translation();
        if previous.sub_font != next.sub_font
            || previous.sub_size != next.sub_size
            || previous.sub_color != next.sub_color
            || previous.sub_position != next.sub_position
        {
            self.relayout_overlay();
        }
    }

    pub(crate) fn open_url(&self, url: &str) {
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
            objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }

    pub(super) fn toggle_translate(&self) {
        let mut next = self.settings.borrow().clone();
        next.translate = if next.translate == TranslateMode::Off { TranslateMode::Replace } else { TranslateMode::Off };
        if let Err(e) = next.save(&self.paths.config_dir) {
            eprintln!("vega: could not save settings: {e}");
        }
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.sync_translation(&next);
        }
        let previous = self.settings.replace(next);
        self.apply_translation_settings(&previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        assert_eq!(translation_language("eng"), "en");
        assert_eq!(translation_language("ja"), "ja");
        assert_eq!(translation_language("und"), "");
        assert_eq!(target_language("es-PE"), "es");
        assert_eq!(target_language("zh-Hant-TW"), "zh-Hant");
    }

    #[test]
    fn overlay_is_styled_and_escaped() {
        let s = Settings::default();
        let ass = overlay_ass("Hola {mundo}\nadiós", Some("Hello"), &s, 1280.0);
        assert!(ass.starts_with("{\\an2\\pos(640,686)\\fnHelvetica Neue\\fs46\\b1"));
        assert!(ass.contains("Hola \\{mundo\\}\\Nadiós"));
        assert!(ass.contains("\\1c&HFFFFFF&"));
        assert!(ass.ends_with("\\b0}Hello"));
        assert_eq!(ass_color("#FFCC00"), "&H00CCFF&");
    }
}
