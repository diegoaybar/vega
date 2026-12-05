use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::runtime::Sel;
use objc2::{msg_send, sel, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSColor, NSColorSpace, NSColorWell, NSPopUpButton, NSSlider, NSTabView,
    NSTabViewItem, NSTextAlignment, NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::NSString;

use crate::anilist::TokenStatus;
use crate::config::{OptionKind, Plugin, Quality};
use crate::deepl::{self, KeyStatus};
use crate::i18n::{tr, trf, LANGUAGES, T};
use crate::settings::{
    audio_language_index, normalize_color, Provider, Settings, TranslateMode, AUDIO_LANGUAGES, SUB_FONTS,
    TRANSLATE_LANGUAGES,
};
use crate::ui::widgets::{rect, system_font, PassView, WEIGHT_BOLD, WEIGHT_REGULAR};

const WIDTH: f64 = 560.0;
const HEIGHT: f64 = 660.0;
const LABEL_W: f64 = 200.0;
const CONTROL_X: f64 = 228.0;
const ROW_H: f64 = 34.0;
const QUALITIES: [Quality; 3] = [Quality::Efficient, Quality::Balanced, Quality::High];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Subtitles,
    Translation,
    /// The Extensions tab, showing the extension with this id (or the first).
    Extensions(String),
}

impl SettingsTab {
    /// `name` is the tab; `extension` picks an extension on the Extensions tab.
    pub fn parse(name: &str, extension: &str) -> SettingsTab {
        match name.trim().to_ascii_lowercase().as_str() {
            "subtitles" | "subs" => SettingsTab::Subtitles,
            "translation" | "translate" | "deepl" => SettingsTab::Translation,
            "extensions" | "extension" | "plugins" | "plugin" => SettingsTab::Extensions(extension.trim().to_owned()),
            _ => SettingsTab::General,
        }
    }
}

/// One option control on the Extensions tab.
enum OptionControl {
    Text(Retained<NSTextField>),
    Bool(Retained<NSButton>),
    Choice(Retained<NSPopUpButton>, Vec<String>),
}

struct OptionField {
    key: String,
    control: OptionControl,
    /// What its value is checked against ("anilist"), the line showing the
    /// answer and the value that answer is for.
    verify: String,
    status: Option<Retained<NSTextField>>,
    checked: std::cell::RefCell<String>,
}

struct ExtensionPage {
    id: String,
    /// The script name mpv knows the plugin by, which names its script-opts file.
    script: String,
    dir: std::path::PathBuf,
    view: Retained<PassView>,
    enabled: Retained<NSButton>,
    was_enabled: bool,
    restart_note: Retained<NSTextField>,
    fields: Vec<OptionField>,
}

/// What the Extensions tab currently shows for one extension.
pub struct ExtensionValues {
    pub script: String,
    pub dir: std::path::PathBuf,
    pub enabled: bool,
    pub options: Vec<(String, String)>,
}

pub struct SettingsWindow {
    window: Retained<NSWindow>,
    tabs: Retained<NSTabView>,
    language: Retained<NSPopUpButton>,
    quality: Retained<NSPopUpButton>,
    hdr: Retained<NSButton>,
    click_to_pause: Retained<NSButton>,
    auto_update: Retained<NSButton>,
    audio_language: Retained<NSPopUpButton>,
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
    translator: Retained<NSPopUpButton>,
    deepl_key: Retained<NSTextField>,
    deepl_status: Retained<NSTextField>,
    restart_note: Retained<NSTextField>,
    update_status: Retained<NSTextField>,
    extension_popup: Option<Retained<NSPopUpButton>>,
    extensions: Vec<ExtensionPage>,
    /// Pages opened by the option link buttons, indexed by the button's tag.
    links: Vec<String>,
    initial_language: String,
}

struct Form<'a> {
    mtm: MainThreadMarker,
    view: Retained<PassView>,
    target: &'a AnyObject,
    action: Sel,
    y: f64,
}

impl<'a> Form<'a> {
    fn new(mtm: MainThreadMarker, target: &'a AnyObject) -> Self {
        Form { mtm, view: PassView::new(mtm), target, action: sel!(settingsChanged:), y: 20.0 }
    }

