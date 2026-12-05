//! Scrub-bar thumbnails.
//!
//! A second, headless libmpv instance (no video or audio output, paused,
//! keyframe-only seeks, hardware decoding with copy-back, scaled down by a
//! video filter) grabs frames on a utility-QoS thread. It starts the first
//! time the pointer is over the scrub bar, only decodes the frame under the
//! pointer (and, outside Efficient quality and Low Power Mode, a few on either
//! side of it), keeps a small cache per file, and drops everything when the
//! file changes. Network streams work the same way: the instance opens the URL
//! the player resolved, with the player's HTTP headers.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::mpv::{EndReason, Event, Mpv};
use crate::sys::{self, CgImage};

/// Options the player may have set (on the command line, per file or from a
/// plugin) that the thumbnail instance needs to open the same stream.
pub const NETWORK_OPTIONS: &[&str] = &[
    "user-agent",
    "referrer",
    "http-header-fields",
    "http-proxy",
    "cookies",
    "cookies-file",
    "tls-verify",
    "tls-ca-file",
    "network-timeout",
    "demuxer-lavf-o",
    "stream-lavf-o",
    "load-unsafe-playlists",
];

const IDLE_UNLOAD: Duration = Duration::from_secs(30);
const LOCAL_TIMEOUT: Duration = Duration::from_secs(5);
const NETWORK_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_FAILURES: u32 = 4;
const PREFETCH: u32 = 3;
const NEAREST: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub url: String,
    pub options: Vec<(String, String)>,
}

impl Source {
    pub fn is_network(&self) -> bool {
        is_network(&self.url)
    }
}

pub fn is_network(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, _)) => !scheme.eq_ignore_ascii_case("file"),
        None => false,
    }
}

/// Seconds of video each thumbnail stands for: about 600 per file, never
/// finer than 2 s (6 s for streams, where each one costs a download) and
/// twice as coarse in Efficient quality.
pub fn interval_for(duration: f64, network: bool, efficient: bool) -> f64 {
    let min = if network { 6.0 } else { 2.0 };
    let base = (duration / 600.0).clamp(min, 30.0);
    if efficient {
        base * 2.0
    } else {
        base
    }
}

pub fn bucket_of(time: f64, interval: f64) -> u32 {
    if !time.is_finite() || interval <= 0.0 {
        return 0;
    }
    (time.max(0.0) / interval).floor().min(f64::from(u32::MAX)) as u32
}

/// Where to grab bucket `bucket`'s frame: its middle, kept inside the file.
pub fn bucket_time(bucket: u32, interval: f64, duration: f64) -> f64 {
    let t = (f64::from(bucket) + 0.5) * interval;
    if duration > 1.0 {
        t.min(duration - 1.0)
    } else {
        t
    }
}

pub struct Thumbnail {
    pub image: CgImage,
    pub width: usize,
    pub height: usize,
}

struct Cache {
    map: HashMap<u32, Arc<Thumbnail>>,
    order: VecDeque<u32>,
    capacity: usize,
}

impl Cache {
    fn new(capacity: usize) -> Self {
        Cache { map: HashMap::new(), order: VecDeque::new(), capacity }
    }

    fn contains(&self, bucket: u32) -> bool {
        self.map.contains_key(&bucket)
    }

    fn get(&mut self, bucket: u32) -> Option<Arc<Thumbnail>> {
        let thumb = self.map.get(&bucket).cloned()?;
        if let Some(i) = self.order.iter().position(|b| *b == bucket) {
            self.order.remove(i);
            self.order.push_back(bucket);
        }
        Some(thumb)
    }

