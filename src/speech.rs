//! Subtitles generated from speech, on-device.
//!
//! How it works:
//!
//! * **Audio.** A second, private libmpv core opens the same media with video
//!   and subtitles off and `ao=pcm`, resampling to 16 kHz mono s16 and writing
//!   it into a pipe this module reads. `ao=pcm` is untimed, so it decodes as
//!   fast as we read; when we stop reading, the pipe fills and the decoder
//!   blocks (no CPU) until we want more. Each [`Segment`] is one such core,
//!   started at a position with `start=` and an exact (hr) seek, so the audio's
//!   time is the start plus the samples read. A second core rather than a tap
//!   on the playing one (an `af` lavfi filter) because a tap only sees audio at
//!   playback speed and only what is played: it cannot run ahead of the
//!   playhead, and seeking would leave gaps. A second core rather than an
//!   ffmpeg subprocess because Vega does not ship ffmpeg, while libmpv opens
//!   everything the player can, network streams included.
//! * **Recognition.** The samples go to Apple's SpeechAnalyzer +
//!   SpeechTranscriber (swift/Speech.swift, macOS 26), which reports words with
//!   time ranges. Recognition runs in a system service on the Neural Engine,
//!   at many times real time.
//! * **Cues.** Words are grouped into subtitle cues ([`cues`]): a new cue at a
//!   pause, a sentence end or when a cue would exceed two lines or six seconds.
//!
//! The controller (src/ui/speech_subs.rs) decides where segments start
//! ([`plan`]), keeps the cues, and shows them as an mpv subtitle track.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, CStr, CString};
use std::fs::File;
use std::io::Read;
use std::os::fd::{FromRawFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::mpv::{EndReason, Event, Mpv};

pub const SAMPLE_RATE: f64 = 16_000.0;
/// How far ahead of the playhead audio is decoded and transcribed.
pub const AHEAD: f64 = 120.0;

/// Spoken languages offered in Settings (SpeechTranscriber locales).
pub const SPEECH_LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("es", "Español"),
    ("pt", "Português"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh-Hans", "普通话 (简体)"),
    ("zh-Hant", "國語 (繁體)"),
    ("yue", "粵語"),
    ("hi", "हिन्दी"),
];

extern "C" {
    fn vega_speech_available() -> i32;
    fn vega_speech_prepare(id: u64, code: *const c_char, callback: extern "C" fn(u64, i32, *const c_char));
    fn vega_speech_start(id: u64, locale: *const c_char, callback: extern "C" fn(u64, i32, *const c_char));
    fn vega_speech_feed(id: u64, samples: *const i16, count: usize);
    fn vega_speech_finish(id: u64);
    fn vega_speech_cancel(id: u64);

    fn pipe(fds: *mut c_int) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn poll(fds: *mut PollFd, nfds: u32, timeout: c_int) -> c_int;
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 0x1;

const READY: i32 = 0;
const PROGRESS: i32 = 1;
const UNSUPPORTED: i32 = 2;
const UNAVAILABLE: i32 = 3;
const RESULT: i32 = 5;
const FINISHED: i32 = 6;

type Handler = Box<dyn FnMut(i32, String) + Send>;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static HANDLERS: Mutex<Option<HashMap<u64, Handler>>> = Mutex::new(None);

fn register(handler: Handler) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut h) = HANDLERS.lock() {
        h.get_or_insert_with(HashMap::new).insert(id, handler);
    }
    id
}

extern "C" fn on_speech(id: u64, status: i32, text: *const c_char) {
    let text =
        if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() };
    // Take the handler out while it runs so it may call back into this module.
    let Some(mut handler) = HANDLERS.lock().ok().and_then(|mut h| h.as_mut().and_then(|m| m.remove(&id))) else {
        return;
    };
    let last = !matches!(status, PROGRESS | RESULT);
    handler(status, text);
    if !last {
        if let Ok(mut h) = HANDLERS.lock() {
            h.get_or_insert_with(HashMap::new).insert(id, handler);
        }
    }
}

fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

pub fn available() -> bool {
    unsafe { vega_speech_available() == 1 }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Prepared {
    /// Downloading the model: fraction done.
    Progress(f64),
    /// Ready; holds the locale to transcribe with ("en_US").
    Ready(String),
    Unsupported(String),
    Unavailable,
    Failed(String),
}

/// Makes sure the speech model for `language` is installed, downloading it if
/// needed. `update` runs on a background thread, once per progress step and
/// once with the outcome.
pub fn prepare(language: &str, mut update: impl FnMut(Prepared) + Send + 'static) {
    let id = register(Box::new(move |status, text| {
        update(match status {
            PROGRESS => Prepared::Progress(text.parse().unwrap_or(0.0)),
            READY => Prepared::Ready(text),
            UNSUPPORTED => Prepared::Unsupported(text),
            UNAVAILABLE => Prepared::Unavailable,
            _ => Prepared::Failed(text),
        })
    }));
    let code = cstring(language);
    unsafe { vega_speech_prepare(id, code.as_ptr(), on_speech) };
}

/// One recognized word (or token) with its time in the media, in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Parses the bridge's "start\tend\ttext" lines, shifting times by `offset`.
pub fn parse_runs(text: &str, offset: f64) -> Vec<Run> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let start: f64 = parts.next()?.parse().ok()?;
            let end: f64 = parts.next()?.parse().ok()?;
            let text = parts.next()?.to_owned();
            Some(Run { start: start + offset, end: end.max(start) + offset, text })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

const LINE_WIDTH: usize = 42;
const MAX_CUE_SECONDS: f64 = 6.0;
const PAUSE_SPLIT: f64 = 0.8;
const MIN_CUE_SECONDS: f64 = 1.0;
const LINGER: f64 = 0.6;

fn is_wide(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
}

/// Display width in half-width columns: CJK characters count double.
fn width(text: &str) -> usize {
    text.chars().map(|c| if is_wide(c) { 2 } else { 1 }).sum()
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end().ends_with(['.', '?', '!', '。', '？', '！', '…'])
}

fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ",").replace(" .", ".")
}

