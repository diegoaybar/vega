use std::cell::Cell;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{define_class, msg_send, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSButton, NSColor, NSEvent, NSFont, NSImage, NSLineBreakMode, NSResponder, NSShadow, NSTextAlignment, NSTextField,
    NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::CALayer;

use crate::sys::Color;
use crate::ui::with_controller;

pub const WEIGHT_REGULAR: f64 = 0.0;
pub const WEIGHT_MEDIUM: f64 = 0.23;
pub const WEIGHT_SEMIBOLD: f64 = 0.3;
pub const WEIGHT_BOLD: f64 = 0.4;

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w.max(0.0), h.max(0.0)))
}

pub fn layer_of(view: &NSView) -> Option<Retained<CALayer>> {
    unsafe { msg_send![view, layer] }
}

pub fn set_layer_color(layer: &CALayer, color: &Color) {
    unsafe {
        let _: () = msg_send![layer, setBackgroundColor: color.as_ptr()];
    }
}

pub fn symbol(name: &str, point_size: f64, weight: f64) -> Option<Retained<NSImage>> {
    unsafe {
        let ns = NSString::from_str(name);
        let image: Option<Retained<NSImage>> =
            msg_send![NSImage::class(), imageWithSystemSymbolName: &*ns, accessibilityDescription: &*ns];
        let image = image?;
        let cls = AnyClass::get(c"NSImageSymbolConfiguration")?;
        let config: Retained<AnyObject> = msg_send![cls, configurationWithPointSize: point_size, weight: weight];
        let configured: Option<Retained<NSImage>> = msg_send![&*image, imageWithSymbolConfiguration: &*config];
        Some(configured.unwrap_or(image))
    }
}

pub fn icon_button(
    mtm: MainThreadMarker,
    name: &str,
    point_size: f64,
    weight: f64,
    target: &AnyObject,
    action: Sel,
    tooltip: &str,
) -> Retained<NSButton> {
    let image = symbol(name, point_size, weight).unwrap_or_default();
    let button: Retained<NSButton> =
        unsafe { msg_send![NSButton::class(), buttonWithImage: &*image, target: target, action: action] };
    button.setBordered(false);
    unsafe {
        let _: () = msg_send![&*button, setImagePosition: 1usize];
        let _: () = msg_send![&*button, setContentTintColor: &*NSColor::whiteColor()];
    }
    button.setToolTip(Some(&NSString::from_str(tooltip)));
    let _ = mtm;
    button
}

pub fn set_button_symbol(button: &NSButton, name: &str, point_size: f64, weight: f64) {
    if let Some(image) = symbol(name, point_size, weight) {
        button.setImage(Some(&image));
    }
}

pub fn text_button(mtm: MainThreadMarker, title: &str, target: &AnyObject, action: Sel) -> Retained<NSButton> {
    let ns = NSString::from_str(title);
    let button: Retained<NSButton> =
        unsafe { msg_send![NSButton::class(), buttonWithTitle: &*ns, target: target, action: action] };
    button.setBordered(false);
    unsafe {
        let _: () = msg_send![&*button, setContentTintColor: &*NSColor::whiteColor()];
    }
    button.setFont(Some(&system_font(15.0, WEIGHT_SEMIBOLD)));
    let _ = mtm;
    button
}

pub fn system_font(size: f64, weight: f64) -> Retained<NSFont> {
    unsafe { msg_send![NSFont::class(), systemFontOfSize: size, weight: weight] }
}

pub fn mono_digit_font(size: f64, weight: f64) -> Retained<NSFont> {
    unsafe { msg_send![NSFont::class(), monospacedDigitSystemFontOfSize: size, weight: weight] }
}

pub fn label(mtm: MainThreadMarker, text: &str, font: &NSFont, alpha: f64) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    field.setFont(Some(font));
    field.setTextColor(Some(&NSColor::colorWithWhite_alpha(1.0, alpha)));
    field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    field.setAlignment(NSTextAlignment::Left);
    field
}

pub fn add_text_shadow(view: &NSView) {
    let shadow = NSShadow::new();
    shadow.setShadowColor(Some(&NSColor::colorWithWhite_alpha(0.0, 0.65)));
    shadow.setShadowBlurRadius(8.0);
    shadow.setShadowOffset(NSSize::new(0.0, -1.0));
    view.setShadow(Some(&shadow));
}

pub struct Panel {
    pub outer: Retained<NSView>,
    pub content: Retained<NSView>,
}

