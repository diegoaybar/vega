//! The word card: the popover that opens when a word on the study line is
//! clicked. A Dictionary tab (headword, reading, badges, every sense and a
//! kanji breakdown) and a Translation tab for the whole line.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{define_class, msg_send, sel, AllocAnyThread, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSButton, NSColor, NSControlSize, NSFont, NSPopover, NSResponder, NSScrollView, NSSegmentedControl, NSTextField,
    NSView, NSViewController,
};
use objc2_foundation::{NSArray, NSAttributedString, NSMutableAttributedString, NSRect, NSSize, NSString};

use crate::i18n::{tr, trf, T};
use crate::japanese::dict::{Match, ATTRIBUTION};
use crate::japanese::kanji::Kanji;
use crate::japanese::romaji::to_romaji;
use crate::ui::study::japanese_font;
use crate::ui::widgets::{rect, system_font, WEIGHT_MEDIUM, WEIGHT_REGULAR, WEIGHT_SEMIBOLD};
use crate::wordbook::Status;

const CARD_W: f64 = 360.0;
const PAD: f64 = 14.0;
const MAX_BODY: f64 = 380.0;
const TAB_DICTIONARY: isize = 0;
const TAB_TRANSLATION: isize = 1;

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaFlippedView"]
    pub struct FlippedView;

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl FlippedView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: frame] }
    }
}

/// Readable names for the JMdict part-of-speech codes learners meet most.
pub fn pos_name(code: &str) -> String {
    let name = match code {
        "n" => "noun",
        "v1" => "ichidan verb",
        "vk" => "kuru verb",
        "vs" => "suru noun",
        "vs-i" | "vs-s" => "suru verb",
        "vt" => "transitive",
        "vi" => "intransitive",
        "adj-i" => "i-adjective",
        "adj-ix" => "ii/yoi adjective",
        "adj-na" => "na-adjective",
        "adj-no" => "no-adjective",
        "adj-pn" => "pre-noun adjectival",
        "adj-t" => "taru adjective",
        "adv" => "adverb",
        "adv-to" => "to-adverb",
        "exp" => "expression",
        "prt" => "particle",
        "int" => "interjection",
        "pn" => "pronoun",
        "ctr" => "counter",
        "suf" => "suffix",
        "pref" => "prefix",
        "conj" => "conjunction",
        "aux-v" => "auxiliary verb",
        "aux-adj" => "auxiliary adjective",
        "cop" => "copula",
        "num" => "numeric",
        "n-suf" => "noun suffix",
        "n-pref" => "noun prefix",
        "n-adv" => "adverbial noun",
        "n-t" => "temporal noun",
        "v5r-i" => "godan verb (irregular)",
        "v5k-s" => "godan verb (iku)",
        c if c.starts_with("v5") => "godan verb",
        c => return c.to_owned(),
    };
    name.to_owned()
}

/// "Top 1.5k" style label for a frequency rank, plus how common that is
/// (0 = top 1,000, 1 = top 5,000, 2 = top 15,000, 3 = rarer).
pub fn rank_label(rank: u32) -> (String, u8) {
    let label = if rank < 1000 {
        rank.to_string()
    } else if rank % 1000 == 0 {
        format!("{}k", rank / 1000)
    } else {
        format!("{:.1}k", rank as f64 / 1000.0)
    };
    let band = match rank {
        0..=1000 => 0,
        1001..=5000 => 1,
        5001..=15000 => 2,
        _ => 3,
    };
    (trf(T::FrequencyTop, &label), band)
}

/// Short meaning for lists and flashcards: the first senses of the first entry.
pub fn short_gloss(found: &Match) -> String {
    let Some(entry) = found.entries.first() else { return String::new() };
    let mut out = Vec::new();
    for sense in entry.senses.iter().take(3) {
        out.push(sense.glosses.split("; ").take(3).collect::<Vec<_>>().join(", "));
    }
    out.join("; ")
}

/// Everything shown on a word card.
pub struct Card {
    pub surface: String,
    pub reading: String,
    pub found: Option<Match>,
    pub status: Option<String>,
    /// The kanji in the headword, with their KANJIDIC2 data.
    pub kanji: Vec<(char, Kanji)>,
}

