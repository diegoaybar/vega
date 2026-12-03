//! Subtitle translation and the Japanese study line, as part of the controller.
//!
//! * Translation reads `sub-text`, translates it on-device and draws the result
//!   through an mpv OSD overlay styled like Vega's subtitles (mpv's own
//!   rendering of that track is hidden meanwhile).
//! * The study line reads the Japanese track (usually the secondary subtitle,
//!   added by the anime plugin from Jimaku), hides mpv's rendering of it, and
//!   shows it in a clickable `StudyView` above the regular subtitles.

use std::sync::Arc;

/// The bundled extension that downloads Japanese subtitles from Jimaku.
pub(super) const ANIME: &str = "anime";

use objc2_app_kit::NSPasteboard;
use objc2_foundation::{NSLocale, NSString, NSURL};

use super::{ActionKind, Controller};
use crate::i18n::{tr, trf, T};
use crate::japanese::dict::{self, Dictionary};
use crate::japanese::romaji::has_japanese;
use crate::japanese::romaji::is_kanji;
use crate::japanese::tokenize::tokenize;
use crate::mpv::Value;
use crate::settings::{Settings, TranslateMode};
use crate::sys::main_async;
use crate::translate::{self, Outcome};
use crate::ui::review::{ReviewWindow, ANSWER_AGAIN, ANSWER_GOOD};
use crate::ui::study::StudyView;
use crate::ui::transcript::{TranscriptPanel, PANEL_W};
use crate::ui::wordcard::{Card, LineTranslation, WordPopover};
use crate::wordbook::{self, Grade, Word, Wordbook};

pub const PROP_SUB_TEXT: u64 = 100;
pub const PROP_SECONDARY_TEXT: u64 = 101;
pub const PROP_TRACKS: u64 = 102;
pub const PROP_SID: u64 = 103;
pub const PROP_SECONDARY_SID: u64 = 104;

const OVERLAY_ID: &str = "4711";
const OSD_HEIGHT: f64 = 720.0;
const SUB_MARGIN: f64 = 34.0;
const LANGUAGE_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.Localization-Settings.extension";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JapaneseSource {
    #[default]
    None,
    Primary,
    Secondary,
}

#[derive(Default)]
pub enum DictState {
    #[default]
    Idle,
    Loading,
    Ready(Arc<Dictionary>),
    Failed,
}

#[derive(Default)]
pub struct Learning {
    sub_text: String,
    secondary_text: String,
    source: JapaneseSource,
    /// We picked the secondary track, so we also clear it when study is turned off.
    managed_secondary: bool,
    hid_primary: bool,
    hid_secondary: bool,
    jp_line: String,
    popover: Option<WordPopover>,
    /// Token index of the word whose card is open.
    card_index: Option<usize>,
    /// Tab the last card was left on, so the next one opens there.
    card_tab: isize,
    resume_on_close: bool,
    /// Text currently drawn in the OSD overlay.
    overlay: Option<String>,
    overlay_lines: usize,
    pending: Option<String>,
    /// Translation can't work right now (no pack / old macOS); show originals.
    translate_blocked: bool,
    transcript: Option<TranscriptPanel>,
    /// Loaded the first time it's needed.
    wordbook: Option<Wordbook>,
    review: Option<ReviewWindow>,
    /// Words left in this review session, the current one first.
    queue: Vec<String>,
    reviewed: usize,
    revealed: bool,
    transcript_open: bool,
    pub dict: DictState,
    pub translations: translate::Cache,
}

struct SubTrack {
    id: i64,
    lang: String,
    japanese: bool,
}

fn is_japanese_track(lang: &str, title: &str) -> bool {
    let lang = lang.to_ascii_lowercase();
    let title_lower = title.to_lowercase();
    matches!(lang.as_str(), "ja" | "jp" | "jpn" | "japanese")
        || title_lower.contains("japanese")
        || title.contains("日本語")
}