/// Breaks a cue longer than one line into two, near the middle.
fn wrap(text: &str) -> String {
    let total = width(text);
    if total <= LINE_WIDTH {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut best: Option<(usize, usize)> = None;
    let mut column: usize = 0;
    for (i, c) in chars.iter().enumerate() {
        column += if is_wide(*c) { 2 } else { 1 };
        if i + 1 >= chars.len() {
            break;
        }
        // Break at spaces and CJK punctuation; any other wide character is a fallback.
        let penalty = if *c == ' ' || matches!(c, '、' | '，' | '。' | '？' | '！') {
            0
        } else if is_wide(*c) {
            10
        } else {
            continue;
        };
        let score = column.abs_diff(total / 2) + penalty;
        if best.is_none_or(|(_, s)| score < s) {
            best = Some((i, score));
        }
    }
    let Some((at, _)) = best else { return text.to_owned() };
    let first: String = chars[..=at].iter().collect();
    let second: String = chars[at + 1..].iter().collect();
    format!("{}\n{}", first.trim_end(), second.trim_start())
}

/// Groups recognized words into subtitle cues.
pub fn cues(runs: &[Run]) -> Vec<Cue> {
    let mut out: Vec<Cue> = Vec::new();
    let mut text = String::new();
    let mut start = 0.0;
    let mut end = 0.0;
    let flush = |text: &mut String, start: f64, end: f64, out: &mut Vec<Cue>| {
        let t = tidy(text);
        if !t.is_empty() {
            out.push(Cue { start, end, text: t });
        }
        text.clear();
    };
    for run in runs {
        if run.text.trim().is_empty() && text.is_empty() {
            continue;
        }
        if !text.trim().is_empty() {
            let joined = width(&tidy(&format!("{text}{}", run.text)));
            if run.start - end > PAUSE_SPLIT || joined > 2 * LINE_WIDTH || run.end - start > MAX_CUE_SECONDS {
                flush(&mut text, start, end, &mut out);
            }
        }
        if text.is_empty() {
            start = run.start;
        }
        text.push_str(&run.text);
        end = run.end;
        if ends_sentence(&run.text) && width(&tidy(&text)) >= 16 {
            flush(&mut text, start, end, &mut out);
        }
    }
    flush(&mut text, start, end, &mut out);
    for i in 0..out.len() {
        let next = out.get(i + 1).map(|c| c.start - 0.05).unwrap_or(f64::INFINITY);
        let cue = &mut out[i];
        cue.end = (cue.end + LINGER).max(cue.start + MIN_CUE_SECONDS).min(next).max(cue.start + 0.2);
        cue.text = wrap(&cue.text);
    }
    out
}

/// Adds a batch of new cues, replacing older cues that start within its
/// span (the same audio transcribed again), and trims overlaps: a cue that
/// lingers past the start of the next one ends just before it.
pub fn merge_cues(cues: &mut Vec<Cue>, new: Vec<Cue>) {
    let (Some(first), Some(last)) = (new.first(), new.last()) else { return };
    let (from, to) = (first.start, last.end);
    cues.retain(|c| c.start < from || c.start >= to);
    cues.extend(new);
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    for i in 1..cues.len() {
        let next = cues[i].start;
        let cue = &mut cues[i - 1];
        if cue.end > next - 0.05 {
            cue.end = (next - 0.05).max(cue.start + 0.2);
        }
    }
}

fn srt_time(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

pub fn srt(cues: &[Cue]) -> String {
    let mut out = String::new();
    for (i, c) in cues.iter().enumerate() {
        out.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, srt_time(c.start), srt_time(c.end), c.text));
    }
    out
}

/// Time ranges already transcribed, merged and sorted.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Coverage(pub Vec<(f64, f64)>);

impl Coverage {
    const JOIN: f64 = 1.0;

    pub fn add(&mut self, start: f64, end: f64) {
        if end <= start {
            return;
        }
        self.0.push((start, end));
        self.0.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (s, e) in self.0.drain(..) {
            match merged.last_mut() {
                Some(last) if s <= last.1 + Self::JOIN => last.1 = last.1.max(e),
                _ => merged.push((s, e)),
            }
        }
        self.0 = merged;
    }

    /// Where transcription is needed next for a viewer at `t`: the end of the
    /// covered range `t` is in, or `t` itself.
    pub fn frontier(&self, t: f64) -> f64 {
        self.0.iter().find(|(s, e)| *s <= t + Self::JOIN && t < *e).map(|(_, e)| *e).unwrap_or(t)
    }

