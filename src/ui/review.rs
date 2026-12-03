//! The flashcard window: reviews wordbook words that are due, one card at a
//! time. The front shows the word; the back its reading, meaning and the
//! sentence it was saved from. Space reveals, 1/2/3 answer.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{msg_send, sel, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSButton, NSColor, NSTextAlignment, NSTextField, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSMutableAttributedString, NSString};

use crate::i18n::{tr, trf, T};
use crate::japanese::romaji::to_romaji;
use crate::ui::controller::format_time;
use crate::ui::study::japanese_font;
use crate::ui::widgets::{rect, system_font, WEIGHT_MEDIUM, WEIGHT_REGULAR};
use crate::ui::wordcard::{attributed, FlippedView};
use crate::wordbook::Word;

const W: f64 = 500.0;
const H: f64 = 440.0;
const PAD: f64 = 24.0;

pub const ANSWER_AGAIN: isize = 0;
pub const ANSWER_GOOD: isize = 1;
pub const ANSWER_KNOWN: isize = 2;

pub struct ReviewWindow {
    pub window: Retained<NSWindow>,
    progress: Retained<NSTextField>,
    front: Retained<NSTextField>,
    back: Retained<NSTextField>,
    message: Retained<NSTextField>,
    show: Retained<NSButton>,
    answers: Vec<Retained<NSButton>>,
    review_all: Retained<NSButton>,
}

fn button(title: &str, target: &AnyObject, action: Sel, key: &str, tag: isize) -> Retained<NSButton> {
    let b: Retained<NSButton> = unsafe {
        msg_send![NSButton::class(), buttonWithTitle: &*NSString::from_str(title), target: target, action: action]
    };
    b.setKeyEquivalent(&NSString::from_str(key));
    b.setTag(tag);
    b
}

fn centered(mtm: MainThreadMarker) -> Retained<NSTextField> {
    let f = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
    f.setAlignment(NSTextAlignment::Center);
    f.setSelectable(true);
    f
}

fn back_text(word: &Word) -> Retained<NSMutableAttributedString> {
    let text = NSMutableAttributedString::new();
    let push = |s: &str, font: &objc2_app_kit::NSFont, color: &NSColor| {
        text.appendAttributedString(&attributed(s, font, color, None));
    };
    let primary = NSColor::labelColor();
    let secondary = NSColor::secondaryLabelColor();
    let mut reading = String::new();
    if word.reading != word.word && !word.reading.is_empty() {
        reading.push_str(&format!("{}  ·  ", word.reading));
    }
    reading.push_str(&to_romaji(&word.reading));
    push(&reading, &japanese_font(16.0, false), &secondary);
    push(&format!("\n{}", word.gloss), &system_font(16.0, WEIGHT_MEDIUM), &primary);
    if !word.sentence.is_empty() {
        push("\n\n", &system_font(8.0, WEIGHT_REGULAR), &primary);
        let font = japanese_font(17.0, false);
        match word.sentence.split_once(&word.word) {
            Some((before, after)) => {
                push(before, &font, &primary);
                push(&word.word, &japanese_font(17.0, true), &NSColor::controlAccentColor());
                push(after, &font, &primary);
            }
            None => push(&word.sentence, &font, &primary),
        }
        if !word.translation.is_empty() {
            push(&format!("\n{}", word.translation), &system_font(13.0, WEIGHT_REGULAR), &secondary);
        }
    }
    if !word.source.is_empty() {
        let source = format!("\n\n{}  ·  {}", word.source, format_time(word.time));
        push(&source, &system_font(11.0, WEIGHT_REGULAR), &NSColor::tertiaryLabelColor());
    }
    text
}

impl ReviewWindow {
    pub fn new(mtm: MainThreadMarker, target: &AnyObject) -> Self {
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect(0.0, 0.0, W, H),
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&NSString::from_str(tr(T::ReviewTitle)));
        let content = FlippedView::new(mtm, rect(0.0, 0.0, W, H));
        window.setContentView(Some(&content));