/// mpv track languages are often ISO 639-2; Translation wants 639-1.
pub fn translation_language(code: &str) -> String {
    let code = code.to_ascii_lowercase();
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
        c if c.len() == 2 => c,
        _ => "",
    };
    short.to_owned()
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
    pub(super) fn learning_property(&self, id: u64, value: &Value) -> bool {
        match id {
            PROP_SUB_TEXT => {
                let text = value.as_str().unwrap_or("").to_owned();
                if self.learning.borrow().sub_text == text {
                    return true;
                }
                self.learning.borrow_mut().sub_text = text;
                self.refresh_study_line();
                self.refresh_translation();
                self.transcript_sync();
            }
            PROP_SECONDARY_TEXT => {
                let text = value.as_str().unwrap_or("").to_owned();
                if self.learning.borrow().secondary_text == text {
                    return true;
                }
                self.learning.borrow_mut().secondary_text = text;
                self.refresh_study_line();
                self.transcript_sync();
            }
            PROP_TRACKS | PROP_SID | PROP_SECONDARY_SID => {
                self.refresh_learning();
                self.transcript_reload();
            }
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
                let lang = self.mpv.get_string(&p("lang")).unwrap_or_default();
                let title = self.mpv.get_string(&p("title")).unwrap_or_default();
                Some(SubTrack {
                    id: self.mpv.get_i64(&p("id")).unwrap_or(0),
                    japanese: is_japanese_track(&lang, &title),
                    lang,
                })
            })
            .collect()
    }

    fn track_id(&self, property: &str) -> Option<i64> {
        self.mpv.get_string(property).and_then(|v| v.parse().ok())
    }

    /// Re-decides which track feeds the study line and which mpv renders.
    pub(super) fn refresh_learning(&self) {
        let (study, translating) = {
            let s = self.settings.borrow();
            (s.study, s.translate != TranslateMode::Off)
        };
        let tracks = self.sub_tracks();
        let is_jp = |id: Option<i64>| id.is_some_and(|id| tracks.iter().any(|t| t.id == id && t.japanese));
        let (sid, secondary) = (self.track_id("sid"), self.track_id("secondary-sid"));

        let mut source = JapaneseSource::None;
        if study {
            if is_jp(secondary) {
                source = JapaneseSource::Secondary;
            } else if is_jp(sid) {
                source = JapaneseSource::Primary;
            } else if let Some(jp) = tracks.iter().find(|t| t.japanese) {
                self.mpv.set_string("secondary-sid", &jp.id.to_string());
                self.learning.borrow_mut().managed_secondary = true;
                source = JapaneseSource::Secondary;
            }
        } else if std::mem::take(&mut self.learning.borrow_mut().managed_secondary) {
            self.mpv.set_string("secondary-sid", "no");
        }

        let hide_secondary = source == JapaneseSource::Secondary;
        let hide_primary = translating || source == JapaneseSource::Primary;
        let (was_secondary, was_primary) = {
            let mut l = self.learning.borrow_mut();
            l.source = source;
            (
                std::mem::replace(&mut l.hid_secondary, hide_secondary),
                std::mem::replace(&mut l.hid_primary, hide_primary),
            )
        };
        if was_secondary != hide_secondary {
            self.mpv.set_bool("secondary-sub-visibility", !hide_secondary);
        }
        if was_primary != hide_primary {
            self.mpv.set_bool("sub-visibility", !hide_primary);
        }
        self.mpv.set_string("user-data/vega/study", if study { "yes" } else { "no" });
        self.refresh_study_line();
        self.refresh_translation();
    }

    pub(super) fn has_japanese_source(&self) -> bool {
        self.learning.borrow().source != JapaneseSource::None
    }

    fn refresh_study_line(&self) {
        let line = {
            let l = self.learning.borrow();
            let text = match l.source {
                JapaneseSource::Secondary => l.secondary_text.as_str(),
                JapaneseSource::Primary => l.sub_text.as_str(),
                JapaneseSource::None => "",
            };
            if !self.settings.borrow().study || !has_japanese(text) {
                String::new()
            } else {
                text.trim().to_owned()
            }
        };
        if self.learning.borrow().jp_line == line {
            return;
        }
        let tokens = if line.is_empty() { Vec::new() } else { tokenize(&line) };
        self.study_view.set_tokens(tokens);
        self.close_word_card(false);
        self.learning.borrow_mut().jp_line = line;
        self.refresh_marks();
        self.layout_study();
    }

    /// Places the study line just above the regular subtitles.
    pub(super) fn layout_study(&self) {
        let view: &StudyView = &self.study_view;
        let b = self.video_bounds();
        let (w, h) = (b.size.width, b.size.height);
        let (size, script, position) = {
            let s = self.settings.borrow();
            (s.sub_size as f64, s.study_script, s.sub_position as f64)
        };
        let scale = h / OSD_HEIGHT;
        let jp_size = (size * scale * 0.82).clamp(14.0, 60.0);
        view.set_style(script, jp_size);
        if !view.has_text() {
            view.setHidden(true);
            return;
        }
        let bottom_lines = {
            let l = self.learning.borrow();
            if l.overlay.is_some() {
                l.overlay_lines
            } else if !l.hid_primary && !l.sub_text.trim().is_empty() {
                l.sub_text.trim().lines().count()
            } else {
                0
            }
        };
        let block = bottom_lines as f64 * size * scale * 1.22;
        let base = h * position / 100.0 - SUB_MARGIN * scale;
        let content = view.measure(w);
        let bottom = base - block - if block > 0.0 { jp_size * 0.3 } else { 0.0 };
        view.setFrame(objc2_foundation::NSRect::new(
            objc2_foundation::NSPoint::new(0.0, (bottom - content).max(0.0)),
            objc2_foundation::NSSize::new(w, content),
        ));
        view.setHidden(false);
    }

    fn refresh_translation(&self) {
        let (mode, target) = {
            let s = self.settings.borrow();
            (s.translate, s.translate_to.clone())
        };
        let line = self.learning.borrow().sub_text.trim().to_owned();
        if mode == TranslateMode::Off || line.is_empty() {
            self.draw_overlay(None, None);
            return;
        }
        if self.learning.borrow().translate_blocked {
            self.draw_overlay(Some(&line), None);
            return;
        }
        let cached = self.learning.borrow().translations.get(&line).map(str::to_owned);
        if let Some(done) = cached {
            let original = (mode == TranslateMode::Both && done != line).then_some(line.as_str());
            self.draw_overlay(Some(&done), original);
            return;
        }
        if self.learning.borrow().pending.as_deref() == Some(line.as_str()) {
            return;
        }
        self.learning.borrow_mut().pending = Some(line.clone());
        let source = self
            .track_id("sid")
            .and_then(|id| self.sub_tracks().into_iter().find(|t| t.id == id))
            .map(|t| translation_language(&t.lang))
            .unwrap_or_default();
        let preferred: Vec<String> = NSLocale::preferredLanguages().iter().map(|l| l.to_string()).collect();
        let target = target_language(&translate::resolve_target(&target, &preferred));
        let requested = line.clone();
        translate::translate(&line, &source, &target, move |outcome| {
            crate::ui::with_controller(|c| c.translation_done(requested, outcome));
        });
    }

    fn translation_done(&self, line: String, outcome: Outcome) {
        {
            let mut l = self.learning.borrow_mut();
            if l.pending.as_deref() == Some(line.as_str()) {
                l.pending = None;
            }
        }
        match outcome {
            Outcome::Done(text) => {
                self.learning.borrow_mut().translations.insert(line.clone(), text);
            }
            Outcome::NeedsDownload(pair) => {
                self.learning.borrow_mut().translate_blocked = true;
                self.show_toast(&trf(T::TranslationDownload, &pair.replace('>', " → ")), 6.0);
                self.show_action_button(
                    tr(T::OpenTranslationSettings),
                    ActionKind::OpenUrl(LANGUAGE_SETTINGS_URL.into()),
                    12.0,
                );
            }
            Outcome::Unsupported(pair) => {
                self.learning.borrow_mut().translate_blocked = true;
                self.show_toast(&trf(T::TranslationUnsupported, &pair.replace('>', " → ")), 5.0);
            }
            Outcome::Unavailable => {
                self.learning.borrow_mut().translate_blocked = true;
                self.show_toast(tr(T::TranslationNeedsMacos), 5.0);
            }
            Outcome::Failed(e) => eprintln!("vega: translation failed: {e}"),
        }
        let current = self.learning.borrow().sub_text.trim() == line;
        if current {
            self.refresh_translation();
        }
    }

    fn draw_overlay(&self, text: Option<&str>, original: Option<&str>) {
        let wanted = text.map(|t| format!("{t}\u{0}{}", original.unwrap_or("")));
        if self.learning.borrow().overlay == wanted {
            return;
        }
        match text {
            Some(t) => {
                let b = self.video_bounds();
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
                let lines = t.lines().count() + original.map(|o| o.lines().count()).unwrap_or(0);
                let mut l = self.learning.borrow_mut();
                l.overlay = wanted;
                l.overlay_lines = lines.max(1);
            }
            None => {
                self.command(&["osd-overlay", OVERLAY_ID, "none", ""]);
                let mut l = self.learning.borrow_mut();
                l.overlay = None;
                l.overlay_lines = 0;
            }
        }
        self.layout_study();
    }

    /// The window changed shape: the overlay's coordinate space must follow.
    pub(super) fn relayout_overlay(&self) {
        let shown = self.learning.borrow_mut().overlay.take();
        if let Some(shown) = shown {
            let (t, o) = shown.split_once('\u{0}').unwrap_or((&shown, ""));
            let (t, o) = (t.to_owned(), o.to_owned());
            self.draw_overlay(Some(&t), (!o.is_empty()).then_some(o.as_str()));
        }
    }

    pub(super) fn apply_learning_settings(&self, previous: &Settings) {
        let next = self.settings.borrow().clone();
        if previous.translate_to != next.translate_to || previous.translate != next.translate {
            {
                let mut l = self.learning.borrow_mut();
                l.translations.clear();
                l.translate_blocked = false;
                l.pending = None;
            }
            translate::reset();
            self.draw_overlay(None, None);
        }
        if next.study && !previous.study {
            self.ensure_dictionary();
        }
        self.refresh_learning();
        self.learning.borrow_mut().jp_line.clear();
        self.refresh_study_line();
        if previous.sub_font != next.sub_font
            || previous.sub_size != next.sub_size
            || previous.sub_color != next.sub_color
            || previous.sub_position != next.sub_position
        {
            self.relayout_overlay();
        }
        if next.study && !previous.study && !self.has_japanese_source() {
            if self.anime_extension_enabled() && self.jimaku_key().is_empty() {
                // Without a key the anime plugin cannot look anything up, so
                // offer the one step that fixes it.
                self.show_toast(tr(T::NeedJimakuKey), 6.0);
                self.show_action_button(
                    tr(T::AddJimakuKey),
                    ActionKind::OpenSettings(crate::ui::settings_window::SettingsTab::Extensions(ANIME.into())),
                    12.0,
                );
            } else {
                self.show_toast(tr(T::NoJapaneseSubs), 6.0);
            }
        }
    }

    pub(super) fn ensure_dictionary(&self) {
        if !matches!(self.learning.borrow().dict, DictState::Idle | DictState::Failed) {
            return;
        }
        self.learning.borrow_mut().dict = DictState::Loading;
        let data_dir = self.paths.data_dir.clone();
        let installed = Dictionary::is_installed(&data_dir);
        if !installed {
            self.show_toast(tr(T::DictDownloading), 30.0);
        }
        std::thread::spawn(move || {
            let result = if installed { Ok(()) } else { dict::install(&data_dir) };
            let loaded = result.and_then(|()| Dictionary::load(&data_dir).map_err(|e| e.to_string()));
            main_async(move || crate::ui::with_controller(|c| c.dictionary_loaded(loaded, !installed)));
        });
    }

    fn dictionary_loaded(&self, result: Result<Dictionary, String>, announce: bool) {
        match result {
            Ok(d) => {
                self.learning.borrow_mut().dict = DictState::Ready(Arc::new(d));
                self.refresh_marks();
                if announce {
                    self.show_toast(tr(T::DictReady), 2.5);
                }
            }
            Err(e) => {
                self.learning.borrow_mut().dict = DictState::Failed;
                self.show_toast(&trf(T::DictFailed, &e), 5.0);
            }
        }
    }

    pub fn study_word_clicked(&self, index: usize) {
        let Some(token) = self.study_view.token(index) else { return };
        self.ensure_dictionary();
        self.close_word_card(false);
        let line = self.learning.borrow().jp_line.clone();
        let rest: String = line.chars().skip(token.start).collect();
        let (found, status) = match &self.learning.borrow().dict {
            DictState::Ready(d) => {
                let found = d.lookup(&rest);
                let status = found.is_none().then(|| tr(T::NotInDictionary).to_owned());
                (found, status)
            }
            DictState::Loading => (None, Some(tr(T::DictLoading).to_owned())),
            _ => (None, None),
        };
        let length = found.as_ref().map(|m| m.length).unwrap_or(token.len);
        self.study_view.select(Some((token.start, length)));
        let mut card =
            Card { surface: token.text.clone(), reading: token.reading.clone(), found, status, kanji: Vec::new() };
        if let DictState::Ready(d) = &self.learning.borrow().dict {
            let mut seen = Vec::new();
            for c in card.headword().chars().filter(|c| is_kanji(*c)) {
                if !seen.contains(&c) {
                    seen.push(c);
                    if let Some(k) = d.kanji.get(c) {
                        card.kanji.push((c, k.clone()));
                    }
                }
            }
        }
        let tab = self.learning.borrow().card_tab;
        let popover = WordPopover::new(self.mtm, self.target(), &card, &line, tab, Vec::new());

        let (pause, playing) = (self.settings.borrow().study_pause, !self.state.borrow().paused);
        if pause && playing {
            self.mpv.set_bool("pause", true);
        }
        popover.set_status(self.with_wordbook(|b| b.status(&popover.word)));
        let Some(anchor) = self.study_view.word_rect(index) else { return };
        popover.show(anchor, &self.study_view);
        {
            let mut l = self.learning.borrow_mut();
            l.resume_on_close = pause && playing;
            l.popover = Some(popover);
            l.card_index = Some(index);
        }
        self.translate_card_line(line);
    }

    fn translate_card_line(&self, line: String) {
        if !translate::available() {
            self.card_translation(&line, LineTranslation::Unavailable(tr(T::TranslationNeedsMacos).to_owned()));
            return;
        }
        let preferred: Vec<String> = NSLocale::preferredLanguages().iter().map(|l| l.to_string()).collect();
        let target = target_language(&translate::resolve_target(&self.settings.borrow().translate_to, &preferred));
        if target == "ja" {
            self.card_translation(&line, LineTranslation::Unavailable(tr(T::ChooseTranslationLanguage).to_owned()));
            return;
        }
        self.card_translation(&line, LineTranslation::Pending);
        let key = format!("ja>{target}\u{0}{line}");
        let cached = self.learning.borrow().translations.get(&key).map(str::to_owned);
        if let Some(done) = cached {
            self.card_translation(&line, LineTranslation::Done(done));
            return;
        }
        translate::translate(&line.clone(), "ja", &target, move |outcome| {
            crate::ui::with_controller(|c| {
                let state = match outcome {
                    Outcome::Done(t) => {
                        c.learning.borrow_mut().translations.insert(key.clone(), t.clone());
                        LineTranslation::Done(t)
                    }
                    Outcome::NeedsDownload(pair) => {
                        LineTranslation::Unavailable(trf(T::TranslationDownload, &pair.replace('>', " → ")))
                    }
                    Outcome::Unsupported(pair) => {
                        LineTranslation::Unavailable(trf(T::TranslationUnsupported, &pair.replace('>', " → ")))
                    }
                    Outcome::Unavailable => LineTranslation::Unavailable(tr(T::TranslationNeedsMacos).to_owned()),
                    Outcome::Failed(e) => LineTranslation::Unavailable(e),
                };
                c.card_translation(&line, state);
            });
        });
    }

    fn card_translation(&self, line: &str, state: LineTranslation) {
        if let Some(p) = self.learning.borrow().popover.as_ref().filter(|p| p.line == line) {
            p.set_translation(state);
        }
    }

    pub(super) fn with_wordbook<R>(&self, f: impl FnOnce(&mut Wordbook) -> R) -> R {
        let mut l = self.learning.borrow_mut();
        let book = l.wordbook.get_or_insert_with(|| Wordbook::load(&self.paths.data_dir));
        f(book)
    }

    pub(super) fn save_wordbook(&self) {
        let result = self.with_wordbook(|b| b.save());
        if let Err(e) = result {
            self.show_toast(&trf(T::WordbookSaveFailed, &e.to_string()), 5.0);
        }
    }

    /// Colours the words on the study line that are in the wordbook.
    fn refresh_marks(&self) {
        let dict = match &self.learning.borrow().dict {
            DictState::Ready(d) => Some(Arc::clone(d)),
            _ => None,
        };
        let tokens = self.study_view.tokens();
        if tokens.is_empty() || self.with_wordbook(|b| b.words.is_empty()) {
            self.study_view.set_marks(Vec::new());
            return;
        }
        let line: Vec<char> = self.learning.borrow().jp_line.chars().collect();
        let marks = self.with_wordbook(|book| {
            tokens
                .iter()
                .map(|t| {
                    if !t.word {
                        return None;
                    }
                    let mut status = book.status(&t.text);
                    if status.is_none() {
                        if let Some(d) = &dict {
                            let rest: String = line.iter().skip(t.start).collect();
                            if let Some(m) = d.lookup(&rest).filter(|m| m.length >= t.len) {
                                status = m.entries.first().and_then(|e| book.status(e.headword(&m.base)));
                            }
                        }
                    }
                    status
                })
                .collect()
        });
        self.study_view.set_marks(marks);
    }

    /// The word card's New / Learning / Known control changed.
    pub fn study_word_status(&self) {
        let info = {
            let l = self.learning.borrow();
            l.popover.as_ref().map(|p| {
                (
                    p.selected_status(),
                    p.word.clone(),
                    p.reading.clone(),
                    p.gloss.clone(),
                    p.line.clone(),
                    p.translation(),
                )
            })
        };
        let Some((status, word, reading, gloss, sentence, translation)) = info else { return };
        match status {
            None => self.with_wordbook(|b| b.remove(&word)),
            Some(status) => {
                let property = if self.learning.borrow().source == JapaneseSource::Secondary {
                    "secondary-sub-start"
                } else {
                    "sub-start"
                };
                let time = self.mpv.get_f64(property).or_else(|| self.mpv.get_f64("time-pos")).unwrap_or(0.0);
                let now = wordbook::now();
                let entry = Word {
                    word,
                    reading,
                    gloss,
                    status,
                    level: 0,
                    due: now,
                    sentence,
                    translation: translation.unwrap_or_default(),
                    source: self.state.borrow().title.clone(),
                    time,
                    added: now,
                };
                self.with_wordbook(|b| b.set(entry));
            }
        }
        self.save_wordbook();
        self.refresh_marks();
    }

    pub fn show_review(&self) {
        if self.learning.borrow().review.is_none() {
            let window = ReviewWindow::new(self.mtm, self.target());
            self.learning.borrow_mut().review = Some(window);
        }
        let queue = self.with_wordbook(|b| b.due(wordbook::now()));
        self.start_review(queue);
        if let Some(r) = self.learning.borrow().review.as_ref() {
            r.window.makeKeyAndOrderFront(None);
        }
    }

    fn start_review(&self, queue: Vec<String>) {
        {
            let mut l = self.learning.borrow_mut();
            l.queue = queue;
            l.reviewed = 0;
            l.revealed = false;
        }
        self.show_review_card();
    }

    fn show_review_card(&self) {
        let current = self.learning.borrow().queue.first().cloned();
        let word = current.and_then(|w| self.with_wordbook(|b| b.get(&w).cloned()));
        let (learning, total) = self.with_wordbook(|b| (b.learning().len(), b.words.len()));
        let l = self.learning.borrow();
        let Some(r) = l.review.as_ref() else { return };
        match word {
            Some(word) => r.show_card(&word, l.reviewed, l.reviewed + l.queue.len(), l.revealed),
            None if total == 0 => r.show_message(tr(T::ReviewEmpty), false),
            None if l.reviewed > 0 => r.show_message(&trf(T::ReviewDone, &l.reviewed.to_string()), learning > 0),
            None => r.show_message(&trf(T::ReviewNothingDue, &learning.to_string()), learning > 0),
        }
    }

    pub fn review_reveal(&self) {
        if self.learning.borrow().queue.is_empty() {
            return;
        }
        self.learning.borrow_mut().revealed = true;
        self.show_review_card();
    }

    pub fn review_answer(&self, tag: isize) {
        let (word, revealed) = {
            let l = self.learning.borrow();
            (l.queue.first().cloned(), l.revealed)
        };
        let Some(word) = word.filter(|_| revealed) else { return };
        let grade = match tag {
            ANSWER_AGAIN => Grade::Again,
            ANSWER_GOOD => Grade::Good,
            _ => Grade::Known,
        };
        self.with_wordbook(|b| {
            if let Some(w) = b.get_mut(&word) {
                w.answer(grade, wordbook::now());
            }
        });
        self.save_wordbook();
        {
            let mut l = self.learning.borrow_mut();
            let current = l.queue.remove(0);
            // Missed cards come back at the end of this session.
            if grade == Grade::Again {
                l.queue.push(current);
            } else {
                l.reviewed += 1;
            }
            l.revealed = false;
        }
        self.show_review_card();
        self.refresh_marks();
    }

    pub fn review_all(&self) {
        let queue = self.with_wordbook(|b| b.learning());
        self.start_review(queue);
    }

    /// Writes the wordbook as an Anki import file wherever the user picks.
    pub fn export_anki(&self) {
        let words = self.with_wordbook(|b| b.words.clone());
        if words.is_empty() {
            self.show_toast(tr(T::ReviewEmpty), 4.0);
            return;
        }
        let panel = objc2_app_kit::NSSavePanel::savePanel(self.mtm);
        panel.setNameFieldStringValue(&NSString::from_str("Vega Wordbook.txt"));
        panel.setMessage(Some(&NSString::from_str(tr(T::ExportAnkiHint))));
        if panel.runModal() != 1 {
            return;
        }
        let Some(path) = panel.URL().and_then(|u| u.path()) else { return };
        let path = path.to_string();
        match std::fs::write(&path, wordbook::anki_export(&words)) {
            Ok(()) => self.show_toast(&trf(T::ExportedWords, &words.len().to_string()), 4.0),
            Err(e) => self.show_toast(&trf(T::WordbookSaveFailed, &e.to_string()), 5.0),
        }
    }

    /// The Dictionary / Translation switch on the word card.
    pub fn study_card_tab(&self) {
        let mut l = self.learning.borrow_mut();
        if let Some(p) = l.popover.as_ref() {
            let tab = p.selected_tab();
            p.show_tab(tab);
            l.card_tab = tab;
        }
    }

    /// Closes the word card. `resume` restores playback if the card paused it.
    pub(super) fn close_word_card(&self, resume: bool) {
        let (popover, resume_playback) = {
            let mut l = self.learning.borrow_mut();
            let resume_playback = std::mem::take(&mut l.resume_on_close) && resume;
            l.card_index = None;
            (l.popover.take(), resume_playback)
        };
        if let Some(p) = popover {
            p.popover.close();
        }
        self.study_view.select(None);
        if resume_playback {
            self.mpv.set_bool("pause", false);
        }
    }

    pub fn study_popover_closed(&self) {
        if self.learning.borrow().popover.is_some() {
            self.close_word_card(true);
        }
    }

    pub fn study_look_up(&self) {
        let target = {
            let l = self.learning.borrow();
            l.popover.as_ref().map(|p| p.word.clone()).zip(l.card_index)
        };
        if let Some((word, index)) = target {
            self.close_word_card(false);
            self.study_view.show_definition(&word, index);
        }
    }

    pub fn study_copy(&self) {
        let word = self.learning.borrow().popover.as_ref().map(|p| p.word.clone());
        if let Some(word) = word {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            pb.setString_forType(&NSString::from_str(&word), &NSString::from_str("public.utf8-plain-text"));
        }
    }

    pub(super) fn transcript_open(&self) -> bool {
        self.learning.borrow().transcript_open
    }

    fn transcript_width(&self) -> f64 {
        if !self.transcript_open() {
            return 0.0;
        }
        let w = self.root.bounds().size.width;
        PANEL_W.min((w * 0.45).round())
    }

    /// The part of the window the video gets: all of it, minus the transcript.
    pub(super) fn video_bounds(&self) -> objc2_foundation::NSRect {
        let mut b = self.root.bounds();
        b.size.width -= self.transcript_width();
        b
    }

    pub(super) fn layout_transcript(&self) {
        let l = self.learning.borrow();
        let Some(panel) = l.transcript.as_ref() else { return };
        let b = self.root.bounds();
        let w = self.transcript_width();
        panel.view.setHidden(!l.transcript_open);
        if l.transcript_open {
            panel.set_frame(objc2_foundation::NSRect::new(
                objc2_foundation::NSPoint::new(b.size.width - w, 0.0),
                objc2_foundation::NSSize::new(w, b.size.height),
            ));
        }
    }

    pub fn toggle_transcript(&self) {
        let before = self.transcript_width();
        let open = before == 0.0;
        if open && self.learning.borrow().transcript.is_none() {
            let panel = TranscriptPanel::new(self.mtm, self.target(), objc2::sel!(toggleTranscript:));
            self.root.addSubview(&panel.view);
            self.learning.borrow_mut().transcript = Some(panel);
        }
        self.learning.borrow_mut().transcript_open = open;
        // Grow the window by the panel's width rather than squeezing the video.
        if !self.window_is_fullscreen() {
            let mut frame = self.window.frame();
            frame.size.width += if open { PANEL_W } else { -before };
            if let Some(screen) = self.window.screen() {
                let visible = screen.visibleFrame();
                let right = visible.origin.x + visible.size.width;
                frame.size.width = frame.size.width.min(visible.size.width);
                if frame.origin.x + frame.size.width > right {
                    frame.origin.x = (right - frame.size.width).max(visible.origin.x);
                }
            }
            self.window.setFrame_display_animate(frame, true, false);
        }
        if open {
            if let Some(panel) = self.learning.borrow().transcript.as_ref() {
                *panel.source.borrow_mut() = None;
            }
            self.transcript_reload();
        }
        self.layout();
    }

    /// The subtitle track the transcript follows: the Japanese one when there
    /// is one, else the main subtitles. Returns (property, external file).
    fn transcript_track(&self) -> Option<(&'static str, Option<String>)> {
        let source = self.learning.borrow().source;
        let property = match source {
            JapaneseSource::Secondary => "secondary-sid",
            _ => "sid",
        };
        let id = self.track_id(property)?;
        let count = self.mpv.get_i64("track-list/count").unwrap_or(0);
        for i in 0..count {
            let p = |f: &str| format!("track-list/{i}/{f}");
            if self.mpv.get_string(&p("type")).as_deref() == Some("sub") && self.mpv.get_i64(&p("id")) == Some(id) {
                return Some((property, self.mpv.get_string(&p("external-filename"))));
            }
        }
        Some((property, None))
    }

    /// Reads the followed track's file into the panel, if it changed.
    pub(super) fn transcript_reload(&self) {
        if !self.transcript_open() {
            return;
        }
        let track = self.transcript_track();
        let path = track.as_ref().and_then(|(_, f)| f.clone());
        {
            let l = self.learning.borrow();
            let Some(panel) = l.transcript.as_ref() else { return };
            if *panel.source.borrow() == path && (path.is_some() || !panel.has_cues()) {
                drop(l);
                self.transcript_sync();
                return;
            }
        }
        let (cues, message) = match (&track, &path) {
            (None, _) => (Vec::new(), Some(tr(T::TranscriptNoSubtitles))),
            (Some(_), None) => (Vec::new(), Some(tr(T::TranscriptNeedsFile))),
            (Some(_), Some(file)) => match std::fs::read(file) {
                Ok(bytes) => {
                    let cues = crate::subtitles::parse(&crate::subtitles::decode(&bytes));
                    let message = cues.is_empty().then(|| tr(T::TranscriptNoSubtitles));
                    (cues, message)
                }
                Err(e) => {
                    eprintln!("vega: could not read {file}: {e}");
                    (Vec::new(), Some(tr(T::TranscriptNeedsFile)))
                }
            },
        };
        if let Some(panel) = self.learning.borrow().transcript.as_ref() {
            panel.set_cues(cues, message);
            *panel.source.borrow_mut() = path;
        }
        self.transcript_sync();
    }

    /// The followed track's delay: the file's times plus this are playback times.
    fn transcript_delay(&self) -> f64 {
        match self.transcript_track() {
            Some(("secondary-sid", _)) => self.mpv.get_f64("secondary-sub-delay").unwrap_or(0.0),
            _ => self.mpv.get_f64("sub-delay").unwrap_or(0.0),
        }
    }

    fn transcript_sync(&self) {
        if !self.transcript_open() {
            return;
        }
        let Some(time) = self.mpv.get_f64("time-pos") else { return };
        let delay = self.transcript_delay();
        if let Some(panel) = self.learning.borrow().transcript.as_ref() {
            panel.set_time(time - delay);
        }
    }

    pub fn transcript_jump(&self, start: f64) {
        let target = (start + self.transcript_delay()).max(0.0) + 0.01;
        self.command(&["seek", &format!("{target:.3}"), "absolute+exact"]);
    }

    /// The Jimaku key saved for the Anime extension.
    pub(super) fn jimaku_key(&self) -> String {
        crate::config::script_opt(&self.paths.config_dir, ANIME, "jimaku_key").unwrap_or_default().trim().to_owned()
    }

    pub(super) fn anime_extension_enabled(&self) -> bool {
        self.opts.load_plugins
            && crate::config::discover_plugins(&self.paths.plugins_dir)
                .iter()
                .any(|p| p.enabled && crate::config::script_name(p) == ANIME)
    }

    /// Asks Jimaku whether `key` works and shows the answer under the key field.
    pub(super) fn check_jimaku_key(&self, key: &str) {
        use crate::jimaku::{self, KeyStatus};
        let status = if key.trim().is_empty() { KeyStatus::Empty } else { KeyStatus::Checking };
        *self.jimaku_key_status.borrow_mut() = (key.to_owned(), status.clone());
        self.refresh_jimaku_status();
        if status != KeyStatus::Checking {
            return;
        }
        let key = key.to_owned();
        std::thread::spawn(move || {
            let result = jimaku::check(&key);
            main_async(move || {
                crate::ui::with_controller(|c| {
                    let mut current = c.jimaku_key_status.borrow_mut();
                    // A newer key was typed while this one was being checked.
                    if current.0 != key {
                        return;
                    }
                    current.1 = result;
                    drop(current);
                    c.refresh_jimaku_status();
                })
            });
        });
    }

    pub(super) fn refresh_jimaku_status(&self) {
        use crate::jimaku::KeyStatus;
        use crate::ui::settings_window::Tone;
        let status = self.jimaku_key_status.borrow().1.clone();
        let (text, tone) = match status {
            KeyStatus::Empty => (String::new(), Tone::Neutral),
            KeyStatus::Checking => (tr(T::JimakuChecking).to_owned(), Tone::Neutral),
            KeyStatus::Valid => (tr(T::JimakuValid).to_owned(), Tone::Good),
            KeyStatus::Rejected => (tr(T::JimakuRejected).to_owned(), Tone::Bad),
            KeyStatus::Unreachable(why) => (trf(T::JimakuUnreachable, &why), Tone::Neutral),
        };
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.set_jimaku_status(&text, tone);
        }
    }

    pub(crate) fn open_url(&self, url: &str) {
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
            objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }

    pub(super) fn toggle_study(&self) {
        let mut next = self.settings.borrow().clone();
        next.study = !next.study;
        self.replace_settings(next);
    }

    pub(super) fn toggle_translate(&self) {
        let mut next = self.settings.borrow().clone();
        next.translate = if next.translate == TranslateMode::Off { TranslateMode::Replace } else { TranslateMode::Off };
        self.replace_settings(next);
    }

    fn replace_settings(&self, next: Settings) {
        if let Err(e) = next.save(&self.paths.config_dir) {
            eprintln!("vega: could not save settings: {e}");
        }
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.sync_learning(&next);
        }
        let previous = self.settings.replace(next);
        self.apply_learning_settings(&previous);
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
    fn japanese_tracks() {
        assert!(is_japanese_track("jpn", ""));
        assert!(is_japanese_track("", "Japanese (Jimaku)"));
        assert!(is_japanese_track("", "日本語"));
        assert!(!is_japanese_track("eng", "English"));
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
