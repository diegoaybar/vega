#![allow(non_snake_case)]

use std::ffi::c_void;
use std::ptr;

use objc2::rc::Retained;
use objc2_foundation::{NSMutableDictionary, NSNumber, NSString};

use crate::sys::{ns_as_cf, CfOwned};

pub type GLuint = u32;
pub type GLenum = u32;
pub type GLint = i32;

pub const GL_TEXTURE_RECTANGLE: GLenum = 0x84F5;
pub const GL_FRAMEBUFFER: GLenum = 0x8D40;
pub const GL_COLOR_ATTACHMENT0: GLenum = 0x8CE0;
pub const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;
pub const GL_RGBA: GLenum = 0x1908;
pub const GL_BGRA: GLenum = 0x80E1;
pub const GL_UNSIGNED_INT_8_8_8_8_REV: GLenum = 0x8367;
pub const GL_HALF_FLOAT: GLenum = 0x140B;
pub const GL_RGBA16F: GLenum = 0x881A;

const KCGL_PFA_ACCELERATED: i32 = 73;
const KCGL_PFA_ALLOW_OFFLINE_RENDERERS: i32 = 96;
const KCGL_PFA_OPENGL_PROFILE: i32 = 99;
const KCGL_PFA_SUPPORTS_AUTOMATIC_GRAPHICS_SWITCHING: i32 = 101;
const KCGL_OGLP_VERSION_3_2_CORE: i32 = 0x3200;
const KCGL_OGLP_VERSION_LEGACY: i32 = 0x1000;

const PIXEL_FORMAT_BGRA: u32 = 0x4247_5241;
const PIXEL_FORMAT_RGBA_HALF: u32 = 0x5247_6841;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceFormat {
    Sdr,
    Hdr,
}

impl SurfaceFormat {
    pub fn mpv_internal_format(self) -> i32 {
        match self {
            SurfaceFormat::Sdr => 0,
            SurfaceFormat::Hdr => GL_RGBA16F as i32,
        }
    }
}

extern "C" {
    fn CGLChoosePixelFormat(attribs: *const i32, pix: *mut *mut c_void, npix: *mut i32) -> i32;
    fn CGLDestroyPixelFormat(pix: *mut c_void) -> i32;
    fn CGLCreateContext(pix: *mut c_void, share: *mut c_void, ctx: *mut *mut c_void) -> i32;
    fn CGLDestroyContext(ctx: *mut c_void) -> i32;
    fn CGLSetCurrentContext(ctx: *mut c_void) -> i32;
    fn CGLTexImageIOSurface2D(
        ctx: *mut c_void,
        target: GLenum,
        internal_format: GLenum,
        width: i32,
        height: i32,
        format: GLenum,
        kind: GLenum,
        surface: *mut c_void,
        plane: u32,
    ) -> i32;

    fn glGenTextures(n: i32, textures: *mut GLuint);
    fn glDeleteTextures(n: i32, textures: *const GLuint);
    fn glBindTexture(target: GLenum, texture: GLuint);
    fn glGenFramebuffers(n: i32, ids: *mut GLuint);
    fn glDeleteFramebuffers(n: i32, ids: *const GLuint);
    fn glBindFramebuffer(target: GLenum, fbo: GLuint);
    fn glFramebufferTexture2D(target: GLenum, attachment: GLenum, textarget: GLenum, texture: GLuint, level: GLint);
    fn glCheckFramebufferStatus(target: GLenum) -> GLenum;
    pub fn glFlush();

    fn IOSurfaceCreate(properties: *const c_void) -> *mut c_void;
    fn IOSurfaceIsInUse(buffer: *mut c_void) -> u8;
    fn IOSurfaceSetValue(buffer: *mut c_void, key: *const c_void, value: *const c_void);
    fn CFRelease(cf: *const c_void);
}

pub struct GlContext {
    ctx: *mut c_void,
}

