pub mod ffi;

use std::ffi::{CStr, CString};
use std::fmt;
use std::os::raw::{c_char, c_int, c_void};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone)]
pub struct Error {
    pub code: i32,
    pub context: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = unsafe { CStr::from_ptr(ffi::mpv_error_string(self.code)) };
        write!(f, "{}: {}", self.context, msg.to_string_lossy())
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn check(code: c_int, context: impl FnOnce() -> String) -> Result<()> {
    if code >= 0 {
        Ok(())
    } else {
        Err(Error { code, context: context() })
    }
}

fn cstring(value: &str) -> CString {
    CString::new(value.replace('\0', "")).expect("interior NUL removed")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Flag,
    Double,
    String,
}

impl Format {
    fn raw(self) -> ffi::mpv_format {
        match self {
            Format::Flag => ffi::MPV_FORMAT_FLAG,
            Format::Double => ffi::MPV_FORMAT_DOUBLE,
            Format::String => ffi::MPV_FORMAT_STRING,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    Flag(bool),
    Int64(i64),
    Double(f64),
    Str(String),
}

impl Value {
    pub fn as_bool(&self) -> bool {
        matches!(self, Value::Flag(true))
    }

    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            Value::Double(v) => Some(v),
            Value::Int64(v) => Some(v as f64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Eof,
    Stop,
    Quit,
    Error,
    Redirect,
    Unknown,
}

#[derive(Debug, Clone)]
pub enum Event {
    Shutdown,
    Log { level: String, prefix: String, text: String },
    StartFile,
    EndFile { reason: EndReason, error: i32 },
    FileLoaded,
    ClientMessage(Vec<String>),
    VideoReconfig,
    Seek,
    PlaybackRestart,
    Property { id: u64, value: Value },
    Other,
}

pub struct Mpv {
    handle: NonNull<ffi::mpv_handle>,
    destroyed: AtomicBool,
}

unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

impl Mpv {
    pub fn create() -> Result<Self> {
        let raw = unsafe { ffi::mpv_create() };
        NonNull::new(raw)
            .map(|handle| Mpv { handle, destroyed: AtomicBool::new(false) })
            .ok_or_else(|| Error { code: -1, context: "mpv_create".into() })
    }

    pub fn raw(&self) -> *mut ffi::mpv_handle {
        self.handle.as_ptr()
    }

    pub fn set_option(&self, name: &str, value: &str) -> Result<()> {
        let n = cstring(name);
        let v = cstring(value);
        let rc = unsafe { ffi::mpv_set_option_string(self.raw(), n.as_ptr(), v.as_ptr()) };
        check(rc, || format!("option --{name}={value}"))
    }

    pub fn initialize(&self) -> Result<()> {
        check(unsafe { ffi::mpv_initialize(self.raw()) }, || "mpv_initialize".into())
    }

    fn with_args<R>(args: &[&str], f: impl FnOnce(*mut *const c_char) -> R) -> R {
        let owned: Vec<CString> = args.iter().map(|a| cstring(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(ptr::null());
        f(ptrs.as_mut_ptr())
    }

    pub fn command(&self, args: &[&str]) -> Result<()> {
        let rc = Self::with_args(args, |p| unsafe { ffi::mpv_command(self.raw(), p) });
        check(rc, || format!("command {args:?}"))
    }

    pub fn command_string(&self, command: &str) -> Result<()> {
        let c = cstring(command);
        check(unsafe { ffi::mpv_command_string(self.raw(), c.as_ptr()) }, || format!("command '{command}'"))
    }

    pub fn command_async(&self, args: &[&str]) -> Result<()> {
        let rc = Self::with_args(args, |p| unsafe { ffi::mpv_command_async(self.raw(), 0, p) });
        check(rc, || format!("command {args:?}"))
    }

    pub fn expand_text(&self, text: &str) -> Option<String> {
        let mut node = ffi::mpv_node { u: ffi::mpv_node_value { int64: 0 }, format: ffi::MPV_FORMAT_NONE };
        let rc = Self::with_args(&["expand-text", text], |p| unsafe { ffi::mpv_command_ret(self.raw(), p, &mut node) });
        if rc < 0 {
            return None;
        }
        let out = if node.format == ffi::MPV_FORMAT_STRING {
            unsafe { Some(CStr::from_ptr(node.u.string).to_string_lossy().into_owned()) }
        } else {
            None
        };
        unsafe { ffi::mpv_free_node_contents(&mut node) };
        out
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let n = cstring(name);
        let raw = unsafe { ffi::mpv_get_property_string(self.raw(), n.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(raw).to_string_lossy().into_owned() };
        unsafe { ffi::mpv_free(raw.cast()) };
        Some(s)
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        let n = cstring(name);
        let mut v: f64 = 0.0;
        let rc = unsafe {
            ffi::mpv_get_property(self.raw(), n.as_ptr(), ffi::MPV_FORMAT_DOUBLE, (&mut v as *mut f64).cast())
        };
        (rc >= 0).then_some(v)
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        let n = cstring(name);
        let mut v: i64 = 0;
        let rc = unsafe {
            ffi::mpv_get_property(self.raw(), n.as_ptr(), ffi::MPV_FORMAT_INT64, (&mut v as *mut i64).cast())
        };
        (rc >= 0).then_some(v)
    }

    pub fn get_bool(&self, name: &str) -> Option<bool> {
        let n = cstring(name);
        let mut v: c_int = 0;
        let rc = unsafe {
            ffi::mpv_get_property(self.raw(), n.as_ptr(), ffi::MPV_FORMAT_FLAG, (&mut v as *mut c_int).cast())
        };
        (rc >= 0).then_some(v != 0)
    }

    pub fn set_f64(&self, name: &str, value: f64) {
        let n = cstring(name);
        let mut v = value;
        unsafe {
            ffi::mpv_set_property_async(self.raw(), 0, n.as_ptr(), ffi::MPV_FORMAT_DOUBLE, (&mut v as *mut f64).cast())
        };
    }

    pub fn set_bool(&self, name: &str, value: bool) {
        let n = cstring(name);
        let mut v: c_int = value.into();
        unsafe {
            ffi::mpv_set_property_async(self.raw(), 0, n.as_ptr(), ffi::MPV_FORMAT_FLAG, (&mut v as *mut c_int).cast())
        };
    }

    pub fn set_string(&self, name: &str, value: &str) {
        let n = cstring(name);
        let v = cstring(value);
        let mut p: *const c_char = v.as_ptr();
        unsafe {
            ffi::mpv_set_property_async(
                self.raw(),
                0,
                n.as_ptr(),
                ffi::MPV_FORMAT_STRING,
                (&mut p as *mut *const c_char).cast(),
            )
        };
    }

    pub fn observe(&self, id: u64, name: &str, format: Format) {
        let n = cstring(name);
        unsafe { ffi::mpv_observe_property(self.raw(), id, n.as_ptr(), format.raw()) };
    }

    pub fn request_log_messages(&self, level: &str) {
        let l = cstring(level);
        unsafe { ffi::mpv_request_log_messages(self.raw(), l.as_ptr()) };
    }

    /// # Safety
    /// `data` must stay valid for as long as the callback can fire, and `callback` must be thread-safe.
    pub unsafe fn set_wakeup_callback(&self, callback: unsafe extern "C" fn(*mut c_void), data: *mut c_void) {
        ffi::mpv_set_wakeup_callback(self.raw(), Some(callback), data);
    }

    pub fn clear_wakeup_callback(&self) {
        unsafe { ffi::mpv_set_wakeup_callback(self.raw(), None, ptr::null_mut()) };
    }

    pub fn next_event(&self) -> Option<Event> {
        self.wait_event(0.0)
    }

    /// Waits up to `timeout` seconds for the next event. Only for a handle
    /// that no other thread drains.
    pub fn wait_event(&self, timeout: f64) -> Option<Event> {
        let ev = unsafe { &*ffi::mpv_wait_event(self.raw(), timeout) };
        if ev.event_id == ffi::MPV_EVENT_NONE {
            return None;
        }
        Some(unsafe { decode_event(ev) })
    }

    /// `screenshot-raw video`: the current frame after video filters, as bgr0
    /// (B, G, R, unused) rows of `stride` bytes.
    pub fn screenshot_raw(&self) -> Option<RawImage> {
        let mut node = ffi::mpv_node { u: ffi::mpv_node_value { int64: 0 }, format: ffi::MPV_FORMAT_NONE };
        let rc = Self::with_args(&["screenshot-raw", "video"], |p| unsafe {
            ffi::mpv_command_ret(self.raw(), p, &mut node)
        });
        if rc < 0 {
            return None;
        }
        let image = unsafe { raw_image_from_node(&node) };
        unsafe { ffi::mpv_free_node_contents(&mut node) };
        image
    }
}

#[derive(Debug, Clone)]
pub struct RawImage {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub data: Vec<u8>,
}

unsafe fn raw_image_from_node(node: &ffi::mpv_node) -> Option<RawImage> {
    if node.format != ffi::MPV_FORMAT_NODE_MAP || node.u.list.is_null() {
        return None;
    }
    let list = &*(node.u.list as *const ffi::mpv_node_list);
    let (mut w, mut h, mut stride, mut format, mut data) = (0i64, 0i64, 0i64, String::new(), None);
    for i in 0..list.num.max(0) as usize {
        let key = lossy(*list.keys.add(i));
        let value = &*list.values.add(i);
        match (key.as_str(), value.format) {
            ("w", ffi::MPV_FORMAT_INT64) => w = value.u.int64,
            ("h", ffi::MPV_FORMAT_INT64) => h = value.u.int64,
            ("stride", ffi::MPV_FORMAT_INT64) => stride = value.u.int64,
            ("format", ffi::MPV_FORMAT_STRING) => format = lossy(value.u.string),
            ("data", ffi::MPV_FORMAT_BYTE_ARRAY) if !value.u.list.is_null() => {
                let bytes = &*(value.u.list as *const ffi::mpv_byte_array);
                if !bytes.data.is_null() {
                    data = Some(std::slice::from_raw_parts(bytes.data as *const u8, bytes.size).to_vec());
                }
            }
            _ => {}
        }
    }
    let data = data?;
    let (width, height, stride) = (usize::try_from(w).ok()?, usize::try_from(h).ok()?, usize::try_from(stride).ok()?);
    let fits = width > 0 && height > 0 && stride >= width * 4 && data.len() >= stride * height;
    (fits && (format == "bgr0" || format == "bgra")).then_some(RawImage { width, height, stride, data })
}

impl Mpv {
    /// Destroys the core. No other method may be called afterwards.
    pub fn terminate(&self) {
        if !self.destroyed.swap(true, Ordering::AcqRel) {
            unsafe { ffi::mpv_terminate_destroy(self.raw()) };
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.terminate();
    }
}

unsafe fn lossy(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

unsafe fn decode_event(ev: &ffi::mpv_event) -> Event {
    match ev.event_id {
        ffi::MPV_EVENT_SHUTDOWN => Event::Shutdown,
        ffi::MPV_EVENT_LOG_MESSAGE => {
            let m = &*(ev.data as *const ffi::mpv_event_log_message);
            Event::Log { level: lossy(m.level), prefix: lossy(m.prefix), text: lossy(m.text) }
        }
        ffi::MPV_EVENT_START_FILE => Event::StartFile,
        ffi::MPV_EVENT_END_FILE => {
            let e = &*(ev.data as *const ffi::mpv_event_end_file);
            let reason = match e.reason {
                ffi::MPV_END_FILE_REASON_EOF => EndReason::Eof,
                ffi::MPV_END_FILE_REASON_STOP => EndReason::Stop,
                ffi::MPV_END_FILE_REASON_QUIT => EndReason::Quit,
                ffi::MPV_END_FILE_REASON_ERROR => EndReason::Error,
                ffi::MPV_END_FILE_REASON_REDIRECT => EndReason::Redirect,
                _ => EndReason::Unknown,
            };
            Event::EndFile { reason, error: e.error }
        }
        ffi::MPV_EVENT_FILE_LOADED => Event::FileLoaded,
        ffi::MPV_EVENT_CLIENT_MESSAGE => {
            let m = &*(ev.data as *const ffi::mpv_event_client_message);
            let args = (0..m.num_args.max(0) as usize).map(|i| lossy(*m.args.add(i))).collect();
            Event::ClientMessage(args)
        }
        ffi::MPV_EVENT_VIDEO_RECONFIG => Event::VideoReconfig,
        ffi::MPV_EVENT_SEEK => Event::Seek,
        ffi::MPV_EVENT_PLAYBACK_RESTART => Event::PlaybackRestart,
        ffi::MPV_EVENT_PROPERTY_CHANGE => {
            let p = &*(ev.data as *const ffi::mpv_event_property);
            let value = match p.format {
                ffi::MPV_FORMAT_FLAG => Value::Flag(*(p.data as *const c_int) != 0),
                ffi::MPV_FORMAT_INT64 => Value::Int64(*(p.data as *const i64)),
                ffi::MPV_FORMAT_DOUBLE => Value::Double(*(p.data as *const f64)),
                ffi::MPV_FORMAT_STRING => Value::Str(lossy(*(p.data as *const *const c_char))),
                _ => Value::None,
            };
            Event::Property { id: ev.reply_userdata, value }
        }
        _ => Event::Other,
    }
}
