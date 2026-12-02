use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, sel, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSColor, NSColorSpace, NSColorWell, NSPopUpButton, NSSlider, NSTabView,
    NSTabViewItem, NSTextAlignment, NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::NSString;

use crate::config::Quality;
use crate::i18n::{tr, LANGUAGES, T};
use crate::settings::{normalize_color, Settings, StudyScript, TranslateMode, SUB_FONTS, TRANSLATE_LANGUAGES};
use crate::ui::widgets::{rect, system_font, PassView, WEIGHT_REGULAR};

const WIDTH: f64 = 560.0;
const HEIGHT: f64 = 470.0;
const LABEL_W: f64 = 200.0;
const CONTROL_X: f64 = 228.0;
const ROW_H: f64 = 34.0;
const QUALITIES: [Quality; 3] = [Quality::Efficient, Quality::Balanced, Quality::High];

pub struct SettingsWindow {
    window: Retained<NSWindow>,
    language: Retained<NSPopUpButton>,
    quality: Retained<NSPopUpButton>,
    hdr: Retained<NSButton>,
    click_to_pause: Retained<NSButton>,
    auto_update: Retained<NSButton>,
    audio_languages: Retained<NSTextField>,
    sub_languages: Retained<NSTextField>,
    sub_font: Retained<NSPopUpButton>,
    sub_size: Retained<NSSlider>,
    sub_color: Retained<NSColorWell>,
    sub_outline: Retained<NSSlider>,
    sub_background: Retained<NSButton>,
    sub_bold: Retained<NSButton>,
    sub_position: Retained<NSSlider>,
    sub_override: Retained<NSButton>,
    translate: Retained<NSPopUpButton>,
    translate_to: Retained<NSPopUpButton>,
    study: Retained<NSButton>,
    study_script: Retained<NSPopUpButton>,
    study_pause: Retained<NSButton>,
    jimaku_key: Retained<NSTextField>,
    restart_note: Retained<NSTextField>,
    initial_language: String,
}

struct Form<'a> {
    mtm: MainThreadMarker,
    view: Retained<PassView>,
    target: &'a AnyObject,
    y: f64,
}

impl<'a> Form<'a> {
    fn new(mtm: MainThreadMarker, target: &'a AnyObject) -> Self {
        Form { mtm, view: PassView::new(mtm), target, y: 20.0 }
    }

    fn label(&self, text: &str) {
        let field = NSTextField::labelWithString(&NSString::from_str(text), self.mtm);
        field.setAlignment(NSTextAlignment::Right);
        field.setFrame(rect(12.0, self.y + 4.0, LABEL_W, 20.0));
        self.view.addSubview(&field);
    }

    fn place(&mut self, control: &NSView, width: f64, height: f64) {
        control.setFrame(rect(CONTROL_X, self.y, width, height));
        self.view.addSubview(control);
        self.y += ROW_H;
    }

    fn popup(&mut self, label: &str, items: &[&str], selected: usize) -> Retained<NSPopUpButton> {
        self.label(label);
        let popup =
            NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(self.mtm), rect(0.0, 0.0, 10.0, 10.0), false);
        for item in items {
            popup.addItemWithTitle(&NSString::from_str(item));
        }
        popup.selectItemAtIndex(selected as isize);
        connect(&popup, self.target);
        self.place(&popup, 260.0, 26.0);
        popup
    }

    fn checkbox(&mut self, title: &str, on: bool) -> Retained<NSButton> {
        let button: Retained<NSButton> = unsafe {
            msg_send![NSButton::class(), checkboxWithTitle: &*NSString::from_str(title), target: self.target, action: sel!(settingsChanged:)]
        };
        button.setState(on.into());
        self.place(&button, 300.0, 22.0);
        button
    }

    fn slider(&mut self, label: &str, value: f64, min: f64, max: f64) -> Retained<NSSlider> {
        self.label(label);
        let slider: Retained<NSSlider> = unsafe {
            msg_send![NSSlider::class(), sliderWithValue: value, minValue: min, maxValue: max, target: self.target, action: sel!(settingsChanged:)]
        };
        slider.setContinuous(true);
        self.place(&slider, 260.0, 24.0);
        slider
    }

    fn text(&mut self, label: &str, value: &str, placeholder: &str) -> Retained<NSTextField> {
        self.label(label);
        let field = NSTextField::initWithFrame(NSTextField::alloc(self.mtm), rect(0.0, 0.0, 10.0, 10.0));
        field.setStringValue(&NSString::from_str(value));
        field.setPlaceholderString(Some(&NSString::from_str(placeholder)));
        connect(&field, self.target);
        self.place(&field, 260.0, 24.0);
        field
    }

    fn secret(&mut self, label: &str, value: &str) -> Retained<NSTextField> {
        self.label(label);
        let field: Retained<NSTextField> = unsafe {
            let alloc = objc2_app_kit::NSSecureTextField::alloc(self.mtm);
            let secure: Retained<objc2_app_kit::NSSecureTextField> =
                msg_send![alloc, initWithFrame: rect(0.0, 0.0, 10.0, 10.0)];
            Retained::into_super(secure)
        };
        field.setStringValue(&NSString::from_str(value));
        connect(&field, self.target);
        self.place(&field, 260.0, 24.0);
        field
    }

    fn note(&mut self, text: &str) -> Retained<NSTextField> {
        let field = NSTextField::wrappingLabelWithString(&NSString::from_str(text), self.mtm);
        field.setFont(Some(&system_font(11.0, WEIGHT_REGULAR)));
        field.setTextColor(Some(&NSColor::secondaryLabelColor()));
        field.setFrame(rect(CONTROL_X, self.y - 6.0, 300.0, 30.0));
        self.view.addSubview(&field);
        self.y += 26.0;
        field
    }
}