impl GlContext {
    pub fn new_current() -> Result<Self, String> {
        for profile in [KCGL_OGLP_VERSION_3_2_CORE, KCGL_OGLP_VERSION_LEGACY] {
            let attribs = [
                KCGL_PFA_OPENGL_PROFILE,
                profile,
                KCGL_PFA_ACCELERATED,
                KCGL_PFA_ALLOW_OFFLINE_RENDERERS,
                KCGL_PFA_SUPPORTS_AUTOMATIC_GRAPHICS_SWITCHING,
                0,
            ];
            let mut pix = ptr::null_mut();
            let mut npix = 0;
            if unsafe { CGLChoosePixelFormat(attribs.as_ptr(), &raw mut pix, &raw mut npix) } != 0 || pix.is_null() {
                continue;
            }
            let mut ctx = ptr::null_mut();
            let rc = unsafe { CGLCreateContext(pix, ptr::null_mut(), &raw mut ctx) };
            unsafe { CGLDestroyPixelFormat(pix) };
            if rc != 0 || ctx.is_null() {
                continue;
            }
            unsafe { CGLSetCurrentContext(ctx) };
            return Ok(GlContext { ctx });
        }
        Err("no usable OpenGL pixel format".into())
    }

    pub fn raw(&self) -> *mut c_void {
        self.ctx
    }
}

impl Drop for GlContext {
    fn drop(&mut self) {
        unsafe {
            CGLSetCurrentContext(ptr::null_mut());
            CGLDestroyContext(self.ctx);
        }
    }
}

pub struct Surface {
    pub iosurface: *mut c_void,
    texture: GLuint,
    pub fbo: GLuint,
    pub width: i32,
    pub height: i32,
    pub format: SurfaceFormat,
}

impl Surface {
    pub fn new(
        gl: &GlContext,
        width: i32,
        height: i32,
        format: SurfaceFormat,
        colorspace: Option<&CfOwned>,
    ) -> Result<Self, String> {
        let (pixel_format, bytes, gl_format, gl_type) = match format {
            SurfaceFormat::Sdr => (PIXEL_FORMAT_BGRA, 4, GL_BGRA, GL_UNSIGNED_INT_8_8_8_8_REV),
            SurfaceFormat::Hdr => (PIXEL_FORMAT_RGBA_HALF, 8, GL_RGBA, GL_HALF_FLOAT),
        };
        let props: Retained<NSMutableDictionary<NSString, NSNumber>> = NSMutableDictionary::new();
        let set = |k: &str, v: u32| unsafe {
            let key = NSString::from_str(k);
            let val = NSNumber::new_u32(v);
            let _: () = objc2::msg_send![&*props, setObject: &*val, forKey: &*key];
        };
        set("IOSurfaceWidth", width as u32);
        set("IOSurfaceHeight", height as u32);
        set("IOSurfaceBytesPerElement", bytes);
        set("IOSurfacePixelFormat", pixel_format);

        let iosurface = unsafe { IOSurfaceCreate(Retained::as_ptr(&props).cast::<c_void>()) };
        if iosurface.is_null() {
            return Err(format!("IOSurfaceCreate {width}x{height} failed"));
        }
        if let Some(cs) = colorspace {
            let key = NSString::from_str("IOSurfaceColorSpace");
            unsafe { IOSurfaceSetValue(iosurface, ns_as_cf(&key), cs.0) };
        }

        let mut texture = 0;
        let mut fbo = 0;
        unsafe {
            glGenTextures(1, &raw mut texture);
            glBindTexture(GL_TEXTURE_RECTANGLE, texture);
            let rc = CGLTexImageIOSurface2D(
                gl.raw(),
                GL_TEXTURE_RECTANGLE,
                GL_RGBA,
                width,
                height,
                gl_format,
                gl_type,
                iosurface,
                0,
            );
            glBindTexture(GL_TEXTURE_RECTANGLE, 0);
            glGenFramebuffers(1, &raw mut fbo);
            glBindFramebuffer(GL_FRAMEBUFFER, fbo);
            glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, texture, 0);
            let status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
            let surface = Surface { iosurface, texture, fbo, width, height, format };
            if rc != 0 || status != GL_FRAMEBUFFER_COMPLETE {
                return Err(format!("IOSurface FBO incomplete (cgl={rc}, status={status:#x})"));
            }
            Ok(surface)
        }
    }

    pub fn in_use(&self) -> bool {
        unsafe { IOSurfaceIsInUse(self.iosurface) != 0 }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            glDeleteFramebuffers(1, &raw const self.fbo);
            glDeleteTextures(1, &raw const self.texture);
            CFRelease(self.iosurface);
        }
    }
}
