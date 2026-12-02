//! The Japanese study line: a clickable overlay that shows the Japanese
//! subtitle word by word with furigana and romaji, plus the word card that
//! opens when a word is clicked.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{define_class, msg_send, sel, AllocAnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBezierPath, NSButton, NSColor, NSCursor, NSEvent, NSFont, NSPopover, NSResponder, NSTextField, NSView,
    NSViewController,
};
use objc2_foundation::{NSAttributedString, NSPoint, NSRect, NSSize, NSString};

use crate::japanese::dict::{Match, ATTRIBUTION};
use crate::japanese::romaji::{has_kanji, to_romaji};
use crate::japanese::tokenize::Token;
use crate::settings::StudyScript;
use crate::ui::widgets::{rect, system_font, WEIGHT_MEDIUM, WEIGHT_REGULAR, WEIGHT_SEMIBOLD};
use crate::ui::with_controller;

const TRACKING_OPTIONS: usize = 0x01 | 0x02 | 0x80 | 0x200;

struct Piece {
    text: String,
    ruby: Option<String>,
    x: f64,
    w: f64,
}

struct Placed {
    index: usize,
    rect: NSRect,
    pieces: Vec<Piece>,
    romaji: Option<String>,
    word: bool,
}

pub struct StudyIvars {
    tokens: RefCell<Vec<Token>>,
    placed: RefCell<Vec<Placed>>,
    script: Cell<StudyScript>,
    size: Cell<f64>,
    hover: Cell<Option<usize>>,
    /// Character range (start, len) of the word whose card is open.
    selected: Cell<Option<(usize, usize)>>,
    height: Cell<f64>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaStudyView"]
    #[ivars = StudyIvars]
    pub struct StudyView;

    impl StudyView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            let Some(superview) = (unsafe { self.superview() }) else { return std::ptr::null_mut() };
            let p = self.convertPoint_fromView(point, Some(&superview));
            if self.word_at(p).is_some() {
                let me: *const NSView = &**self;
                me as *mut NSView
            } else {
                std::ptr::null_mut()
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            self.set_hover(self.word_at(p));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.set_hover(None);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            if let Some(index) = self.word_at(p) {
                with_controller(|c| c.study_word_clicked(index));
            }
        }

        // Clicks on words stay here: without these the player would toggle pause.
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {}

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            let hand = NSCursor::pointingHandCursor();
            for placed in self.ivars().placed.borrow().iter().filter(|p| p.word) {
                self.addCursorRect_cursor(placed.rect, &hand);
            }
        }
    }
);

fn font(size: f64, bold: bool) -> Retained<NSFont> {
    let name = NSString::from_str(if bold { "HiraginoSans-W6" } else { "HiraginoSans-W3" });
    let custom: Option<Retained<NSFont>> = unsafe { msg_send![NSFont::class(), fontWithName: &*name, size: size] };
    custom.unwrap_or_else(|| system_font(size, if bold { WEIGHT_SEMIBOLD } else { WEIGHT_REGULAR }))
}

fn attributed(text: &str, font: &NSFont, color: &NSColor, stroke: Option<f64>) -> Retained<NSAttributedString> {
    unsafe {
        let dict: Retained<AnyObject> = msg_send![AnyClass::get(c"NSMutableDictionary").unwrap(), new];
        let set = |key: &NSString, value: &AnyObject| {
            let _: () = msg_send![&*dict, setObject: value, forKey: key];
        };
        set(objc2_app_kit::NSFontAttributeName, font.as_ref());
        match stroke {
            Some(width) => {
                let black = NSColor::colorWithWhite_alpha(0.0, 0.92);
                set(objc2_app_kit::NSStrokeColorAttributeName, black.as_ref());
                let w: Retained<AnyObject> = msg_send![AnyClass::get(c"NSNumber").unwrap(), numberWithDouble: width];
                set(objc2_app_kit::NSStrokeWidthAttributeName, &w);
                let shadow = objc2_app_kit::NSShadow::new();
                shadow.setShadowColor(Some(&NSColor::colorWithWhite_alpha(0.0, 0.6)));
                shadow.setShadowBlurRadius(3.0);
                shadow.setShadowOffset(NSSize::new(0.0, -1.0));
                set(objc2_app_kit::NSShadowAttributeName, shadow.as_ref());
            }
            None => set(objc2_app_kit::NSForegroundColorAttributeName, color.as_ref()),
        }
        msg_send![NSAttributedString::alloc(), initWithString: &*NSString::from_str(text), attributes: &*dict]
    }
}