    fn with_action(mtm: MainThreadMarker, target: &'a AnyObject, action: Sel) -> Self {
        Form { mtm, view: PassView::new(mtm), target, action, y: 0.0 }
    }

    fn button(&mut self, title: &str, action: Sel, width: f64) -> Retained<NSButton> {
        let button: Retained<NSButton> = unsafe {
            msg_send![NSButton::class(), buttonWithTitle: &*NSString::from_str(title), target: self.target, action: action]
        };
        self.place(&button, width, 28.0);
        button
    }

    /// A secondary-text paragraph of up to `lines` lines under the controls.
    fn paragraph(&mut self, text: &str, lines: usize) -> Retained<NSTextField> {
        let field = NSTextField::wrappingLabelWithString(&NSString::from_str(text), self.mtm);
        field.setFont(Some(&system_font(11.0, WEIGHT_REGULAR)));
        field.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let height = 15.0 * lines as f64;
        field.setFrame(rect(CONTROL_X, self.y - 4.0, 300.0, height));
        self.view.addSubview(&field);
        self.y += height + 6.0;
        field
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
        connect(&popup, self.target, self.action);
        self.place(&popup, 260.0, 26.0);
        popup
    }

    fn checkbox(&mut self, title: &str, on: bool) -> Retained<NSButton> {
        let button: Retained<NSButton> = unsafe {
            msg_send![NSButton::class(), checkboxWithTitle: &*NSString::from_str(title), target: self.target, action: self.action]
        };
        button.setState(on.into());
        self.place(&button, 310.0, 22.0);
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
        connect(&field, self.target, self.action);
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
        connect(&field, self.target, self.action);
        self.place(&field, 260.0, 24.0);
        field
    }

