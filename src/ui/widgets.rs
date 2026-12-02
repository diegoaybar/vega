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
    let image = symbol(name, point_size, weight).unwrap_or_else(NSImage::new);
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

    fn track_mouse(&self, event: &NSEvent, phase: DragPhase) {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        let (inset, width) = self.track_geometry();
        let value = ((p.x - inset) / width.max(1.0)).clamp(0.0, 1.0);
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
            let me: *const NSView = &**self;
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