fn text_size(text: &str, font: &NSFont) -> NSSize {
    if text.is_empty() {
        return NSSize::new(0.0, 0.0);
    }
    let s = attributed(text, font, &NSColor::whiteColor(), None);
    unsafe { msg_send![&*s, size] }
}

/// Draws outlined subtitle-style text with its top-left corner at `at`.
fn draw_text(text: &str, font: &NSFont, color: &NSColor, at: NSPoint) {
    if text.is_empty() {
        return;
    }
    let outline = font.pointSize() * 0.16;
    let stroke = attributed(text, font, color, Some(outline.clamp(2.0, 6.0) / font.pointSize() * 100.0));
    let fill = attributed(text, font, color, None);
    unsafe {
        let _: () = msg_send![&*stroke, drawAtPoint: at];
        let _: () = msg_send![&*fill, drawAtPoint: at];
    }
}

fn romaji_punctuation(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '。' => '.',
            '、' => ',',
            '！' => '!',
            '？' => '?',
            '「' | '」' | '『' | '』' => '"',
            '（' => '(',
            '）' => ')',
            '　' => ' ',
            '…' => '…',
            c => c,
        })
        .collect()
}

impl StudyView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let ivars = StudyIvars {
            tokens: RefCell::new(Vec::new()),
            placed: RefCell::new(Vec::new()),
            script: Cell::new(StudyScript::Furigana),
            size: Cell::new(28.0),
            hover: Cell::new(None),
            selected: Cell::new(None),
            height: Cell::new(0.0),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: rect(0.0, 0.0, 100.0, 40.0)] };
        unsafe {
            let alloc: objc2::rc::Allocated<AnyObject> = msg_send![objc2_app_kit::NSTrackingArea::class(), alloc];
            let area: Retained<AnyObject> = msg_send![
                alloc,
                initWithRect: rect(0.0, 0.0, 0.0, 0.0),
                options: TRACKING_OPTIONS,
                owner: &*view,
                userInfo: Option::<&AnyObject>::None
            ];
            let _: () = msg_send![&*view, addTrackingArea: &*area];
        }
        view
    }

    pub fn set_tokens(&self, tokens: Vec<Token>) {
        *self.ivars().tokens.borrow_mut() = tokens;
        self.ivars().hover.set(None);
        self.ivars().selected.set(None);
    }

    pub fn token(&self, index: usize) -> Option<Token> {
        self.ivars().tokens.borrow().get(index).cloned()
    }

    pub fn has_text(&self) -> bool {
        self.ivars().tokens.borrow().iter().any(|t| !t.text.trim().is_empty())
    }

    pub fn set_style(&self, script: StudyScript, size: f64) {
        self.ivars().script.set(script);
        self.ivars().size.set(size);
    }

    pub fn select(&self, range: Option<(usize, usize)>) {
        self.ivars().selected.set(range);
        self.setNeedsDisplay(true);
    }

    pub fn word_rect(&self, index: usize) -> Option<NSRect> {
        self.ivars().placed.borrow().iter().find(|p| p.index == index).map(|p| p.rect)
    }

    fn set_hover(&self, hover: Option<usize>) {
        if self.ivars().hover.get() != hover {
            self.ivars().hover.set(hover);
            self.setNeedsDisplay(true);
        }
    }

    fn word_at(&self, p: NSPoint) -> Option<usize> {
        self.ivars()
            .placed
            .borrow()
            .iter()
            .find(|t| {
                t.word
                    && p.x >= t.rect.origin.x
                    && p.x <= t.rect.origin.x + t.rect.size.width
                    && p.y >= t.rect.origin.y
                    && p.y <= t.rect.origin.y + t.rect.size.height
            })
            .map(|t| t.index)
    }

    fn fonts(&self) -> (Retained<NSFont>, Retained<NSFont>, Retained<NSFont>) {
        let size = self.ivars().size.get();
        let romaji = system_font((size * 0.46).max(10.0), WEIGHT_MEDIUM);
        (font(size, true), font((size * 0.5).max(9.0), true), romaji)
    }

    fn row_heights(&self) -> (f64, f64, f64) {
        let size = self.ivars().size.get();
        match self.ivars().script.get() {
            StudyScript::Furigana => (size * 0.62, size * 1.3, 0.0),
            StudyScript::FuriganaRomaji => (size * 0.62, size * 1.3, size * 0.62),
            StudyScript::Kana | StudyScript::Romaji => (0.0, size * 1.3, 0.0),
        }
    }

    /// Lays the line out for `width` and returns the height it needs.
    pub fn measure(&self, width: f64) -> f64 {
        let script = self.ivars().script.get();
        let (main_font, ruby_font, romaji_font) = self.fonts();
        let (ruby_h, main_h, romaji_h) = self.row_heights();
        let box_h = ruby_h + main_h + romaji_h;
        let size = self.ivars().size.get();
        let gap = if script == StudyScript::Romaji { size * 0.28 } else { 2.0 };
        let max_w = (width * 0.92).max(100.0);

        let tokens = self.ivars().tokens.borrow();
        let mut rows: Vec<Vec<Placed>> = vec![Vec::new()];
        let mut row_w = 0.0;
        for (index, token) in tokens.iter().enumerate() {
            if token.text.trim().is_empty() && script != StudyScript::Romaji {
                continue;
            }
            let mut pieces = Vec::new();
            let mut x = 0.0;
            let mut push = |text: String, ruby: Option<String>| {
                let tw = text_size(&text, &main_font).width;
                let rw = ruby.as_deref().map(|r| text_size(r, &ruby_font).width).unwrap_or(0.0);
                let w = tw.max(rw);
                pieces.push(Piece { text, ruby, x, w });
                x += w;
            };
            match script {
                StudyScript::Romaji => {
                    push(if token.word { token.romaji.clone() } else { romaji_punctuation(&token.text) }, None)
                }
                StudyScript::Kana if token.word && has_kanji(&token.text) => push(token.reading.clone(), None),
                StudyScript::Kana => push(token.text.clone(), None),
                StudyScript::Furigana | StudyScript::FuriganaRomaji => {
                    for seg in &token.segments {
                        push(seg.text.clone(), seg.ruby.clone());
                    }
                }
            }
            let romaji = (script == StudyScript::FuriganaRomaji && token.word).then(|| token.romaji.clone());
            let romaji_w = romaji.as_deref().map(|r| text_size(r, &romaji_font).width + 4.0).unwrap_or(0.0);
            let w = x.max(romaji_w);
            if w > x {
                let shift = (w - x) / 2.0;
                pieces.iter_mut().for_each(|p| p.x += shift);
            }
            // Never start a line with punctuation (。、！ …).
            if row_w > 0.0 && row_w + gap + w > max_w && token.word {
                rows.push(Vec::new());
                row_w = 0.0;
            }
            let x0 = if row_w > 0.0 { row_w + gap } else { 0.0 };
            row_w = x0 + w;
            rows.last_mut().unwrap().push(Placed {
                index,
                rect: rect(x0, 0.0, w, box_h),
                pieces,
                romaji,
                word: token.word,
            });
        }
        drop(tokens);

        let mut placed = Vec::new();
        let line_gap = size * 0.12;
        for (r, row) in rows.into_iter().enumerate() {
            let total = row.last().map(|p| p.rect.origin.x + p.rect.size.width).unwrap_or(0.0);
            let offset = ((width - total) / 2.0).round();
            let y = r as f64 * (box_h + line_gap);
            for mut p in row {
                p.rect.origin.x += offset;
                p.rect.origin.y = y;
                placed.push(p);
            }
        }
        let rows_used = placed.iter().map(|p| p.rect.origin.y).fold(-1.0f64, f64::max);
        let height = if placed.is_empty() { 0.0 } else { rows_used + box_h };
        *self.ivars().placed.borrow_mut() = placed;
        self.ivars().height.set(height);
        if let Some(window) = self.window() {
            window.invalidateCursorRectsForView(self);
        }
        self.setNeedsDisplay(true);
        height
    }

    fn draw(&self) {
        let (main_font, ruby_font, romaji_font) = self.fonts();
        let (ruby_h, main_h, _) = self.row_heights();
        let size = self.ivars().size.get();
        let white = NSColor::whiteColor();
        let ruby_color = NSColor::colorWithWhite_alpha(1.0, 0.88);
        let romaji_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.66, 0.86, 1.0, 1.0);
        let hover = self.ivars().hover.get();
        let selected = self.ivars().selected.get();
        let tokens = self.ivars().tokens.borrow();
        for placed in self.ivars().placed.borrow().iter() {
            let token = &tokens[placed.index];
            let in_selection = selected.is_some_and(|(s, l)| token.start < s + l && token.start + token.len > s);
            if placed.word && (in_selection || hover == Some(placed.index)) {
                let alpha = if in_selection { 0.3 } else { 0.16 };
                NSColor::colorWithWhite_alpha(1.0, alpha).setFill();
                let r = placed.rect;
                let bg = rect(r.origin.x - 3.0, r.origin.y, r.size.width + 6.0, r.size.height);
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bg, 6.0, 6.0).fill();
            }
            let (x0, y0) = (placed.rect.origin.x, placed.rect.origin.y);
            for piece in &placed.pieces {
                let tw = text_size(&piece.text, &main_font).width;
                let main_y = y0 + ruby_h + (main_h - size * 1.2) / 2.0;
                draw_text(&piece.text, &main_font, &white, NSPoint::new(x0 + piece.x + (piece.w - tw) / 2.0, main_y));
                if let Some(ruby) = &piece.ruby {
                    let rw = text_size(ruby, &ruby_font).width;
                    let at = NSPoint::new(x0 + piece.x + (piece.w - rw) / 2.0, y0 + 1.0);
                    draw_text(ruby, &ruby_font, &ruby_color, at);
                }
            }
            if let Some(romaji) = &placed.romaji {
                let rw = text_size(romaji, &romaji_font).width;
                let at = NSPoint::new(x0 + (placed.rect.size.width - rw) / 2.0, y0 + ruby_h + main_h - 2.0);
                draw_text(romaji, &romaji_font, &romaji_color, at);
            }
        }
    }

    /// Opens the macOS dictionary panel for `word` over the word at `index`.
    pub fn show_definition(&self, word: &str, index: usize) {
        let Some(r) = self.word_rect(index) else { return };
        let (main_font, _, _) = self.fonts();
        let (ruby_h, _, _) = self.row_heights();
        let text = attributed(word, &main_font, &NSColor::whiteColor(), None);
        let point = NSPoint::new(r.origin.x, r.origin.y + ruby_h + main_font.ascender());
        unsafe {
            let _: () = msg_send![self, showDefinitionForAttributedString: &*text, atPoint: point];
        }
    }
}