    /// A bold heading that starts a group of options.
    fn section(&mut self, title: &str) {
        self.y += 6.0;
        let field = NSTextField::labelWithString(&NSString::from_str(title), self.mtm);
        field.setFont(Some(&system_font(13.0, WEIGHT_BOLD)));
        field.setFrame(rect(24.0, self.y, WIDTH - 48.0, 18.0));
        self.view.addSubview(&field);
        self.y += 26.0;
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

/// 500000 → "500,000".
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn connect(control: &objc2_app_kit::NSControl, target: &AnyObject, action: Sel) {
    unsafe {
        control.setTarget(Some(target));
        control.setAction(Some(action));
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
    let c = |shift: u32| f64::from((v >> shift) & 0xFF) / 255.0;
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
    /// `values` reads an extension option's saved value (None: not set).
    pub fn new(
        mtm: MainThreadMarker,
        target: &AnyObject,
        s: &Settings,
        plugins: &[Plugin],
        values: impl Fn(&Plugin, &str) -> Option<String>,
    ) -> Self {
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
        let language_index = LANGUAGES.iter().position(|(c, _)| *c == s.language).map_or(0, |i| i + 1);
        let language = general.popup(tr(T::Language), &language_items, language_index);
        let restart_note = general.note(tr(T::RestartToApply));
        restart_note.setHidden(true);
        let quality_items = [tr(T::QualityEfficient), tr(T::QualityBalanced), tr(T::QualityHigh)];
        let quality_index = QUALITIES.iter().position(|q| *q == s.quality).unwrap_or(0);
        let quality = general.popup(tr(T::Quality), &quality_items, quality_index);
        let hdr = general.checkbox(tr(T::Hdr), s.hdr);
        let click_to_pause = general.checkbox(tr(T::ClickToPause), s.click_to_pause);
        let mut audio_items = vec![tr(T::FileDefault)];
        audio_items.extend(AUDIO_LANGUAGES.iter().map(|(name, _)| *name));
        let audio_index = audio_language_index(&s.audio_languages).map_or(0, |i| i + 1);
        let audio_language = general.popup(tr(T::AudioLanguages), &audio_items, audio_index);
        general.paragraph(tr(T::LanguagesHint), 2);
        let auto_update = general.checkbox(tr(T::AutoUpdate), s.auto_update);
        let check: Retained<NSButton> = unsafe {
            msg_send![NSButton::class(), buttonWithTitle: &*NSString::from_str(tr(T::CheckNow)), target: target, action: sel!(checkForUpdates:)]
        };
        general.place(&check, 160.0, 28.0);
        let update_status = general.note("");
        update_status.setSelectable(true);
        // Room for three lines: the version, the check result and a long error.
        update_status.setFrame(rect(CONTROL_X, general.y - 32.0, 300.0, 46.0));
        general.y += 16.0;

        let mut subs = Form::new(mtm, target);
        let font_index = SUB_FONTS.iter().position(|f| *f == s.sub_font).unwrap_or(0);
        let sub_font = subs.popup(tr(T::Font), SUB_FONTS, font_index);
        let sub_size = subs.slider(tr(T::Size), f64::from(s.sub_size), 24.0, 80.0);
        subs.label(tr(T::Color));
        let sub_color = NSColorWell::initWithFrame(NSColorWell::alloc(mtm), rect(0.0, 0.0, 10.0, 10.0));
        sub_color.setColor(&color_from_hex(&s.sub_color));
        connect(&sub_color, target, sel!(settingsChanged:));
        subs.place(&sub_color, 52.0, 24.0);
        let sub_outline = subs.slider(tr(T::Outline), s.sub_outline, 0.0, 4.0);
        let sub_position = subs.slider(tr(T::Position), f64::from(s.sub_position), 60.0, 100.0);
        let sub_bold = subs.checkbox(tr(T::Bold), s.sub_bold);
        let sub_background = subs.checkbox(tr(T::BackgroundBox), s.sub_background);
        let sub_override = subs.checkbox(tr(T::OverrideAss), s.sub_override_ass);

        let mut links = Vec::new();
        let mut trans = Form::new(mtm, target);
        let translate_items = [tr(T::TranslateOff), tr(T::TranslateReplace), tr(T::TranslateBoth)];
        let translate_index = TranslateMode::ALL.iter().position(|m| *m == s.translate).unwrap_or(0);
        let translate = trans.popup(tr(T::TranslateSubtitles), &translate_items, translate_index);
        let mut target_items: Vec<&str> = vec![tr(T::Automatic)];
        target_items.extend(TRANSLATE_LANGUAGES.iter().map(|(_, name)| *name));
        let target_index = TRANSLATE_LANGUAGES.iter().position(|(c, _)| *c == s.translate_to).map_or(0, |i| i + 1);
        let translate_to = trans.popup(tr(T::TranslateTo), &target_items, target_index);
        trans.y += 8.0;
        let translator_items = [tr(T::TranslatorApple), tr(T::TranslatorDeepL)];
        let translator_index = Provider::ALL.iter().position(|p| *p == s.translate_provider).unwrap_or(0);
        let translator = trans.popup(tr(T::Translator), &translator_items, translator_index);
        trans.paragraph(tr(T::TranslationHint), 3);
        trans.y += 8.0;
        let deepl_key = trans.secret(tr(T::DeepLKey), &s.deepl_key);
        deepl_key.setPlaceholderString(Some(&NSString::from_str("xxxxxxxx-xxxx-…:fx")));
        let deepl_status = trans.note("");
        deepl_status.setSelectable(true);
        let get_key = trans.button(tr(T::DeepLGetKey), sel!(openExtensionLink:), 200.0);
        get_key.setTag(links.len() as isize);
        links.push(deepl::ACCOUNT_URL.to_owned());
        trans.paragraph(tr(T::DeepLKeyHint), 4);

        let (ext_view, extension_popup, extensions, height) = extensions_tab(mtm, target, plugins, &values, &mut links);
        window.setContentSize(objc2_foundation::NSSize::new(WIDTH, height));

        let tabs = NSTabView::initWithFrame(NSTabView::alloc(mtm), rect(0.0, 0.0, WIDTH, height));
        tab(&tabs, tr(T::General), &general.view);
        tab(&tabs, tr(T::Subtitles), &subs.view);
        tab(&tabs, tr(T::TranslationTab), &trans.view);
        tab(&tabs, tr(T::Extensions), &ext_view);
        window.setContentView(Some(&tabs));
        window.center();

        SettingsWindow {
            window,
            tabs,
            language,
            quality,
            hdr,
            click_to_pause,
            auto_update,
            audio_language,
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
            translator,
            deepl_key,
            deepl_status,
            restart_note,
            update_status,
            extension_popup,
            extensions,
            links,
            initial_language: s.language.clone(),
        }
    }

    /// Mirrors changes made from the subtitle menu.
    pub fn sync_translation(&self, s: &Settings) {
        let translate = TranslateMode::ALL.iter().position(|m| *m == s.translate).unwrap_or(0);
        self.translate.selectItemAtIndex(translate as isize);
    }

    pub fn set_deepl_status(&self, status: &KeyStatus) {
        let (text, color) = match status {
            KeyStatus::Empty => (String::new(), NSColor::secondaryLabelColor()),
            KeyStatus::Checking => (tr(T::DeepLKeyChecking).to_owned(), NSColor::secondaryLabelColor()),
            KeyStatus::Valid { used, limit } => (
                trf(T::DeepLKeyWorks, &format!("{} / {}", thousands(*used), thousands(*limit))),
                NSColor::systemGreenColor(),
            ),
            KeyStatus::Rejected => (tr(T::DeepLKeyRejected).to_owned(), NSColor::systemRedColor()),
            KeyStatus::Unreachable(e) => (format!("{} ({e})", tr(T::DeepLOffline)), NSColor::systemOrangeColor()),
        };
        self.deepl_status.setStringValue(&NSString::from_str(&text));
        self.deepl_status.setTextColor(Some(&color));
    }

    /// Fields to check whose value changed since the last check, as
    /// (page, field, value). Each is shown as being checked.
    pub fn tokens_to_check(&self) -> Vec<(usize, usize, String)> {
        let mut out = Vec::new();
        for (p, page) in self.extensions.iter().enumerate() {
            for (i, f) in page.fields.iter().enumerate() {
                let OptionControl::Text(c) = &f.control else { continue };
                if f.verify != "anilist" {
                    continue;
                }
                let value = crate::anilist::clean_token(&c.stringValue().to_string());
                if *f.checked.borrow() == value && !value.is_empty() {
                    continue;
                }
                f.checked.replace(value.clone());
                let status = if value.is_empty() { TokenStatus::Empty } else { TokenStatus::Checking };
                self.set_token_status(p, i, &value, &status);
                if status == TokenStatus::Checking {
                    out.push((p, i, value));
                }
            }
        }
        out
    }

    /// Shows a check's answer, unless the field was changed again meanwhile.
    pub fn set_token_status(&self, page: usize, field: usize, value: &str, status: &TokenStatus) {
        let Some(f) = self.extensions.get(page).and_then(|p| p.fields.get(field)) else { return };
        let Some(line) = &f.status else { return };
        if *f.checked.borrow() != value {
            return;
        }
        let (text, color) = match status {
            TokenStatus::Empty => (String::new(), NSColor::secondaryLabelColor()),
            TokenStatus::Checking => (tr(T::AniListChecking).to_owned(), NSColor::secondaryLabelColor()),
            TokenStatus::Valid { name, days_left } => {
                let mut text = trf(T::AniListSignedIn, name);
                if let Some(days) = days_left.filter(|d| *d < 30) {
                    text = format!("{text} · {}", trf(T::AniListExpiresSoon, &days.to_string()));
                }
                (text, NSColor::systemGreenColor())
            }
            TokenStatus::Incomplete => (tr(T::AniListIncomplete).to_owned(), NSColor::systemRedColor()),
            TokenStatus::Expired => (tr(T::AniListExpired).to_owned(), NSColor::systemRedColor()),
            TokenStatus::Rejected => (tr(T::AniListRejected).to_owned(), NSColor::systemRedColor()),
            TokenStatus::Unreachable(e) => (format!("{} ({e})", tr(T::AniListOffline)), NSColor::systemOrangeColor()),
        };
        line.setStringValue(&NSString::from_str(&text));
        line.setTextColor(Some(&color));
    }

    pub fn set_update_status(&self, text: &str) {
        self.update_status.setStringValue(&NSString::from_str(text));
    }

    pub fn select_tab(&self, tab: &SettingsTab) {
        let index = match tab {
            SettingsTab::General => 0,
            SettingsTab::Subtitles => 1,
            SettingsTab::Translation => 2,
            SettingsTab::Extensions(id) => {
                if let Some(i) = self.extensions.iter().position(|e| e.id == *id || e.script == *id) {
                    self.show_extension(i);
                }
                3
            }
        };
        self.tabs.selectTabViewItemAtIndex(index);
    }

    /// Shows the page of the extension picked in the popup.
    pub fn extension_selected(&self) {
        if let Some(popup) = &self.extension_popup {
            self.show_extension(popup.indexOfSelectedItem().max(0) as usize);
        }
    }

    fn show_extension(&self, index: usize) {
        if let Some(popup) = &self.extension_popup {
            popup.selectItemAtIndex(index as isize);
        }
        for (i, page) in self.extensions.iter().enumerate() {
            page.view.setHidden(i != index);
        }
    }

    pub fn link(&self, tag: isize) -> Option<&str> {
        usize::try_from(tag).ok().and_then(|i| self.links.get(i)).map(String::as_str)
    }

    /// Every extension's enabled state and option values as shown. Also
    /// reveals the restart note on pages whose enabled state changed.
    pub fn read_extensions(&self) -> Vec<ExtensionValues> {
        self.extensions
            .iter()
            .map(|page| {
                let enabled = page.enabled.state() != 0;
                page.restart_note.setHidden(enabled == page.was_enabled);
                for f in &page.fields {
                    let on = enabled;
                    match &f.control {
                        OptionControl::Text(c) => c.setEnabled(on),
                        OptionControl::Bool(c) => c.setEnabled(on),
                        OptionControl::Choice(c, _) => c.setEnabled(on),
                    }
                }
                let options = page
                    .fields
                    .iter()
                    .map(|f| {
                        let value = match &f.control {
                            OptionControl::Text(c) if f.verify == "anilist" => {
                                let shown = c.stringValue().to_string();
                                let token = crate::anilist::clean_token(&shown);
                                if token != shown {
                                    c.setStringValue(&NSString::from_str(&token));
                                }
                                token
                            }
                            OptionControl::Text(c) => c.stringValue().to_string().trim().to_owned(),
                            OptionControl::Bool(c) => if c.state() != 0 { "yes" } else { "no" }.to_owned(),
                            OptionControl::Choice(c, choices) => {
                                choices.get(c.indexOfSelectedItem().max(0) as usize).cloned().unwrap_or_default()
                            }
                        };
                        (f.key.clone(), value)
                    })
                    .collect();
                ExtensionValues { script: page.script.clone(), dir: page.dir.clone(), enabled, options }
            })
            .collect()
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
            LANGUAGES.get(language_index as usize - 1).map_or_else(|| "auto".into(), |(c, _)| (*c).to_owned())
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
            audio_languages: match self.audio_language.indexOfSelectedItem() {
                i if i > 0 => AUDIO_LANGUAGES.get(i as usize - 1).map_or_else(String::new, |(_, a)| (*a).to_owned()),
                _ => String::new(),
            },
            sub_font: SUB_FONTS
                .get(self.sub_font.indexOfSelectedItem().max(0) as usize)
                .map_or_else(|| base.sub_font.clone(), |f| (*f).to_owned()),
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
                i => TRANSLATE_LANGUAGES.get(i as usize - 1).map_or_else(|| "auto".into(), |(c, _)| (*c).to_owned()),
            },
            translate_provider: Provider::ALL
                .get(self.translator.indexOfSelectedItem().max(0) as usize)
                .copied()
                .unwrap_or(Provider::Apple),
            deepl_key: self.deepl_key.stringValue().to_string().trim().to_owned(),
        }
    }
}

/// Builds the Extensions tab: a popup choosing the extension, and below it
/// one page per extension with its description, an Enabled checkbox and the
/// options its plugin.toml declares.
fn extensions_tab(
    mtm: MainThreadMarker,
    target: &AnyObject,
    plugins: &[Plugin],
    values: &impl Fn(&Plugin, &str) -> Option<String>,
    links: &mut Vec<String>,
) -> (Retained<PassView>, Option<Retained<NSPopUpButton>>, Vec<ExtensionPage>, f64) {
    let mut head = Form::with_action(mtm, target, sel!(extensionSelected:));
    head.y = 20.0;
    if plugins.is_empty() {
        head.paragraph(tr(T::NoPlugins), 1);
        head.button(tr(T::OpenPluginsFolder), sel!(openPluginsFolder:), 200.0);
        return (head.view, None, Vec::new(), HEIGHT);
    }
    let names: Vec<&str> = plugins.iter().map(|p| p.manifest.name.as_str()).collect();
    let popup = head.popup(tr(T::Extension), &names, 0);
    let top = head.y + 6.0;
    // Pages are as tall as the tallest one needs, and the window grows to fit.
    let mut page_height = HEIGHT - top - 110.0;

    let mut pages = Vec::new();
    for (i, plugin) in plugins.iter().enumerate() {
        let m = &plugin.manifest;
        let mut form = Form::with_action(mtm, target, sel!(extensionChanged:));
        let enabled = form.checkbox(tr(T::EnabledLabel), plugin.enabled);
        let restart_note = form.note(tr(T::RestartToApply));
        restart_note.setHidden(true);
        form.y -= 18.0;
        if !m.description.is_empty() {
            let lines = (m.description.chars().count() / 48 + 1).min(4);
            form.paragraph(&m.description, lines);
        }
        let byline = match (m.version.is_empty(), m.author.is_empty()) {
            (false, false) => format!("{} {} · {}", tr(T::VersionLabel), m.version, m.author),
            (false, true) => format!("{} {}", tr(T::VersionLabel), m.version),
            (true, false) => m.author.clone(),
            (true, true) => String::new(),
        };
        if !byline.is_empty() {
            form.paragraph(&byline, 1);
        }
        form.y += 8.0;

        let mut fields = Vec::new();
        let mut section = "";
        for o in &m.options {
            if !o.section.is_empty() && o.section != section {
                section = &o.section;
                form.section(section);
            }
            let value = values(plugin, &o.key).unwrap_or_else(|| o.default.clone());
            let control = match &o.kind {
                OptionKind::Bool => {
                    let on = crate::config::bool_value(&value).unwrap_or(false);
                    OptionControl::Bool(form.checkbox(&o.label, on))
                }
                OptionKind::Choice(choices) => {
                    let items: Vec<&str> = choices.iter().map(String::as_str).collect();
                    let index = choices.iter().position(|c| *c == value).unwrap_or(0);
                    OptionControl::Choice(form.popup(&o.label, &items, index), choices.clone())
                }
                OptionKind::Secret => OptionControl::Text(form.secret(&o.label, &value)),
                OptionKind::Text => OptionControl::Text(form.text(&o.label, &value, &o.default)),
            };
            let status = (!o.verify.is_empty()).then(|| {
                // Two lines, so a long answer doesn't run into the help below.
                let y = form.y;
                let note = form.note("");
                note.setSelectable(true);
                note.setFrame(rect(CONTROL_X, y - 6.0, 300.0, 34.0));
                form.y += 12.0;
                note
            });
            if !o.help.is_empty() {
                let lines = (o.help.chars().count() / 52 + 1).min(3);
                form.paragraph(&o.help, lines);
            }
            if !o.link.is_empty() {
                let title = if o.link_label.is_empty() { tr(T::LearnMore) } else { o.link_label.as_str() };
                let button = form.button(title, sel!(openExtensionLink:), 180.0);
                button.setTag(links.len() as isize);
                links.push(o.link.clone());
            }
            fields.push(OptionField {
                key: o.key.clone(),
                control,
                verify: o.verify.clone(),
                status,
                checked: std::cell::RefCell::new(String::new()),
            });
        }
        if m.options.is_empty() {
            form.paragraph(tr(T::NoExtensionOptions), 1);
        }
        if !plugin.enabled {
            for f in &fields {
                match &f.control {
                    OptionControl::Text(c) => c.setEnabled(false),
                    OptionControl::Bool(c) => c.setEnabled(false),
                    OptionControl::Choice(c, _) => c.setEnabled(false),
                }
            }
        }
        page_height = page_height.max(form.y + 8.0);
        form.view.setHidden(i != 0);
        head.view.addSubview(&form.view);
        pages.push(ExtensionPage {
            id: m.id.clone(),
            script: crate::config::script_name(plugin),
            dir: plugin.dir.clone(),
            view: form.view,
            enabled,
            was_enabled: plugin.enabled,
            restart_note,
            fields,
        });
    }
    for page in &pages {
        page.view.setFrame(rect(0.0, top, WIDTH, page_height));
    }
    head.y = top + page_height + 8.0;
    head.button(tr(T::OpenPluginsFolder), sel!(openPluginsFolder:), 200.0);
    (head.view, Some(popup), pages, top + page_height + 110.0)
}
