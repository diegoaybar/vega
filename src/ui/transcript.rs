//! The transcript panel: every line of the episode's subtitles beside the
//! video, the current one highlighted; click a line to jump to it. Rows are
//! laid out once per width and only the visible ones are drawn.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{define_class, msg_send, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBezierPath, NSButton, NSColor, NSCursor, NSEvent, NSResponder, NSScrollView, NSTextField, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
};
use objc2_foundation::{NSAttributedString, NSPoint, NSRect, NSSize, NSString};

use crate::i18n::{tr, T};
use crate::subtitles::Cue;
use crate::ui::controller::format_time;
use crate::ui::study::japanese_font;
use crate::ui::widgets::{icon_button, mono_digit_font, rect, system_font, WEIGHT_MEDIUM, WEIGHT_SEMIBOLD};
use crate::ui::with_controller;
use crate::ui::wordcard::attributed;

pub const PANEL_W: f64 = 340.0;
const HEADER_H: f64 = 44.0;
const TIME_W: f64 = 50.0;
const ROW_PAD: f64 = 7.0;
const SIDE: f64 = 10.0;
/// After the user scrolls, leave the list where they put it for this long.
const HOLD_AFTER_SCROLL: Duration = Duration::from_secs(5);
const TRACKING_OPTIONS: usize = 0x01 | 0x02 | 0x80 | 0x200;

pub struct ListIvars {
    cues: RefCell<Vec<Cue>>,
    /// (y, height) of each row.
    rows: RefCell<Vec<(f64, f64)>>,
    current: Cell<Option<usize>>,
    hover: Cell<Option<usize>>,
    width: Cell<f64>,
    scrolled: Cell<Option<Instant>>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaTranscriptList"]
    #[ivars = ListIvars]
    pub struct TranscriptList;

    impl TranscriptList {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            self.draw(dirty);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            self.set_hover(self.row_at(p.y));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.set_hover(None);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            let p = self.convertPoint_fromView(event.locationInWindow(), None);
            if let Some(index) = self.row_at(p.y) {
                let start = self.ivars().cues.borrow()[index].start;
                with_controller(|c| c.transcript_jump(start));
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {}

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            self.ivars().scrolled.set(Some(Instant::now()));
            unsafe {
                let _: () = msg_send![super(self), scrollWheel: event];
            }
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::pointingHandCursor());
        }
    }
);

fn text_for(cue: &Cue, current: bool) -> Retained<NSAttributedString> {
    let color = NSColor::colorWithWhite_alpha(1.0, if current { 1.0 } else { 0.78 });
    attributed(&cue.text, &japanese_font(14.0, current), &color, None)
}

fn time_for(cue: &Cue, current: bool) -> Retained<NSAttributedString> {
    let color =
        if current { NSColor::colorWithWhite_alpha(1.0, 0.9) } else { NSColor::colorWithWhite_alpha(1.0, 0.45) };
    attributed(&format_time(cue.start), &mono_digit_font(11.0, WEIGHT_MEDIUM), &color, None)
}

fn text_height(text: &NSAttributedString, width: f64) -> f64 {
    // NSStringDrawingUsesLineFragmentOrigin
    let r: NSRect = unsafe { msg_send![text, boundingRectWithSize: NSSize::new(width, 10_000.0), options: 1usize] };
    r.size.height.ceil()
}