/// Readable names for the JMdict part-of-speech codes learners meet most.
fn pos_name(code: &str) -> String {
    let name = match code {
        "n" => "noun",
        "v1" => "ichidan verb",
        "vk" => "kuru verb",
        "vs" => "suru noun",
        "vs-i" | "vs-s" => "suru verb",
        "vt" => "transitive",
        "vi" => "intransitive",
        "adj-i" => "i-adjective",
        "adj-na" => "na-adjective",
        "adj-no" => "no-adjective",
        "adv" => "adverb",
        "exp" => "expression",
        "prt" => "particle",
        "int" => "interjection",
        "pn" => "pronoun",
        "ctr" => "counter",
        "suf" => "suffix",
        "pref" => "prefix",
        "conj" => "conjunction",
        "aux-v" => "auxiliary verb",
        "cop" => "copula",
        c if c.starts_with("v5") => "godan verb",
        c => return c.to_owned(),
    };
    name.to_owned()
}

/// Everything shown on a word card.
pub struct Card {
    pub surface: String,
    pub reading: String,
    pub found: Option<Match>,
    pub status: Option<String>,
}

pub struct WordPopover {
    pub popover: Retained<NSPopover>,
    view: Retained<NSView>,
    body: Retained<NSTextField>,
    translation: Retained<NSTextField>,
    buttons: Vec<Retained<NSButton>>,
    footer: Retained<NSTextField>,
    /// Headword shown on the card, for Look Up and Copy.
    pub word: String,
    /// Line the card belongs to, so a late translation lands in the right card.
    pub line: String,
}

