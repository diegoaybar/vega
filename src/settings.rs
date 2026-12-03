use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::config::Quality;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub language: String,
    pub quality: Quality,
    pub hdr: bool,
    pub auto_update: bool,
    pub click_to_pause: bool,
    pub sub_languages: String,
    pub audio_languages: String,
    pub sub_font: String,
    pub sub_size: u32,
    pub sub_color: String,
    pub sub_outline: f64,
    pub sub_background: bool,
    pub sub_bold: bool,
    pub sub_position: u32,
    pub sub_override_ass: bool,
    /// Line external subtitles up with the audio when they load.
    pub sub_sync: bool,
    pub translate: TranslateMode,
    pub translate_to: String,
    pub study: bool,
    pub study_script: StudyScript,
    pub study_pause: bool,
    /// Generate subtitles from speech for videos that have none.
    pub speech_subs: bool,
    /// Spoken language to recognize: "auto" (the audio track's) or a code
    /// from `speech::SPEECH_LANGUAGES`.
    pub speech_language: String,
    /// Read from settings written by Vega 0.2 betas, which kept the Jimaku key
    /// here. It now belongs to the Anime extension; see `take_legacy_jimaku_key`.
    /// Never written back.
    pub legacy_jimaku_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslateMode {
    Off,
    Replace,
    Both,
}

impl TranslateMode {
    pub const ALL: [TranslateMode; 3] = [TranslateMode::Off, TranslateMode::Replace, TranslateMode::Both];

    fn key(self) -> &'static str {
        match self {
            TranslateMode::Off => "off",
            TranslateMode::Replace => "show",
            TranslateMode::Both => "both",
        }
    }

    fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == v)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudyScript {
    Furigana,
    FuriganaRomaji,
    Kana,
    Romaji,
}

impl StudyScript {
    pub const ALL: [StudyScript; 4] =
        [StudyScript::Furigana, StudyScript::FuriganaRomaji, StudyScript::Kana, StudyScript::Romaji];

    fn key(self) -> &'static str {
        match self {
            StudyScript::Furigana => "furigana",
            StudyScript::FuriganaRomaji => "furigana-romaji",
            StudyScript::Kana => "kana",
            StudyScript::Romaji => "romaji",
        }
    }

    fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == v)
    }
}

/// Languages offered for subtitle translation (Apple Translation codes).
pub const TRANSLATE_LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("es", "Español"),
    ("pt", "Português"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("tr", "Türkçe"),
    ("ar", "العربية"),
    ("hi", "हिन्दी"),
    ("id", "Bahasa Indonesia"),
    ("th", "ไทย"),
    ("vi", "Tiếng Việt"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh-Hans", "简体中文"),
    ("zh-Hant", "繁體中文"),
];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: "auto".into(),
            quality: Quality::Efficient,
            hdr: true,
            auto_update: true,
            click_to_pause: true,
            sub_languages: String::new(),
            audio_languages: String::new(),
            sub_font: "Helvetica Neue".into(),
            sub_size: 46,
            sub_color: "#FFFFFF".into(),
            sub_outline: 1.6,
            sub_background: false,
            sub_bold: true,
            sub_position: 100,
            sub_override_ass: false,
            sub_sync: true,
            translate: TranslateMode::Off,
            translate_to: "auto".into(),
            study: false,
            study_script: StudyScript::Furigana,
            study_pause: true,
            speech_subs: false,
            speech_language: "auto".into(),
            legacy_jimaku_key: String::new(),
        }
    }
}

pub const SUB_FONTS: &[&str] =
    &["Helvetica Neue", "SF Pro Display", "Avenir Next", "Arial", "Hiragino Sans", "Noto Sans", "Trebuchet MS"];

fn quality_key(q: Quality) -> &'static str {
    match q {
        Quality::Efficient => "efficient",
        Quality::Balanced => "balanced",
        Quality::High => "high",
    }
}