impl Panel {
    pub fn set_frame(&self, frame: NSRect) {
        self.outer.setFrame(frame);
        self.content.setFrame(rect(0.0, 0.0, frame.size.width, frame.size.height));
    }

    pub fn contains(&self, p: NSPoint) -> bool {
        if self.outer.isHidden() {
            return false;
        }
        let f = self.outer.frame();
        p.x >= f.origin.x && p.x <= f.origin.x + f.size.width && p.y >= f.origin.y && p.y <= f.origin.y + f.size.height
    }
}

pub fn glass_panel(mtm: MainThreadMarker, radius: f64) -> Panel {
    let content: Retained<NSView> = Retained::into_super(ChromeView::new(mtm));
    let zero = rect(0.0, 0.0, 10.0, 10.0);
    if let Some(cls) = AnyClass::get(c"NSGlassEffectView") {
        unsafe {
            let alloc: Allocated<NSView> = msg_send![cls, alloc];
            let glass: Retained<NSView> = msg_send![alloc, initWithFrame: zero];
            let _: () = msg_send![&*glass, setCornerRadius: radius];
            let _: () = msg_send![&*glass, setContentView: &*content];
            return Panel { outer: glass, content };
        }
    }
    let effect = objc2_app_kit::NSVisualEffectView::new(mtm);
    effect.setMaterial(objc2_app_kit::NSVisualEffectMaterial::HUDWindow);
    effect.setBlendingMode(objc2_app_kit::NSVisualEffectBlendingMode::WithinWindow);
    effect.setState(objc2_app_kit::NSVisualEffectState::Active);
    effect.setWantsLayer(true);
    if let Some(layer) = layer_of(&effect) {
        layer.setCornerRadius(radius);
        layer.setMasksToBounds(true);
    }
    let outer: Retained<NSView> = Retained::into_super(effect);
    outer.addSubview(&content);
    Panel { outer, content }
}

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaChromeView"]
    pub struct ChromeView;

    impl ChromeView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {}

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {}
    }
);

impl ChromeView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: rect(0.0, 0.0, 10.0, 10.0)] }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderKind {
    Seek,
    Volume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragPhase {
    Begin,
    Move,
    End,
}

pub struct SliderIvars {
    kind: SliderKind,
    value: Cell<f64>,
    buffered: Cell<f64>,
    dragging: Cell<bool>,
    track: Retained<CALayer>,
    buffer: Retained<CALayer>,
    fill: Retained<CALayer>,
    knob: Retained<CALayer>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaSliderView"]
    #[ivars = SliderIvars]
    pub struct SliderView;

    impl SliderView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(layout))]
        fn layout(&self) {
            unsafe {
                let _: () = msg_send![super(self), layout];
            }
            self.update_layers();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().dragging.set(true);
            self.track_mouse(event, DragPhase::Begin);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.track_mouse(event, DragPhase::Move);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.track_mouse(event, DragPhase::End);
            self.ivars().dragging.set(false);
        }
    }
);