impl TranscriptList {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ListIvars {
            cues: RefCell::new(Vec::new()),
            rows: RefCell::new(Vec::new()),
            current: Cell::new(None),
            hover: Cell::new(None),
            width: Cell::new(0.0),
            scrolled: Cell::new(None),
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: rect(0.0, 0.0, PANEL_W, 10.0)] };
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

    fn text_width(&self) -> f64 {
        (self.ivars().width.get() - SIDE * 2.0 - TIME_W - 8.0).max(60.0)
    }

    /// Lays the rows out for `width`; returns the total height.
    fn layout_rows(&self, width: f64) -> f64 {
        self.ivars().width.set(width);
        let tw = self.text_width();
        let mut y = 4.0;
        let rows: Vec<(f64, f64)> = self
            .ivars()
            .cues
            .borrow()
            .iter()
            .map(|cue| {
                // Measure in the bold face so highlighting never needs a relayout.
                let h = text_height(&text_for(cue, true), tw).max(16.0) + ROW_PAD * 2.0;
                let row = (y, h);
                y += h;
                row
            })
            .collect();
        *self.ivars().rows.borrow_mut() = rows;
        let height = y + 4.0;
        self.setFrameSize(NSSize::new(width, height));
        if let Some(window) = self.window() {
            window.invalidateCursorRectsForView(self);
        }
        self.setNeedsDisplay(true);
        height
    }

    fn row_at(&self, y: f64) -> Option<usize> {
        let rows = self.ivars().rows.borrow();
        let i = rows.partition_point(|(top, _)| *top <= y).checked_sub(1)?;
        let (top, h) = rows[i];
        (y < top + h).then_some(i)
    }

    fn row_rect(&self, i: usize) -> Option<NSRect> {
        let (y, h) = *self.ivars().rows.borrow().get(i)?;
        Some(rect(SIDE / 2.0, y, self.ivars().width.get() - SIDE, h))
    }

    fn set_hover(&self, hover: Option<usize>) {
        let old = self.ivars().hover.replace(hover);
        if old != hover {
            for r in [old, hover].into_iter().flatten().filter_map(|i| self.row_rect(i)) {
                self.setNeedsDisplayInRect(r);
            }
        }
    }

    fn draw(&self, dirty: NSRect) {
        let cues = self.ivars().cues.borrow();
        let rows = self.ivars().rows.borrow();
        let (current, hover) = (self.ivars().current.get(), self.ivars().hover.get());
        let tw = self.text_width();
        let first = rows.partition_point(|(y, h)| y + h < dirty.origin.y);
        for (i, (y, h)) in rows.iter().enumerate().skip(first) {
            if *y > dirty.origin.y + dirty.size.height {
                break;
            }
            let is_current = current == Some(i);
            if is_current || hover == Some(i) {
                let color = if is_current {
                    NSColor::controlAccentColor().colorWithAlphaComponent(0.45)
                } else {
                    NSColor::colorWithWhite_alpha(1.0, 0.08)
                };
                color.setFill();
                if let Some(r) = self.row_rect(i) {
                    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 8.0, 8.0).fill();
                }
            }
            let cue = &cues[i];
            unsafe {
                let time = time_for(cue, is_current);
                let _: () = msg_send![&*time, drawAtPoint: NSPoint::new(SIDE + 6.0, y + ROW_PAD + 2.0)];
                let text = text_for(cue, is_current);
                let r = rect(SIDE + TIME_W, y + ROW_PAD, tw, h - ROW_PAD * 2.0 + 2.0);
                let _: () = msg_send![&*text, drawWithRect: r, options: 1usize];
            }
        }
    }
}

/// The panel: a dark material column with a header and the scrolling list.
pub struct TranscriptPanel {
    pub view: Retained<NSView>,
    title: Retained<NSTextField>,
    close: Retained<NSButton>,
    scroll: Retained<NSScrollView>,
    list: Retained<TranscriptList>,
    message: Retained<NSTextField>,
    /// The file the cues came from, so they're only read again when it changes.
    pub source: RefCell<Option<String>>,
}