fn parse_bool(v: &str) -> Option<bool> {
    match v {
        "yes" | "true" | "1" | "on" => Some(true),
        "no" | "false" | "0" | "off" => Some(false),
        _ => None,
    }
}

fn yes_no(v: bool) -> &'static str {
    if v {
        "yes"
    } else {
        "no"
    }
}

pub fn normalize_color(raw: &str) -> Option<String> {
    let hex = raw.trim().trim_start_matches('#');
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("#{}", hex.to_ascii_uppercase()))
}

impl Settings {
    pub fn path(config_dir: &Path) -> PathBuf {
        config_dir.join("settings.conf")
    }

    pub fn load(config_dir: &Path) -> Self {
        fs::read_to_string(Self::path(config_dir)).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self, config_dir: &Path) -> io::Result<()> {
        fs::create_dir_all(config_dir)?;
        fs::write(Self::path(config_dir), self.serialize())
    }

    pub fn parse(text: &str) -> Self {
        let mut s = Settings::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "language" => s.language = value.to_owned(),
                "quality" => s.quality = Quality::parse(value).unwrap_or(s.quality),
                "hdr" => s.hdr = parse_bool(value).unwrap_or(s.hdr),
                "auto-update" => s.auto_update = parse_bool(value).unwrap_or(s.auto_update),
                "click-to-pause" => s.click_to_pause = parse_bool(value).unwrap_or(s.click_to_pause),
                "sub-languages" => s.sub_languages = value.to_owned(),
                "audio-languages" => s.audio_languages = value.to_owned(),
                "sub-font" if !value.is_empty() => s.sub_font = value.to_owned(),
                "sub-size" => s.sub_size = value.parse().map(|v: u32| v.clamp(20, 90)).unwrap_or(s.sub_size),
                "sub-color" => s.sub_color = normalize_color(value).unwrap_or(s.sub_color),
                "sub-outline" => s.sub_outline = value.parse().map(|v: f64| v.clamp(0.0, 5.0)).unwrap_or(s.sub_outline),
                "sub-background" => s.sub_background = parse_bool(value).unwrap_or(s.sub_background),
                "sub-bold" => s.sub_bold = parse_bool(value).unwrap_or(s.sub_bold),
                "sub-position" => {
                    s.sub_position = value.parse().map(|v: u32| v.clamp(50, 100)).unwrap_or(s.sub_position)
                }
                "sub-override-ass" => s.sub_override_ass = parse_bool(value).unwrap_or(s.sub_override_ass),
                "sub-sync" => s.sub_sync = parse_bool(value).unwrap_or(s.sub_sync),
                "translate" => s.translate = TranslateMode::parse(value).unwrap_or(s.translate),
                "translate-to" if !value.is_empty() => s.translate_to = value.to_owned(),
                "study" => s.study = parse_bool(value).unwrap_or(s.study),
                "study-script" => s.study_script = StudyScript::parse(value).unwrap_or(s.study_script),
                "study-pause" => s.study_pause = parse_bool(value).unwrap_or(s.study_pause),
                "speech-subtitles" => s.speech_subs = parse_bool(value).unwrap_or(s.speech_subs),
                "speech-language" if !value.is_empty() => s.speech_language = value.to_owned(),
                "jimaku-key" => s.legacy_jimaku_key = value.chars().filter(|c| c.is_ascii_graphic()).collect(),
                _ => {}
            }
        }
        s
    }

    pub fn serialize(&self) -> String {
        format!(
            "# Written by Vega's Settings window. mpv.conf and command-line options override these.\n\
             language={}\nquality={}\nhdr={}\nauto-update={}\nclick-to-pause={}\n\
             sub-languages={}\naudio-languages={}\nsub-font={}\nsub-size={}\nsub-color={}\n\
             sub-outline={}\nsub-background={}\nsub-bold={}\nsub-position={}\nsub-override-ass={}\nsub-sync={}\n\
             translate={}\ntranslate-to={}\nstudy={}\nstudy-script={}\nstudy-pause={}\n\
             speech-subtitles={}\nspeech-language={}\n",
            self.language,
            quality_key(self.quality),
            yes_no(self.hdr),
            yes_no(self.auto_update),
            yes_no(self.click_to_pause),
            self.sub_languages,
            self.audio_languages,
            self.sub_font,
            self.sub_size,
            self.sub_color,
            self.sub_outline,
            yes_no(self.sub_background),
            yes_no(self.sub_bold),
            self.sub_position,
            yes_no(self.sub_override_ass),
            yes_no(self.sub_sync),
            self.translate.key(),
            self.translate_to,
            yes_no(self.study),
            self.study_script.key(),
            yes_no(self.study_pause),
            yes_no(self.speech_subs),
            self.speech_language,
        )
    }

    pub fn subtitle_options(&self) -> Vec<(&'static str, String)> {
        let color = self.sub_color.trim_start_matches('#');
        let mut opts = vec![
            ("sub-font", self.sub_font.clone()),
            ("sub-font-size", self.sub_size.to_string()),
            ("sub-color", format!("#FF{color}")),
            ("sub-bold", yes_no(self.sub_bold).to_owned()),
            ("sub-pos", self.sub_position.to_string()),
            ("sub-margin-y", "34".to_owned()),
            ("sub-shadow-offset", "1".to_owned()),
            ("sub-shadow-color", "#80000000".to_owned()),
            ("sub-ass-override", if self.sub_override_ass { "force" } else { "scale" }.to_owned()),
        ];
        if self.sub_background {
            opts.push(("sub-border-style", "background-box".to_owned()));
            opts.push(("sub-back-color", "#A0000000".to_owned()));
            opts.push(("sub-border-size", "0".to_owned()));
        } else {
            opts.push(("sub-border-style", "outline-and-shadow".to_owned()));
            opts.push(("sub-border-color", "#E6000000".to_owned()));
            opts.push(("sub-border-size", format!("{:.1}", self.sub_outline)));
        }
        opts
    }

    pub fn language_options(&self) -> Vec<(&'static str, String)> {
        let mut opts = Vec::new();
        if !self.sub_languages.trim().is_empty() {
            opts.push(("slang", self.sub_languages.replace(' ', "")));
        }
        if !self.audio_languages.trim().is_empty() {
            opts.push(("alang", self.audio_languages.replace(' ', "")));
        }
        opts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = Settings {
            quality: Quality::High,
            sub_languages: "en, es".into(),
            sub_background: true,
            sub_color: "#FFEE00".into(),
            translate: TranslateMode::Both,
            translate_to: "zh-Hans".into(),
            study: true,
            study_script: StudyScript::Romaji,
            study_pause: false,
            sub_sync: false,
            speech_subs: true,
            speech_language: "ja".into(),
            ..Default::default()
        };
        assert_eq!(Settings::parse(&s.serialize()), s);
    }

    #[test]
    fn legacy_jimaku_key_is_read_not_written() {
        let s = Settings::parse("study=yes\njimaku-key=abc 123\n");
        assert_eq!(s.legacy_jimaku_key, "abc123");
        assert!(!s.serialize().contains("jimaku"));
    }

    #[test]
    fn invalid_values_fall_back() {
        let s = Settings::parse("sub-size=900\nsub-color=red\nquality=ultra\nhdr=maybe\n");
        assert_eq!(s.sub_size, 90);
        assert_eq!(s.sub_color, "#FFFFFF");
        assert_eq!(s.quality, Quality::Efficient);
        assert!(s.hdr);
    }

    #[test]
    fn subtitle_style_maps_to_mpv() {
        let mut s = Settings::default();
        s.sub_color = "#ffcc00".into();
        s.sub_color = normalize_color(&s.sub_color).unwrap();
        let opts = s.subtitle_options();
        assert!(opts.contains(&("sub-color", "#FFFFCC00".to_owned())));
        assert!(opts.contains(&("sub-border-style", "outline-and-shadow".to_owned())));
        assert_eq!(s.language_options(), vec![]);
    }
}