impl SliderView {
    pub fn new(mtm: MainThreadMarker, kind: SliderKind) -> Retained<Self> {
        let make = || CALayer::new();
        let ivars = SliderIvars {
            kind,
            value: Cell::new(0.0),
            buffered: Cell::new(0.0),
            dragging: Cell::new(false),
            track: make(),
            buffer: make(),
            fill: make(),
            knob: make(),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: rect(0.0, 0.0, 100.0, 20.0)] };
        view.setWantsLayer(true);
        if let Some(root) = layer_of(&view) {
            let iv = view.ivars();
            set_layer_color(&iv.track, &Color::white(0.22));
            set_layer_color(&iv.buffer, &Color::white(0.38));
            set_layer_color(&iv.fill, &Color::white(0.95));
            set_layer_color(&iv.knob, &Color::white(1.0));
            iv.knob.setShadowOpacity(0.35);
            iv.knob.setShadowRadius(3.0);
            iv.knob.setShadowOffset(NSSize::new(0.0, 1.0));
            for l in [&iv.track, &iv.buffer, &iv.fill, &iv.knob] {
                root.addSublayer(l);
            }
        }
        view
    }

    pub fn is_dragging(&self) -> bool {
        self.ivars().dragging.get()
    }

    pub fn set_value(&self, value: f64) {
        self.ivars().value.set(value.clamp(0.0, 1.0));
        self.update_layers();
    }

    pub fn set_buffered(&self, value: f64) {
        let v = value.clamp(0.0, 1.0);
        if (self.ivars().buffered.get() - v).abs() > 0.001 {
            self.ivars().buffered.set(v);
            self.update_layers();
        }
    }

    /// The value under a point in window coordinates.
    pub fn value_at(&self, window_point: NSPoint) -> f64 {
        let p = self.convertPoint_fromView(window_point, None);
        let (inset, width) = self.track_geometry();
        ((p.x - inset) / width.max(1.0)).clamp(0.0, 1.0)
    }

    /// Where `value` sits on the track, as an x coordinate in `view`.
    pub fn x_in(&self, view: &NSView, value: f64) -> f64 {
        let (inset, width) = self.track_geometry();
        let p = NSPoint::new(inset + width * value.clamp(0.0, 1.0), 0.0);
        self.convertPoint_toView(p, Some(view)).x
    }

    fn track_mouse(&self, event: &NSEvent, phase: DragPhase) {
        let value = self.value_at(event.locationInWindow());
        self.set_value(value);
        let kind = self.ivars().kind;
        with_controller(|c| c.slider_changed(kind, value, phase));
    }

    fn track_geometry(&self) -> (f64, f64) {
        let b = self.bounds();
        let inset = 7.0;
        (inset, b.size.width - inset * 2.0)
    }

    fn update_layers(&self) {
        let iv = self.ivars();
        let b = self.bounds();
        let (inset, width) = self.track_geometry();
        let track_h = 4.0;
        let y = (b.size.height - track_h) / 2.0;
        let knob = 14.0;
        let transaction = AnyClass::get(c"CATransaction");
        unsafe {
            if let Some(t) = transaction {
                let _: () = msg_send![t, begin];
                let _: () = msg_send![t, setDisableActions: true];
            }
            iv.track.setFrame(rect(inset, y, width, track_h));
            iv.track.setCornerRadius(track_h / 2.0);
            iv.buffer.setFrame(rect(inset, y, width * iv.buffered.get(), track_h));
            iv.buffer.setCornerRadius(track_h / 2.0);
            iv.fill.setFrame(rect(inset, y, width * iv.value.get(), track_h));
            iv.fill.setCornerRadius(track_h / 2.0);
            let kx = inset + width * iv.value.get() - knob / 2.0;
            iv.knob.setFrame(rect(kx, (b.size.height - knob) / 2.0, knob, knob));
            iv.knob.setCornerRadius(knob / 2.0);
            if let Some(t) = transaction {
                let _: () = msg_send![t, commit];
            }
        }
    }
}

define_class!(
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaPassView"]
    pub struct PassView;

    impl PassView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            let hit: *mut NSView = unsafe { msg_send![super(self), hitTest: point] };
            let me: *const NSView = &raw const **self;
            if std::ptr::eq(hit as *const NSView, me) {
                std::ptr::null_mut()
            } else {
                hit
            }
        }
    }
);

impl PassView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: rect(0.0, 0.0, 10.0, 10.0)] }
    }
}

define_class!(
    /// A view that never takes the mouse, nor do its subviews.
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VegaGhostView"]
    pub struct GhostView;

    impl GhostView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

impl GhostView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: rect(0.0, 0.0, 10.0, 10.0)] }
    }
}

/// The card that floats above the scrub bar while the pointer is on it, as on
/// Apple TV: chapter name, frame, and the time under the pointer.
pub struct ScrubPreview {
    pub view: Retained<GhostView>,
    card: Retained<NSView>,
    image: Retained<CALayer>,
    time: Retained<NSTextField>,
    chapter: Retained<NSTextField>,
}

pub struct PreviewLayout {
    /// The time under the pointer, as an x coordinate in the preview's superview.
    pub anchor_x: f64,
    /// The top of the scrub bar in the same coordinates; the card sits above it.
    pub bar_top: f64,
    pub min_x: f64,
    pub max_x: f64,
    /// Frame size in points, or `None` for the time label alone.
    pub frame: Option<(f64, f64)>,
}

impl ScrubPreview {
    const RADIUS: f64 = 12.0;
    const GAP: f64 = 6.0;
    const TIME_H: f64 = 18.0;
    const CHAPTER_H: f64 = 16.0;

