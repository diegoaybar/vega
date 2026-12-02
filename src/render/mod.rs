mod gl;

use std::ffi::{c_void, CString};
use std::ptr;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_quartz_core::CALayer;

use crate::mpv::{ffi, Mpv};
use crate::sys;

const MAX_SURFACES: usize = 3;
const MPV_RENDER_PARAM_SKIP_RENDERING: ffi::mpv_render_param_type = 13;

#[derive(Default)]
struct State {
    frame_pending: bool,
    redraw: bool,
    shutdown: bool,
    width: i32,
    height: i32,
    visible: bool,
    hdr_colorspace: Option<String>,
    format_dirty: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn update(&self, f: impl FnOnce(&mut State)) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut s);
        self.wake.notify_one();
    }
}

struct SendLayer(Retained<CALayer>);
unsafe impl Send for SendLayer {}

impl SendLayer {
    fn into_inner(self) -> Retained<CALayer> {
        self.0
    }
}

pub struct VideoRenderer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl VideoRenderer {
    pub fn start(mpv: Arc<Mpv>, layer: Retained<CALayer>) -> Result<Self, String> {
        let shared =
            Arc::new(Shared { state: Mutex::new(State { visible: true, ..Default::default() }), wake: Condvar::new() });
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        let layer = SendLayer(layer);
        let thread = std::thread::Builder::new()
            .name("vega-render".into())
            .spawn(move || {
                let layer = layer.into_inner();
                render_thread(&mpv, &layer, &thread_shared, ready_tx);
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(VideoRenderer { shared, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err("render thread exited during setup".into()),
        }
    }

    pub fn resize(&self, width: i32, height: i32) {
        self.shared.update(|s| {
            if s.width != width || s.height != height {
                s.width = width;
                s.height = height;
                s.redraw = true;
            }
        });
    }

    pub fn set_visible(&self, visible: bool) {
        self.shared.update(|s| {
            if s.visible != visible {
                s.visible = visible;
                s.redraw |= visible;
            }
        });
    }

    pub fn set_hdr(&self, colorspace: Option<String>) {
        self.shared.update(|s| {
            if s.hdr_colorspace != colorspace {
                s.hdr_colorspace = colorspace;
                s.format_dirty = true;
                s.redraw = true;
            }
        });
    }

    pub fn stop(&mut self) {
        self.shared.update(|s| s.shutdown = true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for VideoRenderer {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe extern "C" fn on_render_update(ctx: *mut c_void) {
    let shared = &*(ctx as *const Shared);
    shared.update(|s| s.frame_pending = true);
}

struct RenderContext(*mut ffi::mpv_render_context);

impl Drop for RenderContext {
    fn drop(&mut self) {
        unsafe {
            ffi::mpv_render_context_set_update_callback(self.0, None, ptr::null_mut());
            ffi::mpv_render_context_free(self.0);
        }
    }
}

fn create_render_context(mpv: &Mpv, shared: &Arc<Shared>) -> Result<RenderContext, String> {
    let api = CString::new("opengl").unwrap();
    let mut init = ffi::mpv_opengl_init_params {
        get_proc_address: Some(sys::gl_proc_address),
        get_proc_address_ctx: ptr::null_mut(),
    };
    let mut params = [
        ffi::mpv_render_param { type_: ffi::MPV_RENDER_PARAM_API_TYPE, data: api.as_ptr() as *mut c_void },
        ffi::mpv_render_param {
            type_: ffi::MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
            data: (&mut init as *mut _) as *mut c_void,
        },
        ffi::mpv_render_param { type_: ffi::MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
    ];
    let mut ctx = ptr::null_mut();
    let rc = unsafe { ffi::mpv_render_context_create(&mut ctx, mpv.raw(), params.as_mut_ptr()) };
    if rc < 0 || ctx.is_null() {
        return Err(format!("mpv_render_context_create failed ({rc})"));
    }
    unsafe {
        ffi::mpv_render_context_set_update_callback(ctx, Some(on_render_update), Arc::as_ptr(shared) as *mut c_void);
    }
    Ok(RenderContext(ctx))
}

fn render_thread(mpv: &Mpv, layer: &CALayer, shared: &Arc<Shared>, ready: mpsc::Sender<Result<(), String>>) {
    let gl = match gl::GlContext::new_current() {
        Ok(gl) => gl,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let render = match create_render_context(mpv, shared) {
        Ok(r) => r,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(()));

    const SRGB: &str = "kCGColorSpaceSRGB";
    let mut colorspace = sys::colorspace_plist(SRGB);
    let mut format = gl::SurfaceFormat::Sdr;
    let mut pool: Vec<gl::Surface> = Vec::with_capacity(MAX_SURFACES);
    let mut last_presented: Option<usize> = None;

    loop {
        let (frame, redraw, width, height, visible, hdr) = {
            let mut s = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            while !s.frame_pending && !s.redraw && !s.shutdown {
                s = shared.wake.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            if s.shutdown {
                break;
            }
            let hdr = s.format_dirty.then(|| s.hdr_colorspace.clone());
            let snapshot = (s.frame_pending, s.redraw, s.width, s.height, s.visible, hdr);
            s.frame_pending = false;
            s.redraw = false;
            s.format_dirty = false;
            snapshot
        };

        if let Some(hdr) = hdr {
            pool.clear();
            last_presented = None;
            format = if hdr.is_some() { gl::SurfaceFormat::Hdr } else { gl::SurfaceFormat::Sdr };
            colorspace = sys::colorspace_plist(hdr.as_deref().unwrap_or(SRGB));
        }

        let flags = if frame { unsafe { ffi::mpv_render_context_update(render.0) } } else { 0 };
        let new_frame = flags & ffi::MPV_RENDER_UPDATE_FRAME != 0;
        if !new_frame && !redraw {
            continue;
        }

        if !visible || width <= 0 || height <= 0 {
            if new_frame {
                skip_frame(&render);
            }
            continue;
        }

        let Some(index) = acquire_surface(&gl, &mut pool, last_presented, width, height, format, colorspace.as_ref())
        else {
            if new_frame {
                skip_frame(&render);
            }
            continue;
        };
        let surface = &pool[index];
        draw(&render, surface, !new_frame);
        unsafe { gl::glFlush() };
        present(layer, surface.iosurface);
        last_presented = Some(index);
    }

    drop(render);
    drop(pool);
    drop(gl);
}

fn acquire_surface(
    gl: &gl::GlContext,
    pool: &mut Vec<gl::Surface>,
    last: Option<usize>,
    width: i32,
    height: i32,
    format: gl::SurfaceFormat,
    colorspace: Option<&sys::CfOwned>,
) -> Option<usize> {
    let candidate = (0..pool.len()).find(|&i| Some(i) != last && !pool[i].in_use());
    let index = match candidate {
        Some(i) => i,
        None if pool.len() < MAX_SURFACES => {
            pool.push(gl::Surface::new(gl, width, height, format, colorspace).map_err(log_error).ok()?);
            return Some(pool.len() - 1);
        }
        None => (0..pool.len()).find(|&i| Some(i) != last)?,
    };
    let s = &pool[index];
    if s.width != width || s.height != height || s.format != format {
        pool[index] = gl::Surface::new(gl, width, height, format, colorspace).map_err(log_error).ok()?;
    }
    Some(index)
}

fn log_error(e: String) {
    eprintln!("vega: renderer: {e}");
}

fn draw(render: &RenderContext, surface: &gl::Surface, immediate: bool) {
    let mut fbo = ffi::mpv_opengl_fbo {
        fbo: surface.fbo as i32,
        w: surface.width,
        h: surface.height,
        internal_format: surface.format.mpv_internal_format(),
    };
    let mut flip: i32 = 0;
    let mut block: i32 = (!immediate).into();
    let mut params = [
        ffi::mpv_render_param { type_: ffi::MPV_RENDER_PARAM_OPENGL_FBO, data: (&mut fbo as *mut _) as *mut c_void },
        ffi::mpv_render_param { type_: ffi::MPV_RENDER_PARAM_FLIP_Y, data: (&mut flip as *mut i32).cast() },
        ffi::mpv_render_param {
            type_: ffi::MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
            data: (&mut block as *mut i32).cast(),
        },
        ffi::mpv_render_param { type_: ffi::MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
    ];
    unsafe { ffi::mpv_render_context_render(render.0, params.as_mut_ptr()) };
}

fn skip_frame(render: &RenderContext) {
    let mut skip: i32 = 1;
    let mut block: i32 = 0;
    let mut params = [
        ffi::mpv_render_param { type_: MPV_RENDER_PARAM_SKIP_RENDERING, data: (&mut skip as *mut i32).cast() },
        ffi::mpv_render_param {
            type_: ffi::MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
            data: (&mut block as *mut i32).cast(),
        },
        ffi::mpv_render_param { type_: ffi::MPV_RENDER_PARAM_INVALID, data: ptr::null_mut() },
    ];
    unsafe { ffi::mpv_render_context_render(render.0, params.as_mut_ptr()) };
}

fn present(layer: &CALayer, iosurface: *mut c_void) {
    let Some(transaction) = AnyClass::get(c"CATransaction") else { return };
    unsafe {
        let _: () = msg_send![transaction, begin];
        let _: () = msg_send![transaction, setDisableActions: true];
        let _: () = msg_send![layer, setContents: iosurface as *mut AnyObject];
        let _: () = msg_send![transaction, commit];
    }
}