const CARD_W: f64 = 340.0;
const PAD: f64 = 14.0;

fn append(text: &objc2_foundation::NSMutableAttributedString, s: &str, font: &NSFont, color: &NSColor) {
    let piece = attributed(s, font, color, None);
    text.appendAttributedString(&piece);
}

fn card_text(card: &Card) -> Retained<objc2_foundation::NSMutableAttributedString> {
    let text = objc2_foundation::NSMutableAttributedString::new();
    let primary = NSColor::labelColor();
    let secondary = NSColor::secondaryLabelColor();
    let tertiary = NSColor::tertiaryLabelColor();
    let accent = NSColor::controlAccentColor();
    let Some(found) = &card.found else {
        append(&text, &card.surface, &font(24.0, true), &primary);
        let romaji = to_romaji(&card.reading);
        append(&text, &format!("\n{}  ·  {}", card.reading, romaji), &system_font(13.0, WEIGHT_REGULAR), &secondary);
        if let Some(status) = &card.status {
            append(&text, &format!("\n\n{status}"), &system_font(13.0, WEIGHT_REGULAR), &tertiary);
        }
        return text;
    };
    for (i, entry) in found.entries.iter().enumerate() {
        let head = entry.headword(&found.base).to_owned();
        let reading = entry.readings.first().cloned().unwrap_or_default();
        if i == 0 {
            append(&text, &head, &font(24.0, true), &primary);
            if entry.common {
                append(&text, "  common", &system_font(11.0, WEIGHT_SEMIBOLD), &accent);
            }
            let mut sub = String::new();
            if reading != head {
                sub.push_str(&format!("{reading}  ·  "));
            }
            sub.push_str(&to_romaji(&reading));
            append(&text, &format!("\n{sub}"), &system_font(13.0, WEIGHT_REGULAR), &secondary);
            if !found.reasons.is_empty() {
                let reasons: Vec<&str> = found.reasons.iter().rev().copied().collect();
                let note = format!("\n{} ← {}", found.surface, reasons.join(" · "));
                append(&text, &note, &system_font(12.0, WEIGHT_MEDIUM), &accent);
            }
        } else {
            let label = if reading != head { format!("\n\n{head}  {reading}") } else { format!("\n\n{head}") };
            append(&text, &label, &font(15.0, true), &primary);
        }
        let limit = if i == 0 { 5 } else { 2 };
        for (n, sense) in entry.senses.iter().take(limit).enumerate() {
            append(&text, &format!("\n{}. ", n + 1), &system_font(13.0, WEIGHT_SEMIBOLD), &secondary);
            if !sense.pos.is_empty() {
                let pos: Vec<String> = sense.pos.iter().map(|p| pos_name(p)).collect();
                append(&text, &format!("{}  ", pos.join(", ")), &system_font(11.0, WEIGHT_MEDIUM), &secondary);
            }
            append(&text, &sense.glosses, &system_font(13.0, WEIGHT_REGULAR), &primary);
        }
    }
    text
}