    pub fn new(mtm: MainThreadMarker) -> Self {
        let view = GhostView::new(mtm);
        let card = NSView::new(mtm);
        card.setWantsLayer(true);
        let image = CALayer::new();
        if let Some(root) = layer_of(&card) {
            set_layer_color(&root, &Color::black(0.55));
            root.setCornerRadius(Self::RADIUS);
            root.setBorderWidth(1.0);
            unsafe {
                let border = Color::white(0.22);
                let _: () = msg_send![&*root, setBorderColor: border.as_ptr()];
            }
            root.setShadowOpacity(0.45);
            root.setShadowRadius(14.0);
            root.setShadowOffset(NSSize::new(0.0, -4.0));
            image.setCornerRadius(Self::RADIUS);
            image.setMasksToBounds(true);
            unsafe {
                let gravity = NSString::from_str("resizeAspectFill");
                let _: () = msg_send![&*image, setContentsGravity: &*gravity];
            }
            root.addSublayer(&image);
        }
        let time = label(mtm, "", &mono_digit_font(13.0, WEIGHT_SEMIBOLD), 1.0);
        time.setAlignment(NSTextAlignment::Center);
        add_text_shadow(&time);
        let chapter = label(mtm, "", &system_font(12.0, WEIGHT_SEMIBOLD), 0.9);
        chapter.setAlignment(NSTextAlignment::Center);
        add_text_shadow(&chapter);
        view.addSubview(&card);
        view.addSubview(&chapter);
        view.addSubview(&time);
        view.setHidden(true);
        ScrubPreview { view, card, image, time, chapter }
    }

    pub fn is_visible(&self) -> bool {
        !self.view.isHidden()
    }

    pub fn hide(&self) {
        self.view.setHidden(true);
    }

    pub fn set_text(&self, time: &str, chapter: &str) {
        self.time.setStringValue(&NSString::from_str(time));
        self.chapter.setStringValue(&NSString::from_str(chapter));
        self.chapter.setHidden(chapter.is_empty());
    }

    /// `image` is a CGImageRef (or null for the empty card); a frame from a
    /// neighbouring time shows dimmed until the right one arrives.
    pub fn set_image(&self, image: *const std::ffi::c_void, exact: bool) {
        without_animation(|| unsafe {
            let contents = image.cast::<AnyObject>();
            let _: () = msg_send![&*self.image, setContents: contents];
            self.image.setOpacity(if exact { 1.0 } else { 0.6 });
        });
    }

    pub fn layout(&self, l: &PreviewLayout) {
        let (fw, fh) = l.frame.unwrap_or((0.0, 0.0));
        let text_w = 220.0f64.max(fw);
        let has_chapter = !self.chapter.isHidden();
        let mut h = Self::TIME_H;
        if l.frame.is_some() {
            h += fh + Self::GAP;
        }
        if has_chapter {
            h += Self::CHAPTER_H + Self::GAP;
        }
        let x = (l.anchor_x - text_w / 2.0).clamp(l.min_x, (l.max_x - text_w).max(l.min_x));
        let y = l.bar_top - 10.0 - h;
        self.view.setFrame(rect(x.round(), y.round(), text_w, h));
        // The frame follows the pointer even where the text box hits the edge,
        // and the labels stay centred on it.
        let (fw, fh) = (fw.round(), fh.round());
        let fx = ((l.anchor_x - fw / 2.0).clamp(l.min_x, (l.max_x - fw).max(l.min_x)) - x.round()).round();
        let tx = if l.frame.is_some() { fx + fw / 2.0 - text_w / 2.0 } else { 0.0 };
        let mut cy = 0.0;
        if has_chapter {
            self.chapter.setFrame(rect(tx, cy, text_w, Self::CHAPTER_H));
            cy += Self::CHAPTER_H + Self::GAP;
        }
        self.card.setHidden(l.frame.is_none());
        if l.frame.is_some() {
            self.card.setFrame(rect(fx, cy, fw, fh));
            without_animation(|| self.image.setFrame(rect(0.0, 0.0, fw, fh)));
            cy += fh + Self::GAP;
        }
        self.time.setFrame(rect(tx, cy, text_w, Self::TIME_H));
        self.view.setHidden(false);
    }
}

pub fn without_animation(f: impl FnOnce()) {
    let transaction = AnyClass::get(c"CATransaction");
    unsafe {
        if let Some(t) = transaction {
            let _: () = msg_send![t, begin];
            let _: () = msg_send![t, setDisableActions: true];
        }
        f();
        if let Some(t) = transaction {
            let _: () = msg_send![t, commit];
        }
    }
}