impl TranscriptPanel {
    pub fn new(mtm: MainThreadMarker, target: &AnyObject, close_action: Sel) -> Self {
        let effect = NSVisualEffectView::new(mtm);
        effect.setMaterial(NSVisualEffectMaterial::HUDWindow);
        effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        effect.setState(NSVisualEffectState::Active);
        unsafe {
            let name = NSString::from_str("NSAppearanceNameVibrantDark");
            let appearance: Option<Retained<AnyObject>> =
                msg_send![objc2_app_kit::NSAppearance::class(), appearanceNamed: &*name];
            if let Some(a) = appearance {
                let _: () = msg_send![&*effect, setAppearance: &*a];
            }
        }
        let view: Retained<NSView> = Retained::into_super(effect);
        // Swallows clicks on the panel's background, which would otherwise
        // reach the player and pause it or toggle full screen.
        let backing = crate::ui::widgets::ChromeView::new(mtm);
        backing.setAutoresizingMask(
            objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
                | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        view.addSubview(&backing);
        let title = NSTextField::labelWithString(&NSString::from_str(tr(T::Transcript)), mtm);
        title.setFont(Some(&system_font(13.0, WEIGHT_SEMIBOLD)));
        title.setTextColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.9)));
        let close = icon_button(mtm, "xmark", 12.0, WEIGHT_SEMIBOLD, target, close_action, tr(T::Close));
        let list = TranscriptList::new(mtm);
        let scroll = NSScrollView::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&list));
        let message = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
        message.setFont(Some(&system_font(12.0, WEIGHT_MEDIUM)));
        message.setTextColor(Some(&NSColor::colorWithWhite_alpha(1.0, 0.55)));
        message.setHidden(true);
        for v in [&*title as &NSView, &close, &scroll, &message] {
            view.addSubview(v);
        }
        view.setHidden(true);
        TranscriptPanel { view, title, close, scroll, list, message, source: RefCell::new(None) }
    }

    /// Frame in the (unflipped) root view; lays the contents out to match.
    pub fn set_frame(&self, frame: NSRect) {
        let (w, h) = (frame.size.width, frame.size.height);
        let resized = self.view.frame().size.width != w || self.list.ivars().rows.borrow().is_empty();
        self.view.setFrame(frame);
        let top = h - HEADER_H;
        self.title.setFrame(rect(16.0, top + 12.0, w - 60.0, 18.0));
        self.close.setFrame(rect(w - 40.0, top + 8.0, 28.0, 28.0));
        self.scroll.setFrame(rect(0.0, 0.0, w, top));
        self.message.setFrame(rect(16.0, top - 80.0, w - 32.0, 64.0));
        if resized {
            self.list.layout_rows(w - 2.0);
            self.reveal_current(true);
        }
    }

    pub fn set_cues(&self, cues: Vec<Cue>, message: Option<&str>) {
        *self.list.ivars().cues.borrow_mut() = cues;
        self.list.ivars().current.set(None);
        self.list.ivars().hover.set(None);
        self.list.layout_rows(self.view.frame().size.width.max(PANEL_W) - 2.0);
        match message {
            Some(m) => {
                self.message.setStringValue(&NSString::from_str(m));
                self.message.setHidden(false);
            }
            None => self.message.setHidden(true),
        }
    }

    pub fn has_cues(&self) -> bool {
        !self.list.ivars().cues.borrow().is_empty()
    }

    /// Highlights the line being spoken at `time` and scrolls it into view.
    pub fn set_time(&self, time: f64) {
        let index = crate::subtitles::cue_at(&self.list.ivars().cues.borrow(), time);
        let old = self.list.ivars().current.replace(index);
        if old == index {
            return;
        }
        for r in [old, index].into_iter().flatten().filter_map(|i| self.list.row_rect(i)) {
            self.list.setNeedsDisplayInRect(r);
        }
        self.reveal_current(false);
    }

    fn reveal_current(&self, force: bool) {
        let held = self.list.ivars().scrolled.get().is_some_and(|t| t.elapsed() < HOLD_AFTER_SCROLL);
        if held && !force {
            return;
        }
        let Some(row) = self.list.ivars().current.get().and_then(|i| self.list.row_rect(i)) else { return };
        let clip = self.scroll.contentView();
        let visible = clip.documentVisibleRect();
        let inside = row.origin.y >= visible.origin.y
            && row.origin.y + row.size.height <= visible.origin.y + visible.size.height - visible.size.height * 0.25;
        if inside && !force {
            return;
        }
        let max_y = (self.list.frame().size.height - visible.size.height).max(0.0);
        let y = (row.origin.y - visible.size.height / 3.0).clamp(0.0, max_y);
        clip.scrollToPoint(NSPoint::new(0.0, y));
        self.scroll.reflectScrolledClipView(&clip);
    }
}