fn wrapping_label(mtm: MainThreadMarker) -> Retained<NSTextField> {
    let field = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
    field.setSelectable(true);
    field.setPreferredMaxLayoutWidth(CARD_W - PAD * 2.0);
    field
}

impl WordPopover {
    pub fn new(mtm: MainThreadMarker, target: &AnyObject, card: &Card, line: &str) -> Self {
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, CARD_W, 100.0));
        let body = wrapping_label(mtm);
        let translation = wrapping_label(mtm);
        translation.setFont(Some(&system_font(12.0, WEIGHT_REGULAR)));
        translation.setTextColor(Some(&NSColor::secondaryLabelColor()));
        translation.setHidden(true);
        let footer = NSTextField::labelWithString(&NSString::from_str(ATTRIBUTION), mtm);
        footer.setFont(Some(&system_font(10.0, WEIGHT_REGULAR)));
        footer.setTextColor(Some(&NSColor::tertiaryLabelColor()));
        let button = |title: &str, action: Sel| -> Retained<NSButton> {
            let b: Retained<NSButton> = unsafe {
                msg_send![NSButton::class(), buttonWithTitle: &*NSString::from_str(title), target: target, action: action]
            };
            b.setControlSize(objc2_app_kit::NSControlSize::Small);
            b
        };
        let buttons = vec![
            button(crate::i18n::tr(crate::i18n::T::LookUp), sel!(studyLookUp:)),
            button(crate::i18n::tr(crate::i18n::T::Copy), sel!(studyCopy:)),
        ];
        for v in [&*body, &*translation, &*footer] {
            view.addSubview(v);
        }
        for b in &buttons {
            view.addSubview(b);
        }
        let controller = NSViewController::new(mtm);
        controller.setView(&view);
        let popover = NSPopover::new(mtm);
        popover.setContentViewController(Some(&controller));
        popover.setBehavior(objc2_app_kit::NSPopoverBehavior::Transient);
        popover.setAnimates(true);
        unsafe {
            let _: () = msg_send![&*popover, setDelegate: target];
        }
        let word = card
            .found
            .as_ref()
            .and_then(|m| m.entries.first().map(|e| e.headword(&m.base).to_owned()))
            .unwrap_or_else(|| card.surface.clone());
        let this = WordPopover { popover, view, body, translation, buttons, footer, word, line: line.to_owned() };
        this.set_card(card);
        this
    }

    pub fn set_card(&self, card: &Card) {
        self.body.setAttributedStringValue(&card_text(card));
        self.relayout();
    }

    pub fn set_translation(&self, text: Option<&str>) {
        match text {
            Some(t) => {
                self.translation.setStringValue(&NSString::from_str(t));
                self.translation.setHidden(false);
            }
            None => self.translation.setHidden(true),
        }
        self.relayout();
    }

    fn relayout(&self) {
        let inner = CARD_W - PAD * 2.0;
        let fit = |f: &NSTextField| f.fittingSize().height.ceil();
        let body_h = fit(&self.body);
        let tr_h = if self.translation.isHidden() { 0.0 } else { fit(&self.translation) };
        let button_h = 24.0;
        let footer_h = 14.0;
        let mut height = PAD + body_h + 10.0;
        if tr_h > 0.0 {
            height += tr_h + 10.0;
        }
        height += button_h + 8.0 + footer_h + PAD;
        // NSView is not flipped: lay out from the bottom up.
        let mut y = PAD;
        self.footer.setFrame(rect(PAD, y, inner, footer_h));
        y += footer_h + 8.0;
        let mut x = PAD - 6.0;
        for b in &self.buttons {
            b.sizeToFit();
            let w = b.frame().size.width;
            b.setFrame(rect(x, y, w, button_h));
            x += w + 4.0;
        }
        y += button_h + 10.0;
        if tr_h > 0.0 {
            self.translation.setFrame(rect(PAD, y, inner, tr_h));
            y += tr_h + 10.0;
        }
        self.body.setFrame(rect(PAD, y, inner, body_h));
        self.view.setFrameSize(NSSize::new(CARD_W, height));
        self.popover.setContentSize(NSSize::new(CARD_W, height));
    }

    pub fn show(&self, anchor: NSRect, view: &NSView) {
        self.popover.showRelativeToRect_ofView_preferredEdge(anchor, view, objc2_foundation::NSRectEdge::MinY);
    }
}
