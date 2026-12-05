use std::ffi::{c_char, c_void, CStr};

use objc2::encode::{Encoding, RefEncode};
use objc2::rc::Retained;
use objc2_foundation::NSString;

#[repr(C)]
pub struct CGColor {
    _private: [u8; 0],
}

unsafe impl RefEncode for CGColor {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
}

#[repr(C)]
pub struct CGColorSpace {
    _private: [u8; 0],
}

#[repr(C)]
struct DispatchQueue {
    _private: [u8; 0],
}

extern "C" {
    static _dispatch_main_q: DispatchQueue;
    fn dispatch_async_f(queue: *const DispatchQueue, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;

    fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> *mut CGColor;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut CGColorSpace;
    fn CGColorSpaceCopyPropertyList(space: *const CGColorSpace) -> *const c_void;
    fn CFRelease(cf: *const c_void);

    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
    fn CGColorSpaceCreateDeviceRGB() -> *mut CGColorSpace;
    fn CGDataProviderCreateWithCFData(data: *const c_void) -> *const c_void;
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: *const CGColorSpace,
        bitmap_info: u32,
        provider: *const c_void,
        decode: *const f64,
        should_interpolate: bool,
        intent: i32,
    ) -> *const c_void;
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;

    fn IOPMAssertionCreateWithName(kind: *const c_void, level: u32, name: *const c_void, id: *mut u32) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;

pub fn run_on_main(context: *mut c_void, work: extern "C" fn(*mut c_void)) {
    unsafe { dispatch_async_f(&raw const _dispatch_main_q, context, work) };
}

type MainTask = Box<dyn FnOnce() + Send>;

extern "C" fn run_main_task(ctx: *mut c_void) {
    let task = unsafe { Box::from_raw(ctx.cast::<MainTask>()) };
    task();
}

pub fn main_async(task: impl FnOnce() + Send + 'static) {
    let boxed: Box<MainTask> = Box::new(Box::new(task));
    run_on_main(Box::into_raw(boxed).cast::<c_void>(), run_main_task);
}

pub fn colorspace_plist(name: &str) -> Option<CfOwned> {
    let name = NSString::from_str(name);
    unsafe {
        let space = CGColorSpaceCreateWithName(Retained::as_ptr(&name).cast::<c_void>());
        if space.is_null() {
            return None;
        }
        let plist = CGColorSpaceCopyPropertyList(space);
        CFRelease(space as *const c_void);
        (!plist.is_null()).then_some(CfOwned(plist))
    }
}

pub unsafe extern "C" fn gl_proc_address(_ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if name.is_null() || CStr::from_ptr(name).to_bytes().is_empty() {
        return std::ptr::null_mut();
    }
    dlsym(RTLD_DEFAULT, name)
}

pub struct Color(*mut CGColor);

impl Color {
    pub fn rgba(r: f64, g: f64, b: f64, a: f64) -> Self {
        Color(unsafe { CGColorCreateSRGB(r, g, b, a) })
    }

    pub fn white(a: f64) -> Self {
        Self::rgba(1.0, 1.0, 1.0, a)
    }

    pub fn black(a: f64) -> Self {
        Self::rgba(0.0, 0.0, 0.0, a)
    }

    pub fn as_ptr(&self) -> *const CGColor {
        self.0
    }
}

impl Drop for Color {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0 as *const c_void) };
        }
    }
}

pub struct CfOwned(pub *const c_void);

impl Drop for CfOwned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

unsafe impl Send for CfOwned {}

/// An immutable CGImage. CoreGraphics images are safe to share across threads.
pub struct CgImage(CfOwned);

unsafe impl Sync for CgImage {}

impl CgImage {
    /// Copies bgr0 pixels (B, G, R, unused per pixel; mpv's raw screenshot
    /// format) into a new image.
    pub fn from_bgr0(width: usize, height: usize, stride: usize, pixels: &[u8]) -> Option<Self> {
        const SKIP_FIRST_32_LITTLE: u32 = 6 | (2 << 12);
        let len = stride.checked_mul(height)?;
        if width == 0 || height == 0 || stride < width * 4 || pixels.len() < len {
            return None;
        }
        unsafe {
            let data = CfOwned(CFDataCreate(std::ptr::null(), pixels.as_ptr(), len as isize));
            if data.0.is_null() {
                return None;
            }
            let provider = CfOwned(CGDataProviderCreateWithCFData(data.0));
            let space = CGColorSpaceCreateDeviceRGB();
            if provider.0.is_null() || space.is_null() {
                return None;
            }
            let image = CGImageCreate(
                width,
                height,
                8,
                32,
                stride,
                space,
                SKIP_FIRST_32_LITTLE,
                provider.0,
                std::ptr::null(),
                true,
                0,
            );
            CFRelease(space as *const c_void);
            (!image.is_null()).then(|| CgImage(CfOwned(image)))
        }
    }

    pub fn as_ptr(&self) -> *const c_void {
        self.0 .0
    }
}

/// Runs the calling thread (and threads it starts later) at utility QoS, so
/// macOS keeps it off the performance cores when it can.
pub fn set_utility_qos() {
    const QOS_CLASS_UTILITY: u32 = 0x11;
    unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
}

pub fn ns_as_cf(s: &NSString) -> *const c_void {
    (s as *const NSString).cast::<c_void>()
}

pub struct DisplaySleepGuard {
    id: Option<u32>,
}

impl DisplaySleepGuard {
    pub const fn new() -> Self {
        DisplaySleepGuard { id: None }
    }

    pub fn set_active(&mut self, active: bool) {
        match (active, self.id) {
            (true, None) => {
                let kind = NSString::from_str("PreventUserIdleDisplaySleep");
                let reason = NSString::from_str("Vega is playing video");
                let mut id = 0u32;
                let rc = unsafe { IOPMAssertionCreateWithName(ns_as_cf(&kind), 255, ns_as_cf(&reason), &raw mut id) };
                if rc == 0 {
                    self.id = Some(id);
                }
            }
            (false, Some(id)) => {
                unsafe { IOPMAssertionRelease(id) };
                self.id = None;
            }
            _ => {}
        }
    }
}

impl Drop for DisplaySleepGuard {
    fn drop(&mut self) {
        self.set_active(false);
    }
}