        let progress = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        progress.setFont(Some(&system_font(12.0, WEIGHT_MEDIUM)));
        progress.setTextColor(Some(&NSColor::secondaryLabelColor()));
        progress.setAlignment(NSTextAlignment::Center);
        let front = centered(mtm);
        front.setFont(Some(&japanese_font(44.0, true)));
        let back = centered(mtm);
        back.setPreferredMaxLayoutWidth(W - PAD * 2.0);
        let message = centered(mtm);
        message.setFont(Some(&system_font(14.0, WEIGHT_REGULAR)));
        message.setTextColor(Some(&NSColor::secondaryLabelColor()));
        message.setPreferredMaxLayoutWidth(W - PAD * 2.0);

        let show = button(tr(T::ShowAnswer), target, sel!(reviewReveal:), " ", 0);
        let answers = vec![
            button(&format!("{}  1", tr(T::Again)), target, sel!(reviewAnswer:), "1", ANSWER_AGAIN),
            button(&format!("{}  2", tr(T::Good)), target, sel!(reviewAnswer:), "2", ANSWER_GOOD),
            button(&format!("{}  3", tr(T::WordKnown)), target, sel!(reviewAnswer:), "3", ANSWER_KNOWN),
        ];
        let review_all = button(tr(T::ReviewAll), target, sel!(reviewAll:), "", 0);
        let export = button(tr(T::ExportAnki), target, sel!(exportAnki:), "", 0);
        export.setControlSize(objc2_app_kit::NSControlSize::Small);

        progress.setFrame(rect(PAD, 16.0, W - PAD * 2.0, 18.0));
        front.setFrame(rect(PAD, 56.0, W - PAD * 2.0, 64.0));
        back.setFrame(rect(PAD, 132.0, W - PAD * 2.0, H - 132.0 - 110.0));
        message.setFrame(rect(PAD, 140.0, W - PAD * 2.0, 80.0));
        let bw = 130.0;
        show.setFrame(rect((W - 200.0) / 2.0, H - 92.0, 200.0, 32.0));
        review_all.setFrame(rect((W - 200.0) / 2.0, H - 92.0, 200.0, 32.0));
        for (i, b) in answers.iter().enumerate() {
            let x = (W - bw * 3.0 - 16.0) / 2.0 + i as f64 * (bw + 8.0);
            b.setFrame(rect(x, H - 92.0, bw, 32.0));
        }
        export.sizeToFit();
        let ew = export.frame().size.width;
        export.setFrame(rect((W - ew) / 2.0, H - 40.0, ew, 22.0));
        for v in [&*progress as &NSView, &front, &back, &message, &show, &review_all, &export] {
            content.addSubview(v);
        }
        for b in &answers {
            content.addSubview(b);
        }
        window.center();
        ReviewWindow { window, progress, front, back, message, show, answers, review_all }
    }

    /// Shows a card: `done` of `total` reviewed so far, answer hidden or shown.
    pub fn show_card(&self, word: &Word, done: usize, total: usize, revealed: bool) {
        self.message.setHidden(true);
        self.review_all.setHidden(true);
        self.progress.setStringValue(&NSString::from_str(&trf(T::ReviewProgress, &format!("{} / {total}", done + 1))));
        self.front.setStringValue(&NSString::from_str(&word.word));
        self.front.setHidden(false);
        self.back.setAttributedStringValue(&back_text(word));
        self.back.setHidden(!revealed);
        self.show.setHidden(revealed);
        for b in &self.answers {
            b.setHidden(!revealed);
        }
    }

    /// No card to show: a message, and optionally "Review All Anyway".
    pub fn show_message(&self, text: &str, offer_all: bool) {
        self.progress.setStringValue(&NSString::from_str(""));
        self.front.setHidden(true);
        self.back.setHidden(true);
        self.show.setHidden(true);
        for b in &self.answers {
            b.setHidden(true);
        }
        self.message.setStringValue(&NSString::from_str(text));
        self.message.setHidden(false);
        self.review_all.setHidden(!offer_all);
    }
}