    /// Start of the first covered range after `t`.
    pub fn next_start(&self, t: f64) -> Option<f64> {
        self.0.iter().map(|(s, _)| *s).find(|s| *s > t)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Running {
    pub start: f64,
    /// Media time reached so far.
    pub position: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Plan {
    /// Leave things as they are.
    Keep,
    /// Stop the running segment, if any; nothing is wanted now.
    Stop,
    /// (Re)start a segment at `at`, stopping at `until` if given.
    Start { at: f64, until: Option<f64> },
}

/// Decides where transcription should happen for a viewer at `playhead`.
pub fn plan(coverage: &Coverage, running: Option<Running>, playhead: f64, duration: Option<f64>, wanted: bool) -> Plan {
    if !wanted {
        return if running.is_some() { Plan::Stop } else { Plan::Keep };
    }
    let frontier = coverage.frontier(playhead);
    if let Some(r) = running {
        // The running segment is at or just behind the frontier: it is doing
        // the work that is needed.
        if r.start <= frontier + Coverage::JOIN && frontier <= r.position + 10.0 {
            return Plan::Keep;
        }
    }
    if duration.is_some_and(|d| frontier >= d - 1.0) || frontier - playhead > AHEAD {
        return Plan::Keep;
    }
    // Starting at the playhead: begin a little earlier to catch the line being spoken.
    let at = if frontier <= playhead + 0.01 { (playhead - 1.5).max(0.0) } else { frontier };
    Plan::Start { at, until: coverage.next_start(at) }
}

/// What to decode for a segment.
#[derive(Debug, Clone)]
pub struct Source {
    /// Path or URL mpv opens.
    pub path: String,
    /// Audio track id within `path`, or "auto".
    pub aid: String,
}

#[derive(Debug)]
pub enum SegmentEvent {
    Runs(Vec<Run>),
    /// Media time decoded and handed to the recognizer so far.
    Position(f64),
    /// Decoding or recognition failed.
    Failed(String),
    /// The segment is over; `reached` is the media time it got to.
    Done {
        reached: f64,
        cancelled: bool,
    },
}

/// One decode-and-transcribe run from a position.
pub struct Segment {
    stop: Arc<AtomicBool>,
}

impl Segment {
    /// Starts decoding `source` at `start` on a new thread, transcribing with
    /// `locale` up to `until` (or the end), never more than [`AHEAD`] seconds
    /// beyond `main`'s playhead. `events` runs on background threads.
    pub fn spawn(
        source: Source,
        start: f64,
        until: Option<f64>,
        locale: &str,
        main: Arc<Mpv>,
        events: impl Fn(SegmentEvent) + Send + Sync + 'static,
    ) -> Segment {
        let events = Arc::new(events);
        let stop = Arc::new(AtomicBool::new(false));
        let reached = Arc::new(AtomicU64::new(start.to_bits()));
        let recognizer_events = Arc::clone(&events);
        let recognizer_reached = Arc::clone(&reached);
        let recognizer_stop = Arc::clone(&stop);
        let id = register(Box::new(move |status, text| match status {
            RESULT => recognizer_events(SegmentEvent::Runs(parse_runs(&text, start))),
            FINISHED => {
                let reached = f64::from_bits(recognizer_reached.load(Ordering::Acquire));
                let cancelled = recognizer_stop.load(Ordering::Acquire);
                recognizer_events(SegmentEvent::Done { reached, cancelled });
            }
            _ if !text.is_empty() => recognizer_events(SegmentEvent::Failed(text)),
            _ => {}
        }));
        let locale = cstring(locale);
        unsafe { vega_speech_start(id, locale.as_ptr(), on_speech) };
        let thread_stop = Arc::clone(&stop);
        let spawned = std::thread::Builder::new().name("vega-speech-decode".into()).spawn(move || {
            let result = decode(id, &source, start, until, &main, &thread_stop, &reached, &*events);
            if let Err(e) = &result {
                events(SegmentEvent::Failed(e.clone()));
            }
            if thread_stop.load(Ordering::Acquire) || result.is_err() {
                unsafe { vega_speech_cancel(id) };
            } else {
                unsafe { vega_speech_finish(id) };
            }
        });
        if spawned.is_err() {
            unsafe { vega_speech_cancel(id) };
        }
        Segment { stop }
    }

    /// Stops decoding; what was already fed is dropped. `Done` still follows.
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Pipe {
    read: Option<File>,
    write: RawFd,
}

impl Pipe {
    fn new() -> Result<Pipe, String> {
        let mut fds = [0 as c_int; 2];
        if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Pipe { read: Some(unsafe { File::from_raw_fd(fds[0]) }), write: fds[1] })
    }

    fn readable(&self, timeout_ms: i32) -> bool {
        use std::os::fd::AsRawFd;
        let Some(read) = &self.read else { return false };
        let mut p = PollFd { fd: read.as_raw_fd(), events: POLLIN, revents: 0 };
        unsafe { poll(&mut p, 1, timeout_ms) > 0 }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        unsafe { close(self.write) };
    }
}

/// Options for the private decoding core: audio only, nothing from the
/// user's configuration, no scripts, PCM out.
fn decoder_options(source: &Source, start: f64, fd: RawFd) -> Vec<(&'static str, String)> {
    let mut opts: Vec<(&'static str, String)> = [
        ("config", "no"),
        ("terminal", "no"),
        ("idle", "yes"),
        ("osc", "no"),
        ("ytdl", "no"),
        ("load-scripts", "no"),
        ("load-stats-overlay", "no"),
        ("load-console", "no"),
        ("load-osd-console", "no"),
        ("load-auto-profiles", "no"),
        ("load-select", "no"),
        ("load-commands", "no"),
        ("load-context-menu", "no"),
        ("load-positioning", "no"),
        ("input-default-bindings", "no"),
        ("resume-playback", "no"),
        ("save-position-on-quit", "no"),
        ("vid", "no"),
        ("sid", "no"),
        ("audio-display", "no"),
        ("sub-auto", "no"),
        ("audio-file-auto", "no"),
        ("cover-art-auto", "no"),
        ("hr-seek", "yes"),
        ("ao", "pcm"),
        ("ao-pcm-waveheader", "no"),
        ("audio-format", "s16"),
        ("audio-samplerate", "16000"),
        ("audio-channels", "mono"),
        ("volume", "100"),
        ("replaygain", "no"),
        ("demuxer-max-bytes", "8MiB"),
        ("demuxer-max-back-bytes", "0"),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.to_owned()))
    .collect();
    opts.push(("aid", source.aid.clone()));
    opts.push(("ao-pcm-file", format!("/dev/fd/{fd}")));
    opts.push(("start", format!("{start:.3}")));
    opts
}

#[allow(clippy::too_many_arguments)]
fn decode(
    id: u64,
    source: &Source,
    start: f64,
    until: Option<f64>,
    main: &Mpv,
    stop: &AtomicBool,
    reached: &AtomicU64,
    events: &(dyn Fn(SegmentEvent) + Send + Sync),
) -> Result<(), String> {
    let mut pipe = Pipe::new()?;
    let decoder = Mpv::create().map_err(|e| e.to_string())?;
    for (k, v) in decoder_options(source, start, pipe.write) {
        // Options this libmpv build lacks (older versions) are not fatal.
        if let Err(e) = decoder.set_option(k, &v) {
            if matches!(k, "ao" | "ao-pcm-file" | "audio-format" | "audio-samplerate" | "audio-channels" | "start") {
                return Err(e.to_string());
            }
        }
    }
    decoder.initialize().map_err(|e| e.to_string())?;
    decoder.command(&["loadfile", &source.path]).map_err(|e| e.to_string())?;

    let mut buf = vec![0u8; 32_000];
    let mut carry: Option<u8> = None;
    let mut samples: Vec<i16> = Vec::with_capacity(16_000);
    let mut fed: u64 = 0;
    let mut ended = false;
    let mut last_report = start;
    let result = loop {
        if stop.load(Ordering::Acquire) {
            break Ok(());
        }
        while let Some(event) = decoder.next_event() {
            match event {
                Event::EndFile { reason: EndReason::Error, error } => {
                    ended = true;
                    if fed == 0 {
                        decoder.terminate();
                        return Err(format!("could not decode the audio ({error})"));
                    }
                }
                Event::EndFile { .. } | Event::Shutdown => ended = true,
                _ => {}
            }
        }
        let position = start + fed as f64 / SAMPLE_RATE;
        if until.is_some_and(|u| position >= u) {
            break Ok(());
        }
        let playhead = main.get_f64("time-pos").unwrap_or(position);
        if position - playhead > AHEAD {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        if !pipe.readable(200) {
            if ended {
                break Ok(());
            }
            continue;
        }
        let Some(read) = pipe.read.as_mut() else { break Ok(()) };
        let n = match read.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => break Err(e.to_string()),
        };
        samples.clear();
        let mut bytes = buf[..n].iter().copied();
        if let Some(lo) = carry.take() {
            if let Some(hi) = bytes.next() {
                samples.push(i16::from_le_bytes([lo, hi]));
            }
        }
        let rest: Vec<u8> = bytes.collect();
        let mut pairs = rest.chunks_exact(2);
        samples.extend(pairs.by_ref().map(|p| i16::from_le_bytes([p[0], p[1]])));
        carry = pairs.remainder().first().copied();
        if let Some(u) = until {
            let allowed = ((u - start) * SAMPLE_RATE).max(0.0) as u64;
            samples.truncate(allowed.saturating_sub(fed) as usize);
        }
        if !samples.is_empty() {
            unsafe { vega_speech_feed(id, samples.as_ptr(), samples.len()) };
            fed += samples.len() as u64;
        }
        let position = start + fed as f64 / SAMPLE_RATE;
        reached.store(position.to_bits(), Ordering::Release);
        if position - last_report >= 5.0 {
            last_report = position;
            events(SegmentEvent::Position(position));
        }
    };
    // Closing the read end first makes a write blocked in the decoder fail
    // (EPIPE; Rust ignores SIGPIPE), so shutting the core down cannot hang.
    pipe.read = None;
    decoder.terminate();
    result
}

/// Spoken language to recognize: the setting, else the audio track's
/// language, else the first system language. Returns a BCP 47-ish code.
pub fn resolve_language(setting: &str, track_lang: &str, preferred: &[String]) -> String {
    if setting != "auto" && !setting.is_empty() {
        return setting.to_owned();
    }
    let track = crate::translate::short_language(track_lang);
    if !track.is_empty() {
        return track;
    }
    preferred.first().cloned().unwrap_or_else(|| "en".to_owned())
}

/// Base language of a code: "en-US" → "en", "zh-Hant" → "zh".
pub fn base_language(code: &str) -> String {
    code.split(['-', '_']).next().unwrap_or(code).to_ascii_lowercase()
}

/// English name of a language for the track title, in the UI language when known.
pub fn language_name(code: &str) -> String {
    let base = base_language(code);
    SPEECH_LANGUAGES
        .iter()
        .find(|(c, _)| base_language(c) == base)
        .map(|(_, name)| (*name).to_owned())
        .unwrap_or_else(|| code.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(start: f64, end: f64, text: &str) -> Run {
        Run { start, end, text: text.into() }
    }

    #[test]
    fn parses_bridge_lines_with_offset() {
        let runs = parse_runs("0.240\t0.600\t and\n0.600\t0.780\t welcome\nbad line\n", 10.0);
        assert_eq!(runs, vec![run(10.24, 10.6, " and"), run(10.6, 10.78, " welcome")]);
    }

    #[test]
    fn cues_split_on_pauses_and_sentences() {
        let runs = vec![
            run(0.0, 0.4, "Hello"),
            run(0.4, 0.8, " there,"),
            run(0.8, 1.2, " how"),
            run(1.2, 1.5, " are"),
            run(1.5, 2.0, " you today?"),
            run(4.0, 4.5, "Fine."),
        ];
        let c = cues(&runs);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].text, "Hello there, how are you today?");
        assert_eq!(c[0].start, 0.0);
        assert!((c[0].end - 2.6).abs() < 1e-9);
        assert_eq!(c[1].text, "Fine.");
        assert!(c[1].end - c[1].start >= MIN_CUE_SECONDS);
    }

    #[test]
    fn long_speech_is_cut_and_wrapped() {
        let words: Vec<Run> =
            (0..40).map(|i| run(i as f64 * 0.3, i as f64 * 0.3 + 0.28, &format!(" word{i}"))).collect();
        let c = cues(&words);
        assert!(c.len() > 2);
        for cue in &c {
            assert!(cue.end - cue.start <= MAX_CUE_SECONDS + LINGER + 0.01);
            assert!(cue.text.lines().count() <= 2);
            assert!(cue.text.lines().all(|l| width(l) <= LINE_WIDTH + 8), "{:?}", cue.text);
        }
        for pair in c.windows(2) {
            assert!(pair[0].end <= pair[1].start);
        }
    }

    #[test]
    fn japanese_wraps_without_spaces() {
        let text = "今日はとてもいい天気ですね、散歩に行きましょうか。駅の近くに新しいカフェができたそうです";
        let wrapped = wrap(text);
        let lines: Vec<&str> = wrapped.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines.concat(), text);
        assert!(lines[0].ends_with('、') || lines[0].ends_with('。'), "{wrapped}");
    }