impl Card {
    /// Dictionary form shown as the headword.
    pub fn headword(&self) -> String {
        self.found
            .as_ref()
            .and_then(|m| m.entries.first().map(|e| e.headword(&m.base).to_owned()))
            .unwrap_or_else(|| self.surface.clone())
    }

    /// Kana reading of the headword.
    pub fn headword_reading(&self) -> String {
        self.found
            .as_ref()
            .and_then(|m| m.entries.first().and_then(|e| e.readings.first().cloned()))
            .unwrap_or_else(|| self.reading.clone())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LineTranslation {
    Pending,
    Done(String),
    Unavailable(String),
}

pub fn attributed(
    text: &str,
    font: &NSFont,
    color: &NSColor,
    background: Option<&NSColor>,
) -> Retained<NSAttributedString> {
    unsafe {
        let dict: Retained<AnyObject> = msg_send![AnyClass::get(c"NSMutableDictionary").unwrap(), new];
        let set = |key: &NSString, value: &AnyObject| {
            let _: () = msg_send![&*dict, setObject: value, forKey: key];
        };
        set(objc2_app_kit::NSFontAttributeName, font.as_ref());
        set(objc2_app_kit::NSForegroundColorAttributeName, color.as_ref());
        if let Some(bg) = background {
            set(objc2_app_kit::NSBackgroundColorAttributeName, bg.as_ref());
        }
        msg_send![NSAttributedString::alloc(), initWithString: &*NSString::from_str(text), attributes: &*dict]
    }
}

struct Text(Retained<NSMutableAttributedString>);

impl Text {
    fn new() -> Self {
        Text(NSMutableAttributedString::new())
    }

    fn push(&self, s: &str, font: &NSFont, color: &NSColor) {
        self.0.appendAttributedString(&attributed(s, font, color, None));
    }

    /// A small tinted tag, like "Common".
    fn badge(&self, s: &str, color: &NSColor) {
        let bg = color.colorWithAlphaComponent(0.18);
        self.0.appendAttributedString(&attributed(
            &format!("\u{2009}{s}\u{2009}"),
            &system_font(11.0, WEIGHT_SEMIBOLD),
            color,
            Some(&bg),
        ));
        self.push("  ", &system_font(11.0, WEIGHT_REGULAR), color);
    }
}

pub fn band_color(band: u8) -> Retained<NSColor> {
    match band {
        0 => NSColor::systemGreenColor(),
        1 => NSColor::systemYellowColor(),
        2 => NSColor::systemOrangeColor(),
        _ => NSColor::systemGrayColor(),
    }
}

fn dictionary_text(card: &Card) -> Retained<NSMutableAttributedString> {
    let text = Text::new();
    let primary = NSColor::labelColor();
    let secondary = NSColor::secondaryLabelColor();
    let tertiary = NSColor::tertiaryLabelColor();
    let accent = NSColor::controlAccentColor();
    let small = system_font(11.0, WEIGHT_MEDIUM);
    let body = system_font(13.0, WEIGHT_REGULAR);
    let Some(found) = &card.found else {
        text.push(&card.surface, &japanese_font(26.0, true), &primary);
        let romaji = to_romaji(&card.reading);
        text.push(&format!("\n{}  ·  {}", card.reading, romaji), &body, &secondary);
        if let Some(status) = &card.status {
            text.push(&format!("\n\n{status}"), &body, &tertiary);
        }
        return text.0;
    };
    for (i, entry) in found.entries.iter().enumerate() {
        let reading = entry.readings.first().cloned().unwrap_or_default();
        // Alternatives that matched on their kana are shown in their usual spelling.
        let head = if i == 0 {
            entry.headword(&found.base).to_owned()
        } else {
            entry.kanji.first().unwrap_or(&reading).clone()
        };
        if i == 0 {
            text.push(&head, &japanese_font(26.0, true), &primary);
            let mut sub = String::new();
            if reading != head {
                sub.push_str(&format!("{reading}  ·  "));
            }
            sub.push_str(&to_romaji(&reading));
            text.push(&format!("\n{sub}\n"), &system_font(14.0, WEIGHT_REGULAR), &secondary);
            let mut badges = false;
            if entry.common {
                text.badge(tr(T::Common), &NSColor::systemGreenColor());
                badges = true;
            }
            if let Some(rank) = entry.rank {
                let (label, band) = rank_label(rank);
                text.badge(&label, &band_color(band));
                badges = true;
            }
            if !found.reasons.is_empty() {
                let reasons: Vec<&str> = found.reasons.iter().rev().copied().collect();
                text.badge(&format!("{} ← {}", found.surface, reasons.join(" · ")), &accent);
                badges = true;
            }
            if badges {
                text.push("\n", &small, &secondary);
            }
        } else {
            let label = if reading != head { format!("\n{head}  {reading}") } else { format!("\n{head}") };
            text.push(&label, &japanese_font(16.0, true), &primary);
            if entry.common {
                text.push("  ", &small, &secondary);
                text.badge(tr(T::Common), &NSColor::systemGreenColor());
            }
        }
        let mut last_pos: &[String] = &[];
        for (n, sense) in entry.senses.iter().enumerate() {
            if !sense.pos.is_empty() && sense.pos.as_slice() != last_pos {
                let pos: Vec<String> = sense.pos.iter().map(|p| pos_name(p)).collect();
                text.push(&format!("\n{}", pos.join(", ")), &small, &secondary);
                last_pos = &sense.pos;
            }
            text.push(&format!("\n{}. ", n + 1), &system_font(13.0, WEIGHT_SEMIBOLD), &secondary);
            text.push(&sense.glosses, &body, &primary);
        }
        text.push("\n", &small, &secondary);
    }
    if !card.kanji.is_empty() {
        text.push(&format!("\n{}", tr(T::KanjiHeader).to_uppercase()), &system_font(11.0, WEIGHT_SEMIBOLD), &tertiary);
        for (c, k) in &card.kanji {
            text.push(&format!("\n{c}  "), &japanese_font(22.0, true), &primary);
            text.push(&k.meanings.iter().take(4).cloned().collect::<Vec<_>>().join(", "), &body, &primary);
            text.push("  ", &body, &primary);
            if let Some(jlpt) = k.jlpt_label() {
                let band = match k.jlpt {
                    Some(4 | 3) => 0,
                    Some(2) => 1,
                    _ => 2,
                };
                text.badge(&format!("JLPT {jlpt}"), &band_color(band));
            }
            let mut readings = Vec::new();
            if !k.on.is_empty() {
                readings.push(k.on.iter().take(3).cloned().collect::<Vec<_>>().join("、"));
            }
            if !k.kun.is_empty() {
                readings.push(k.kun.iter().take(3).cloned().collect::<Vec<_>>().join("、"));
            }
            let mut facts = Vec::new();
            if let Some(g) = k.grade.filter(|g| *g <= 6) {
                facts.push(trf(T::GradeN, &g.to_string()));
            }
            if let Some(s) = k.strokes {
                facts.push(trf(T::StrokesN, &s.to_string()));
            }
            let line =
                [readings.join("   "), facts.join(" · ")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>();
            text.push(&format!("\n{}", line.join("   ·   ")), &japanese_font(11.0, false), &secondary);
        }
    }
    text.0
}

fn translation_text(line: &str, translation: &LineTranslation) -> Retained<NSMutableAttributedString> {
    let text = Text::new();
    text.push(line, &japanese_font(17.0, false), &NSColor::labelColor());
    text.push("\n\n", &system_font(8.0, WEIGHT_REGULAR), &NSColor::labelColor());
    match translation {
        LineTranslation::Done(t) => text.push(t, &system_font(15.0, WEIGHT_REGULAR), &NSColor::labelColor()),
        LineTranslation::Pending => {
            text.push(tr(T::Translating), &system_font(13.0, WEIGHT_REGULAR), &NSColor::secondaryLabelColor())
        }
        LineTranslation::Unavailable(why) => {
            text.push(why, &system_font(13.0, WEIGHT_REGULAR), &NSColor::secondaryLabelColor())
        }
    }
    text.0
}

pub struct WordPopover {
    pub popover: Retained<NSPopover>,
    view: Retained<FlippedView>,
    tabs: Retained<NSSegmentedControl>,
    scroll: Retained<NSScrollView>,
    document: Retained<FlippedView>,
    body: Retained<NSTextField>,
    /// Controls under the body (wordbook state, Look Up, Copy), left to right.
    pub controls: Vec<Retained<NSView>>,
    footer: Retained<NSTextField>,
    dictionary: Retained<NSMutableAttributedString>,
    translation: RefCell<LineTranslation>,
    tab: Cell<isize>,
    /// New / Learning / Known: the word's place in the wordbook.
    status: Retained<NSSegmentedControl>,
    /// Headword shown on the card, for Look Up, Copy and the wordbook.
    pub word: String,
    pub reading: String,
    pub gloss: String,
    /// Line the card belongs to, so a late translation lands in the right card.
    pub line: String,
}

fn segmented(labels: &[&str], target: &AnyObject, action: Sel) -> Retained<NSSegmentedControl> {
    let labels: Vec<Retained<NSString>> = labels.iter().map(|l| NSString::from_str(l)).collect();
    let array = NSArray::from_retained_slice(&labels);
    unsafe {
        msg_send![
            NSSegmentedControl::class(),
            segmentedControlWithLabels: &*array,
            trackingMode: 0usize,
            target: target,
            action: action
        ]
    }
}

pub fn small_button(title: &str, target: &AnyObject, action: Sel) -> Retained<NSButton> {
    let b: Retained<NSButton> = unsafe {
        msg_send![NSButton::class(), buttonWithTitle: &*NSString::from_str(title), target: target, action: action]
    };
    b.setControlSize(NSControlSize::Small);
    b
}

impl WordPopover {
    pub fn new(
        mtm: MainThreadMarker,
        target: &AnyObject,
        card: &Card,
        line: &str,
        tab: isize,
        extra: Vec<Retained<NSView>>,
    ) -> Self {
        let view = FlippedView::new(mtm, rect(0.0, 0.0, CARD_W, 100.0));
        let tabs = segmented(&[tr(T::DictionaryTab), tr(T::TranslationTab)], target, sel!(studyCardTab:));
        tabs.setControlSize(NSControlSize::Small);
        let body = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
        body.setSelectable(true);
        body.setPreferredMaxLayoutWidth(CARD_W - PAD * 2.0);
        let document = FlippedView::new(mtm, rect(0.0, 0.0, CARD_W - PAD * 2.0, 10.0));
        document.addSubview(&body);
        let scroll = NSScrollView::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&document));
        let footer = NSTextField::labelWithString(&NSString::from_str(ATTRIBUTION), mtm);
        footer.setFont(Some(&system_font(10.0, WEIGHT_REGULAR)));
        footer.setTextColor(Some(&NSColor::tertiaryLabelColor()));
        let status =
            segmented(&[tr(T::WordNew), tr(T::WordLearning), tr(T::WordKnown)], target, sel!(studyWordStatus:));
        status.setControlSize(NSControlSize::Small);
        status.setToolTip(Some(&NSString::from_str(tr(T::WordbookTip))));
        let mut controls = vec![Retained::into_super(Retained::into_super(status.clone()))];
        controls.extend(extra);
        for (title, action) in [(tr(T::LookUp), sel!(studyLookUp:)), (tr(T::Copy), sel!(studyCopy:))] {
            controls.push(Retained::into_super(Retained::into_super(small_button(title, target, action))));
        }
        view.addSubview(&tabs);
        view.addSubview(&scroll);
        view.addSubview(&footer);
        for c in &controls {
            view.addSubview(c);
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
        let this = WordPopover {
            popover,
            view,
            tabs,
            scroll,
            document,
            body,
            controls,
            footer,
            dictionary: dictionary_text(card),
            translation: RefCell::new(LineTranslation::Pending),
            tab: Cell::new(TAB_DICTIONARY),
            status,
            word: card.headword(),
            reading: card.headword_reading(),
            gloss: card.found.as_ref().map(short_gloss).unwrap_or_default(),
            line: line.to_owned(),
        };
        this.show_tab(tab);
        this
    }

    /// Shows the word's wordbook status (None = not saved).
    pub fn set_status(&self, status: Option<Status>) {
        self.status.setSelectedSegment(match status {
            None => 0,
            Some(Status::Learning) => 1,
            Some(Status::Known) => 2,
        });
    }

    /// The status the user picked.
    pub fn selected_status(&self) -> Option<Status> {
        match self.status.selectedSegment() {
            1 => Some(Status::Learning),
            2 => Some(Status::Known),
            _ => None,
        }
    }

    pub fn translation(&self) -> Option<String> {
        match &*self.translation.borrow() {
            LineTranslation::Done(t) => Some(t.clone()),
            _ => None,
        }
    }

    /// The tab the user picked in the segmented control.
    pub fn selected_tab(&self) -> isize {
        self.tabs.selectedSegment()
    }

    pub fn show_tab(&self, tab: isize) {
        let tab = if tab == TAB_TRANSLATION { TAB_TRANSLATION } else { TAB_DICTIONARY };
        self.tab.set(tab);
        self.tabs.setSelectedSegment(tab);
        self.refresh();
    }

    pub fn set_translation(&self, translation: LineTranslation) {
        *self.translation.borrow_mut() = translation;
        if self.tab.get() == TAB_TRANSLATION {
            self.refresh();
        }
    }

    fn refresh(&self) {
        if self.tab.get() == TAB_TRANSLATION {
            self.body.setAttributedStringValue(&translation_text(&self.line, &self.translation.borrow()));
        } else {
            self.body.setAttributedStringValue(&self.dictionary);
        }
        self.relayout();
    }

    pub fn relayout(&self) {
        let inner = CARD_W - PAD * 2.0;
        let body_h = self.body.fittingSize().height.ceil();
        let visible_h = body_h.min(MAX_BODY);
        let (tabs_h, row_h, footer_h) = (22.0, 24.0, 14.0);

        let mut y = PAD;
        self.tabs.sizeToFit();
        let tw = self.tabs.frame().size.width;
        self.tabs.setFrame(rect(((CARD_W - tw) / 2.0).round(), y, tw, tabs_h));
        y += tabs_h + 10.0;
        self.body.setFrame(rect(0.0, 0.0, inner, body_h));
        self.document.setFrameSize(NSSize::new(inner, body_h));
        self.scroll.setFrame(rect(PAD, y, inner, visible_h));
        self.scroll.contentView().scrollToPoint(objc2_foundation::NSPoint::new(0.0, 0.0));
        y += visible_h + 10.0;
        let mut x = PAD - 6.0;
        for c in &self.controls {
            if let Some(control) = c.downcast_ref::<objc2_app_kit::NSControl>() {
                control.sizeToFit();
            }
            let w = c.frame().size.width;
            c.setFrame(rect(x, y, w, row_h));
            x += w + 6.0;
        }
        y += row_h + 6.0;
        self.footer.setFrame(rect(PAD, y, inner, footer_h));
        let height = y + footer_h + PAD - 4.0;
        self.view.setFrameSize(NSSize::new(CARD_W, height));
        self.popover.setContentSize(NSSize::new(CARD_W, height));
    }

    pub fn show(&self, anchor: NSRect, view: &NSView) {
        self.popover.showRelativeToRect_ofView_preferredEdge(anchor, view, objc2_foundation::NSRectEdge::MinY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_labels() {
        assert_eq!(rank_label(500).1, 0);
        assert!(rank_label(500).0.contains("500"));
        assert!(rank_label(1500).0.contains("1.5k"));
        assert_eq!(rank_label(1500).1, 1);
        assert!(rank_label(12000).0.contains("12k"));
        assert_eq!(rank_label(12000).1, 2);
        assert_eq!(rank_label(20000).1, 3);
    }
}