fn connect(control: &objc2_app_kit::NSControl, target: &AnyObject) {
    unsafe {
        control.setTarget(Some(target));
        control.setAction(Some(sel!(settingsChanged:)));
    }
}

fn tab(tabs: &NSTabView, title: &str, view: &NSView) {
    let item = NSTabViewItem::new();
    item.setLabel(&NSString::from_str(title));
    item.setView(Some(view));
    tabs.addTabViewItem(&item);
}

fn color_from_hex(hex: &str) -> Retained<NSColor> {
    let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0xFFFFFF);
    let c = |shift: u32| ((v >> shift) & 0xFF) as f64 / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), 1.0)
}

fn hex_from_color(color: &NSColor) -> Option<String> {
    let srgb = color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    normalize_color(&format!(
        "{:02X}{:02X}{:02X}",
        c(srgb.redComponent()),
        c(srgb.greenComponent()),
        c(srgb.blueComponent())
    ))
}

impl SettingsWindow {
    pub fn new(mtm: MainThreadMarker, target: &AnyObject, s: &Settings) -> Self {
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, WIDTH, HEIGHT),
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(tr(T::Settings).trim_end_matches('…').trim()));

        let mut general = Form::new(mtm, target);
        let mut language_items: Vec<&str> = vec![tr(T::Automatic)];
        language_items.extend(LANGUAGES.iter().map(|(_, name)| *name));
        let language_index = LANGUAGES.iter().position(|(c, _)| *c == s.language).map(|i| i + 1).unwrap_or(0);
        let language = general.popup(tr(T::Language), &language_items, language_index);
        let restart_note = general.note(tr(T::RestartToApply));
        restart_note.setHidden(true);
        let quality_items = [tr(T::QualityEfficient), tr(T::QualityBalanced), tr(T::QualityHigh)];
        let quality_index = QUALITIES.iter().position(|q| *q == s.quality).unwrap_or(0);
        let quality = general.popup(tr(T::Quality), &quality_items, quality_index);
        let hdr = general.checkbox(tr(T::Hdr), s.hdr);
        let click_to_pause = general.checkbox(tr(T::ClickToPause), s.click_to_pause);
        let audio_languages = general.text(tr(T::AudioLanguages), &s.audio_languages, "ja,en");
        general.note(tr(T::LanguagesHint));
        let auto_update = general.checkbox(tr(T::AutoUpdate), s.auto_update);
        let check: Retained<NSButton> = unsafe {
            msg_send![NSButton::class(), buttonWithTitle: &*NSString::from_str(tr(T::CheckNow)), target: target, action: sel!(checkForUpdates:)]
        };
        general.place(&check, 160.0, 28.0);

        let mut subs = Form::new(mtm, target);
        let sub_languages = subs.text(tr(T::SubtitleLanguages), &s.sub_languages, "en,es");
        subs.note(tr(T::LanguagesHint));
        let font_index = SUB_FONTS.iter().position(|f| *f == s.sub_font).unwrap_or(0);
        let sub_font = subs.popup(tr(T::Font), SUB_FONTS, font_index);
        let sub_size = subs.slider(tr(T::Size), s.sub_size as f64, 24.0, 80.0);
        subs.label(tr(T::Color));
        let sub_color = NSColorWell::initWithFrame(NSColorWell::alloc(mtm), rect(0.0, 0.0, 10.0, 10.0));
        sub_color.setColor(&color_from_hex(&s.sub_color));
        connect(&sub_color, target);
        subs.place(&sub_color, 52.0, 24.0);
        let sub_outline = subs.slider(tr(T::Outline), s.sub_outline, 0.0, 4.0);
        let sub_position = subs.slider(tr(T::Position), s.sub_position as f64, 60.0, 100.0);
        let sub_bold = subs.checkbox(tr(T::Bold), s.sub_bold);
        let sub_background = subs.checkbox(tr(T::BackgroundBox), s.sub_background);
        let sub_override = subs.checkbox(tr(T::OverrideAss), s.sub_override_ass);

        let mut learn = Form::new(mtm, target);
        let translate_items = [tr(T::TranslateOff), tr(T::TranslateReplace), tr(T::TranslateBoth)];
        let translate_index = TranslateMode::ALL.iter().position(|m| *m == s.translate).unwrap_or(0);
        let translate = learn.popup(tr(T::TranslateSubtitles), &translate_items, translate_index);
        let mut target_items: Vec<&str> = vec![tr(T::Automatic)];
        target_items.extend(TRANSLATE_LANGUAGES.iter().map(|(_, name)| *name));
        let target_index =
            TRANSLATE_LANGUAGES.iter().position(|(c, _)| *c == s.translate_to).map(|i| i + 1).unwrap_or(0);
        let translate_to = learn.popup(tr(T::TranslateTo), &target_items, target_index);
        learn.note(tr(T::TranslationHint));
        learn.y += 8.0;
        let study = learn.checkbox(tr(T::StudyLine), s.study);
        let script_items = [tr(T::ScriptFurigana), tr(T::ScriptFuriganaRomaji), tr(T::ScriptKana), tr(T::ScriptRomaji)];
        let script_index = StudyScript::ALL.iter().position(|m| *m == s.study_script).unwrap_or(0);
        let study_script = learn.popup(tr(T::StudyScript), &script_items, script_index);
        let study_pause = learn.checkbox(tr(T::PauseOnLookup), s.study_pause);
        learn.y += 8.0;
        let jimaku_key = learn.secret(tr(T::JimakuKey), &s.jimaku_key);
        learn.note(tr(T::JimakuHint));

        let tabs = NSTabView::initWithFrame(NSTabView::alloc(mtm), rect(0.0, 0.0, WIDTH, HEIGHT));
        tab(&tabs, tr(T::General), &general.view);
        tab(&tabs, tr(T::Subtitles), &subs.view);
        tab(&tabs, tr(T::Learning), &learn.view);
        window.setContentView(Some(&tabs));
        window.center();

        SettingsWindow {
            window,
            language,
            quality,
            hdr,
            click_to_pause,
            auto_update,
            audio_languages,
            sub_languages,
            sub_font,
            sub_size,
            sub_color,
            sub_outline,
            sub_background,
            sub_bold,
            sub_position,
            sub_override,
            translate,
            translate_to,
            study,
            study_script,
            study_pause,
            jimaku_key,
            restart_note,
            initial_language: s.language.clone(),
        }
    }

    /// Mirrors changes made from the subtitle menu.
    pub fn sync_learning(&self, s: &Settings) {
        let translate = TranslateMode::ALL.iter().position(|m| *m == s.translate).unwrap_or(0);
        self.translate.selectItemAtIndex(translate as isize);
        self.study.setState(s.study.into());
    }

    pub fn show(&self) {
        self.window.makeKeyAndOrderFront(None);
    }

    pub fn read(&self, base: &Settings) -> Settings {
        let on = |b: &NSButton| b.state() != 0;
        let language_index = self.language.indexOfSelectedItem();
        let language = if language_index <= 0 {
            "auto".to_owned()
        } else {
            LANGUAGES.get(language_index as usize - 1).map(|(c, _)| (*c).to_owned()).unwrap_or_else(|| "auto".into())
        };
        self.restart_note.setHidden(language == self.initial_language);
        Settings {
            language,
            quality: QUALITIES
                .get(self.quality.indexOfSelectedItem().max(0) as usize)
                .copied()
                .unwrap_or(Quality::Efficient),
            hdr: on(&self.hdr),
            auto_update: on(&self.auto_update),
            click_to_pause: on(&self.click_to_pause),
            sub_languages: self.sub_languages.stringValue().to_string().trim().to_owned(),
            audio_languages: self.audio_languages.stringValue().to_string().trim().to_owned(),
            sub_font: SUB_FONTS
                .get(self.sub_font.indexOfSelectedItem().max(0) as usize)
                .map(|f| (*f).to_owned())
                .unwrap_or_else(|| base.sub_font.clone()),
            sub_size: self.sub_size.doubleValue().round() as u32,
            sub_color: hex_from_color(&self.sub_color.color()).unwrap_or_else(|| base.sub_color.clone()),
            sub_outline: (self.sub_outline.doubleValue() * 10.0).round() / 10.0,
            sub_background: on(&self.sub_background),
            sub_bold: on(&self.sub_bold),
            sub_position: self.sub_position.doubleValue().round() as u32,
            sub_override_ass: on(&self.sub_override),
            translate: TranslateMode::ALL
                .get(self.translate.indexOfSelectedItem().max(0) as usize)
                .copied()
                .unwrap_or(TranslateMode::Off),
            translate_to: match self.translate_to.indexOfSelectedItem() {
                i if i <= 0 => "auto".to_owned(),
                i => TRANSLATE_LANGUAGES
                    .get(i as usize - 1)
                    .map(|(c, _)| (*c).to_owned())
                    .unwrap_or_else(|| "auto".into()),
            },
            study: on(&self.study),
            study_script: StudyScript::ALL
                .get(self.study_script.indexOfSelectedItem().max(0) as usize)
                .copied()
                .unwrap_or(StudyScript::Furigana),
            study_pause: on(&self.study_pause),
            jimaku_key: self.jimaku_key.stringValue().to_string().chars().filter(|c| c.is_ascii_graphic()).collect(),
        }
    }
}