    #[test]
    fn merging_replaces_overlaps() {
        let mut all =
            vec![Cue { start: 0.0, end: 1.0, text: "a".into() }, Cue { start: 5.0, end: 6.0, text: "b".into() }];
        merge_cues(&mut all, vec![Cue { start: 4.5, end: 7.0, text: "c".into() }]);
        assert_eq!(all.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["a", "c"]);
    }

    #[test]
    fn srt_format() {
        let s = srt(&[Cue { start: 3661.5, end: 3662.25, text: "Hi\nthere".into() }]);
        assert_eq!(s, "1\n01:01:01,500 --> 01:01:02,250\nHi\nthere\n\n");
    }

    #[test]
    fn coverage_merges_and_finds_frontier() {
        let mut c = Coverage::default();
        c.add(0.0, 10.0);
        c.add(30.0, 40.0);
        c.add(10.5, 20.0);
        assert_eq!(c.0, vec![(0.0, 20.0), (30.0, 40.0)]);
        assert_eq!(c.frontier(5.0), 20.0);
        assert_eq!(c.frontier(25.0), 25.0);
        assert_eq!(c.next_start(25.0), Some(30.0));
        assert_eq!(c.next_start(35.0), None);
    }

    #[test]
    fn planning() {
        let mut cov = Coverage::default();
        // Nothing yet: start just before the playhead.
        assert_eq!(plan(&cov, None, 10.0, Some(100.0), true), Plan::Start { at: 8.5, until: None });
        // A segment working from the playhead is kept.
        let r = Running { start: 8.5, position: 50.0 };
        assert_eq!(plan(&cov, Some(r), 12.0, Some(100.0), true), Plan::Keep);
        // Seeking far away restarts there.
        assert_eq!(plan(&cov, Some(r), 80.0, Some(600.0), true), Plan::Start { at: 78.5, until: None });
        // Seeking back into covered audio continues from its end, up to the next covered range.
        cov.add(0.0, 30.0);
        cov.add(60.0, 90.0);
        assert_eq!(plan(&cov, None, 5.0, Some(600.0), true), Plan::Start { at: 30.0, until: Some(60.0) });
        // Far enough ahead already: nothing to do.
        cov.add(0.0, 400.0);
        assert_eq!(plan(&cov, None, 5.0, Some(600.0), true), Plan::Keep);
        // Covered to the end.
        assert_eq!(plan(&cov, None, 300.0, Some(400.5), true), Plan::Keep);
        // Not wanted: stop.
        assert_eq!(plan(&cov, Some(r), 5.0, None, false), Plan::Stop);
        assert_eq!(plan(&cov, None, 5.0, None, false), Plan::Keep);
    }

    #[test]
    fn languages() {
        assert_eq!(resolve_language("ja", "eng", &[]), "ja");
        assert_eq!(resolve_language("auto", "jpn", &["en-US".into()]), "ja");
        assert_eq!(resolve_language("auto", "", &["es-PE".into()]), "es-PE");
        assert_eq!(resolve_language("auto", "und", &[]), "en");
        assert_eq!(base_language("zh-Hant"), "zh");
        assert_eq!(language_name("en-US"), "English");
    }
}