    fn insert(&mut self, bucket: u32, thumb: Arc<Thumbnail>) {
        if self.map.insert(bucket, thumb).is_none() {
            self.order.push_back(bucket);
        }
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

struct Inner {
    generation: u64,
    source: Option<Arc<Source>>,
    duration: f64,
    interval: f64,
    last_bucket: u32,
    want: Option<u32>,
    hovering: bool,
    prefetch: u32,
    cache: Cache,
    failed: HashSet<u32>,
    failures_in_row: u32,
    disabled: bool,
    shutdown: bool,
}

impl Inner {
    fn needs(&self, bucket: u32) -> bool {
        bucket <= self.last_bucket && !self.cache.contains(bucket) && !self.failed.contains(&bucket)
    }

    /// The next frame to grab: the one under the pointer, then (while the
    /// pointer stays on the bar) its neighbours, nearest first.
    fn next_job(&self) -> Option<u32> {
        if self.shutdown || self.disabled || self.source.is_none() || self.interval <= 0.0 {
            return None;
        }
        let want = self.want?;
        if self.needs(want) {
            return Some(want);
        }
        if !self.hovering {
            return None;
        }
        (1..=self.prefetch).flat_map(|d| [want.checked_add(d), want.checked_sub(d)]).flatten().find(|b| self.needs(*b))
    }

    fn reset(&mut self, source: Option<Source>) {
        self.generation += 1;
        self.source = source.map(Arc::new);
        self.duration = 0.0;
        self.interval = 0.0;
        self.last_bucket = 0;
        self.want = None;
        self.hovering = false;
        self.cache.clear();
        self.failed.clear();
        self.failures_in_row = 0;
        self.disabled = false;
    }
}

struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// What the scrub bar should show for a pointer position.
pub struct Preview {
    /// The frame for `bucket`, or failing that the nearest cached one.
    pub image: Option<Arc<Thumbnail>>,
    pub exact: bool,
}

pub type Notify = fn(generation: u64, bucket: u32);

pub struct Thumbnailer {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    width: u32,
    efficient: bool,
    notify: Notify,
}

impl Thumbnailer {
    /// `notify` runs on the worker thread whenever a frame lands in the cache.
    pub fn new(efficient: bool, notify: Notify) -> Self {
        let width = if efficient { 224 } else { 320 };
        let inner = Inner {
            generation: 0,
            source: None,
            duration: 0.0,
            interval: 0.0,
            last_bucket: 0,
            want: None,
            hovering: false,
            prefetch: 0,
            cache: Cache::new(if efficient { 100 } else { 120 }),
            failed: HashSet::new(),
            failures_in_row: 0,
            disabled: false,
            shutdown: false,
        };
        Thumbnailer {
            shared: Arc::new(Shared { inner: Mutex::new(inner), wake: Condvar::new() }),
            thread: Mutex::new(None),
            width,
            efficient,
            notify,
        }
    }

    /// Forgets the previous file (cancelling any frame in progress) and
    /// remembers how to open the next one. Nothing is decoded until asked.
    pub fn set_source(&self, source: Option<Source>) {
        let mut g = self.shared.lock();
        if g.source.as_deref() == source.as_ref() {
            return;
        }
        g.reset(source);
        self.shared.wake.notify_all();
    }

    pub fn has_source(&self) -> bool {
        let g = self.shared.lock();
        g.source.is_some() && !g.disabled
    }

    pub fn generation(&self) -> u64 {
        self.shared.lock().generation
    }

    /// The pointer is over `time`: returns what to show now and queues the
    /// frame if it is not cached yet. `None` when there is nothing to preview.
    pub fn request(&self, time: f64, duration: f64, low_power: bool) -> Option<Preview> {
        let mut g = self.shared.lock();
        if g.source.is_none() || g.disabled || g.shutdown {
            return None;
        }
        if g.interval <= 0.0 || (duration - g.duration).abs() > 1.0 {
            if duration <= 0.0 || !duration.is_finite() {
                return None;
            }
            if g.interval <= 0.0 {
                let network = g.source.as_ref().is_some_and(|s| s.is_network());
                g.interval = interval_for(duration, network, self.efficient);
            }
            g.duration = duration;
            g.last_bucket = bucket_of(duration - 0.001, g.interval);
        }
        let bucket = bucket_of(time, g.interval).min(g.last_bucket);
        g.want = Some(bucket);
        g.hovering = true;
        g.prefetch = if self.efficient || low_power { 0 } else { PREFETCH };
        let exact = g.cache.get(bucket);
        let image = exact.clone().or_else(|| {
            (1..=NEAREST)
                .flat_map(|d| [bucket.checked_sub(d), bucket.checked_add(d)])
                .flatten()
                .find_map(|b| g.cache.get(b))
        });
        let preview = Preview { image, exact: exact.is_some() };
        let work = g.next_job().is_some();
        drop(g);
        if work {
            self.ensure_thread();
            self.shared.wake.notify_all();
        }
        Some(preview)
    }

    /// The pointer left the bar: finish the frame it asked for, prefetch no more.
    pub fn end_hover(&self) {
        self.shared.lock().hovering = false;
    }

    fn ensure_thread(&self) {
        let mut thread = self.thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if thread.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let (width, notify) = (self.width, self.notify);
        *thread = std::thread::Builder::new()
            .name("vega-thumbnails".into())
            .spawn(move || worker(&shared, width, notify))
            .map_err(|e| eprintln!("vega: thumbnails: {e}"))
            .ok();
    }

    /// Asks the worker to stop and hands back its thread to join.
    pub fn stop(&self) -> Option<JoinHandle<()>> {
        self.shared.lock().shutdown = true;
        self.shared.wake.notify_all();
        self.thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
    }
}

impl Drop for Thumbnailer {
    fn drop(&mut self) {
        if let Some(t) = self.stop() {
            let _ = t.join();
        }
    }
}

fn create_mpv(width: u32) -> Result<Mpv, String> {
    let mpv = Mpv::create().map_err(|e| e.to_string())?;
    let scale = format!("scale=w={width}:h={width}:force_original_aspect_ratio=decrease:force_divisible_by=2");
    let options: &[(&str, &str)] = &[
        ("config", "no"),
        ("terminal", "no"),
        ("load-scripts", "no"),
        ("ytdl", "no"),
        ("osc", "no"),
        ("input-default-bindings", "no"),
        ("idle", "yes"),
        ("pause", "yes"),
        ("keep-open", "always"),
        ("vo", "null"),
        ("ao", "null"),
        ("audio", "no"),
        ("sub", "no"),
        ("audio-display", "no"),
        ("resume-playback", "no"),
        ("save-position-on-quit", "no"),
        ("prefetch-playlist", "no"),
        ("hr-seek", "no"),
        ("hwdec", "auto-copy-safe"),
        ("vd-lavc-threads", "2"),
        ("vd-lavc-fast", "yes"),
        ("vd-lavc-skiploopfilter", "all"),
        ("cache", "no"),
        ("demuxer-max-bytes", "4MiB"),
        ("demuxer-max-back-bytes", "0"),
        ("demuxer-readahead-secs", "0"),
        ("vf", &scale),
    ];
    for (k, v) in options {
        let _ = mpv.set_option(k, v);
    }
    mpv.initialize().map_err(|e| e.to_string())?;
    Ok(mpv)
}

enum Outcome {
    Done(u32, Arc<Thumbnail>),
    Failed(u32),
    /// The file changed or Vega is quitting.
    Cancelled,
    /// The file could not be opened or ended under us.
    Lost,
}

fn worker(shared: &Shared, width: u32, notify: Notify) {
    sys::set_utility_qos();
    let mut mpv: Option<Mpv> = None;
    let mut loaded: Option<u64> = None;
    loop {
        let (generation, source, bucket, interval, duration) = {
            let mut g = shared.lock();
            loop {
                if g.shutdown {
                    return;
                }
                if let (Some(bucket), Some(source)) = (g.next_job(), g.source.clone()) {
                    break (g.generation, source, bucket, g.interval, g.duration);
                }
                // Idle: let go of a file nobody is previewing any more.
                if let (Some(m), Some(gen)) = (&mpv, loaded) {
                    if gen != g.generation {
                        let _ = m.command_async(&["stop"]);
                        loaded = None;
                    }
                }
                let (next, wait) =
                    shared.wake.wait_timeout(g, IDLE_UNLOAD).unwrap_or_else(std::sync::PoisonError::into_inner);
                g = next;
                if wait.timed_out() && g.next_job().is_none() {
                    if let (Some(m), Some(_)) = (&mpv, loaded.take()) {
                        let _ = m.command_async(&["stop"]);
                    }
                }
            }
        };

        if mpv.is_none() {
            match create_mpv(width) {
                Ok(m) => mpv = Some(m),
                Err(e) => {
                    eprintln!("vega: thumbnails: {e}");
                    let mut g = shared.lock();
                    if g.generation == generation {
                        g.disabled = true;
                    }
                    continue;
                }
            }
        }
        let Some(m) = mpv.as_ref() else { continue };
        let load = (loaded != Some(generation)).then_some(&*source);
        let outcome = grab(m, shared, generation, load, bucket, interval, duration);
        let mut g = shared.lock();
        if g.generation != generation {
            continue;
        }
        match outcome {
            Outcome::Done(bucket, thumb) => {
                loaded = Some(generation);
                g.cache.insert(bucket, thumb);
                g.failures_in_row = 0;
                drop(g);
                notify(generation, bucket);
            }
            Outcome::Failed(bucket) => {
                loaded = Some(generation);
                g.failed.insert(bucket);
                g.failures_in_row += 1;
                g.disabled = g.failures_in_row >= MAX_FAILURES;
            }
            Outcome::Cancelled => {}
            Outcome::Lost => {
                loaded = None;
                g.disabled = true;
            }
        }
    }
}

fn drain(mpv: &Mpv) {
    while mpv.wait_event(0.0).is_some() {}
}

fn seek(mpv: &Mpv, time: f64) -> bool {
    mpv.command(&["seek", &format!("{time:.3}"), "absolute+keyframes"]).is_ok()
}

/// Opens `load` if given, seeks to `bucket` and grabs the frame. Follows the
/// pointer: if it moves on to another missing frame while a seek is still
/// pending (slow on streams), the seek is retargeted instead of finished.
fn grab(
    mpv: &Mpv,
    shared: &Shared,
    generation: u64,
    load: Option<&Source>,
    mut bucket: u32,
    interval: f64,
    duration: f64,
) -> Outcome {
    let mut time = bucket_time(bucket, interval, duration);
    let mut previous: Option<f64> = None;
    drain(mpv);
    let network = shared.lock().source.as_ref().is_some_and(|s| s.is_network());
    let timeout = if network { NETWORK_TIMEOUT } else { LOCAL_TIMEOUT };
    let mut file_ready = load.is_none();
    let mut started = load.is_none();
    if let Some(source) = load {
        for name in NETWORK_OPTIONS {
            let value = source.options.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v.as_str());
            let _ = mpv.set_option(name, value);
        }
        let _ = mpv.set_option("start", &format!("{time:.3}"));
        if mpv.command(&["loadfile", &source.url, "replace"]).is_err() {
            return Outcome::Lost;
        }
    } else if !seek(mpv, time) {
        return Outcome::Failed(bucket);
    }
    let mut deadline = Instant::now() + timeout;
    loop {
        match mpv.wait_event(0.05) {
            Some(Event::StartFile) => started = true,
            Some(Event::FileLoaded) => file_ready = true,
            Some(Event::EndFile { reason, .. }) if started => {
                return if reason == EndReason::Error { Outcome::Lost } else { Outcome::Cancelled };
            }
            Some(Event::Shutdown) => return Outcome::Lost,
            Some(Event::PlaybackRestart) if file_ready => {
                // After a retarget, a restart can still belong to the old seek.
                let stale = match (previous, mpv.get_f64("time-pos")) {
                    (Some(old), Some(pos)) => (pos - time).abs() > (pos - old).abs(),
                    _ => false,
                };
                if !stale {
                    break;
                }
            }
            Some(_) => {}
            None => {}
        }
        if Instant::now() > deadline {
            return if file_ready { Outcome::Failed(bucket) } else { Outcome::Lost };
        }
        let g = shared.lock();
        if g.shutdown || g.generation != generation {
            return Outcome::Cancelled;
        }
        if let Some(want) = g.want.filter(|w| *w != bucket && file_ready && g.needs(*w)) {
            drop(g);
            previous = Some(time);
            bucket = want;
            time = bucket_time(bucket, interval, duration);
            drain(mpv);
            if !seek(mpv, time) {
                return Outcome::Failed(bucket);
            }
            deadline = Instant::now() + timeout;
        }
    }
    let Some(raw) = mpv.screenshot_raw() else { return Outcome::Failed(bucket) };
    match CgImage::from_bgr0(raw.width, raw.height, raw.stride, &raw.data) {
        Some(image) => Outcome::Done(bucket, Arc::new(Thumbnail { image, width: raw.width, height: raw.height })),
        None => Outcome::Failed(bucket),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inner() -> Inner {
        Inner {
            generation: 1,
            source: Some(Arc::new(Source { url: "/a.mkv".into(), options: Vec::new() })),
            duration: 100.0,
            interval: 10.0,
            last_bucket: 9,
            want: Some(5),
            hovering: true,
            prefetch: 2,
            cache: Cache::new(4),
            failed: HashSet::new(),
            failures_in_row: 0,
            disabled: false,
            shutdown: false,
        }
    }

    fn thumb() -> Arc<Thumbnail> {
        let image = CgImage::from_bgr0(2, 2, 8, &[0; 16]).expect("image");
        Arc::new(Thumbnail { image, width: 2, height: 2 })
    }

    #[test]
    fn intervals() {
        assert_eq!(interval_for(24.0 * 60.0, false, false), 2.4);
        assert_eq!(interval_for(24.0 * 60.0, true, false), 6.0);
        assert_eq!(interval_for(2.0 * 3600.0, false, false), 12.0);
        assert_eq!(interval_for(2.0 * 3600.0, false, true), 24.0);
        assert_eq!(interval_for(10.0 * 3600.0, false, false), 30.0);
    }

    #[test]
    fn buckets() {
        assert_eq!(bucket_of(0.0, 10.0), 0);
        assert_eq!(bucket_of(19.99, 10.0), 1);
        assert_eq!(bucket_of(-3.0, 10.0), 0);
        assert_eq!(bucket_of(f64::NAN, 10.0), 0);
        assert_eq!(bucket_time(1, 10.0, 100.0), 15.0);
        assert_eq!(bucket_time(9, 10.0, 100.0), 95.0);
        assert_eq!(bucket_time(9, 12.0, 100.0), 99.0);
    }

    #[test]
    fn network_detection() {
        assert!(is_network("https://cdn.example/x/index.m3u8"));
        assert!(is_network("edl://%20%https://a"));
        assert!(!is_network("file:///Users/me/a.mkv"));
        assert!(!is_network("/Users/me/a.mkv"));
    }

    #[test]
    fn jobs_start_under_the_pointer_then_spread_out() {
        let mut i = inner();
        assert_eq!(i.next_job(), Some(5));
        i.cache.insert(5, thumb());
        assert_eq!(i.next_job(), Some(6));
        i.failed.insert(6);
        assert_eq!(i.next_job(), Some(4));
        i.cache.insert(4, thumb());
        assert_eq!(i.next_job(), Some(7));
        i.hovering = false;
        assert_eq!(i.next_job(), None);
    }

    #[test]
    fn jobs_stay_inside_the_file() {
        let mut i = inner();
        i.want = Some(9);
        i.cache.insert(9, thumb());
        assert_eq!(i.next_job(), Some(8));
        i.want = Some(0);
        i.cache.insert(0, thumb());
        assert_eq!(i.next_job(), Some(1));
    }

    #[test]
    fn no_jobs_when_disabled_or_without_prefetch() {
        let mut i = inner();
        i.cache.insert(5, thumb());
        i.prefetch = 0;
        assert_eq!(i.next_job(), None);
        i.prefetch = 2;
        i.disabled = true;
        assert_eq!(i.next_job(), None);
    }

    #[test]
    fn cache_evicts_least_recently_used() {
        let mut c = Cache::new(2);
        c.insert(1, thumb());
        c.insert(2, thumb());
        assert!(c.get(1).is_some());
        c.insert(3, thumb());
        assert!(c.contains(1) && c.contains(3) && !c.contains(2));
    }

    #[test]
    fn new_source_forgets_everything() {
        let mut i = inner();
        i.cache.insert(1, thumb());
        i.failed.insert(2);
        i.disabled = true;
        i.reset(Some(Source { url: "https://b/index.m3u8".into(), options: Vec::new() }));
        assert_eq!(i.generation, 2);
        assert!(!i.cache.contains(1) && i.failed.is_empty() && !i.disabled && i.want.is_none());
        assert_eq!(i.interval, 0.0);
    }

    static LANDED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    fn landed(_generation: u64, _bucket: u32) {
        LANDED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Drives the real worker against `VEGA_THUMB_MEDIA` (a comma-separated
    /// list of files or URLs, each at least five minutes long).
    #[test]
    #[ignore]
    fn grabs_frames_from_real_media() {
        let media = std::env::var("VEGA_THUMB_MEDIA").expect("set VEGA_THUMB_MEDIA");
        let thumbs = Thumbnailer::new(false, landed);
        for url in media.split(',') {
            thumbs.set_source(Some(Source { url: url.to_owned(), options: Vec::new() }));
            for time in [10.0, 150.0, 151.0, 280.0, 40.0] {
                let start = Instant::now();
                let mut preview = thumbs.request(time, 300.0, false).expect("preview");
                while !preview.exact {
                    assert!(start.elapsed() < Duration::from_secs(20), "{url} @ {time}: no frame");
                    std::thread::sleep(Duration::from_millis(5));
                    preview = thumbs.request(time, 300.0, false).expect("preview");
                }
                let image = preview.image.expect("image");
                println!("{url} @ {time}: {}x{} in {:?}", image.width, image.height, start.elapsed());
                assert_eq!((image.width, image.height), (320, 180));
            }
            thumbs.end_hover();
            std::thread::sleep(Duration::from_millis(300));
        }
        assert!(LANDED.load(std::sync::atomic::Ordering::SeqCst) >= 10);
    }
}
