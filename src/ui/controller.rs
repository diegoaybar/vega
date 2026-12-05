use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::io::Write;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, Sel};
use objc2::{msg_send, sel, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSBackingStoreType, NSButton, NSControlSize, NSEvent, NSEventModifierFlags, NSMenu, NSMenuItem,
    NSOpenPanel, NSPasteboard, NSProgressIndicator, NSProgressIndicatorStyle, NSScreen, NSTextAlignment, NSTextField,
    NSView, NSWindow, NSWindowCollectionBehavior, NSWindowOcclusionState, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{NSPoint, NSProcessInfo, NSRect, NSSize, NSString, NSTimer, NSURL};
use objc2_quartz_core::CALayer;

use crate::cli::LaunchOptions;
use crate::config::{discover_plugins, Paths, Quality};
use crate::i18n::{tr, trf, T};
use crate::mpv::{EndReason, Event, Format, Mpv, Value};
use crate::render::VideoRenderer;
use crate::settings::Settings;
use crate::sys::{self, main_async, Color, DisplaySleepGuard};
use crate::thumbs::{self, Thumbnailer};
use crate::ui::bridge::{Bridge, RootView};
use crate::ui::keys;
use crate::ui::menu;
use crate::ui::nowplaying::{NowPlaying, Remote};
use crate::ui::plugins::{self, PluginRequest};
use crate::ui::settings_window::{SettingsTab, SettingsWindow};
use crate::ui::widgets::{
    self, add_text_shadow, glass_panel, icon_button, label, mono_digit_font, rect, set_button_symbol, system_font,
    text_button, DragPhase, Panel, PassView, PreviewLayout, ScrubPreview, SliderKind, SliderView, WEIGHT_BOLD,
    WEIGHT_MEDIUM, WEIGHT_SEMIBOLD,
};
use crate::updater::{self, Release};

#[path = "subtitle_translation.rs"]
mod subtitle_translation;

use subtitle_translation::SubtitleTranslation;

const PROP_PAUSE: u64 = 1;
const PROP_DURATION: u64 = 2;
const PROP_TITLE: u64 = 3;
const PROP_VOLUME: u64 = 4;
const PROP_MUTE: u64 = 5;
const PROP_SPEED: u64 = 6;
const PROP_FULLSCREEN: u64 = 7;
const PROP_ONTOP: u64 = 8;
const PROP_IDLE: u64 = 9;
const PROP_CACHE_PAUSE: u64 = 10;
const PROP_SEEKING: u64 = 11;
const PROP_ANIME: u64 = 12;

const OBSERVED: &[(u64, &str, Format)] = &[
    (PROP_PAUSE, "pause", Format::Flag),
    (PROP_DURATION, "duration", Format::Double),
    (PROP_TITLE, "media-title", Format::String),
    (PROP_VOLUME, "volume", Format::Double),
    (PROP_MUTE, "mute", Format::Flag),
    (PROP_SPEED, "speed", Format::Double),
    (PROP_FULLSCREEN, "fullscreen", Format::Flag),
    (PROP_ONTOP, "ontop", Format::Flag),
    (PROP_IDLE, "idle-active", Format::Flag),
    (PROP_CACHE_PAUSE, "paused-for-cache", Format::Flag),
    (PROP_SEEKING, "seeking", Format::Flag),
    (PROP_ANIME, "user-data/vega/anime", Format::String),
    (subtitle_translation::PROP_SUB_TEXT, "sub-text", Format::String),
    (subtitle_translation::PROP_TRACKS, "track-list/count", Format::Double),
    (subtitle_translation::PROP_SID, "sid", Format::String),
];

const DEFAULT_OPTIONS: &[(&str, &str)] = &[
    ("idle", "yes"),
    ("keep-open", "no"),
    ("terminal", "no"),
    ("osc", "no"),
    ("osd-bar", "no"),
    ("input-default-bindings", "yes"),
    ("hwdec", "auto-safe"),
    ("audio-client-name", "Vega"),
    ("demuxer-max-bytes", "48MiB"),
    ("demuxer-max-back-bytes", "16MiB"),
    ("load-console", "no"),
    ("load-osd-console", "no"),
    ("load-select", "no"),
    ("load-commands", "no"),
    ("load-context-menu", "no"),
    ("load-positioning", "no"),
];

const PRE_INIT_OPTIONS: &[&str] = &[
    "config",
    "config-dir",
    "include",
    "script",
    "scripts",
    "scripts-append",
    "scripts-add",
    "scripts-set",
    "script-opts",
    "script-opts-append",
    "script-opts-add",
    "log-file",
    "msg-level",
    "really-quiet",
    "input-conf",
    "input-default-bindings",
    "input-builtin-bindings",
    "use-filedir-conf",
    "osc",
];

const HIDE_DELAY: f64 = 3.0;
const POLL_INTERVAL: f64 = 0.25;
const MARGIN: f64 = 14.0;
const PILL_H: f64 = 30.0;
const SLOT: f64 = 30.0;

static WAKE_PENDING: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn on_mpv_wakeup(_ctx: *mut c_void) {
    if !WAKE_PENDING.swap(true, Ordering::AcqRel) {
        sys::run_on_main(ptr::null_mut(), drain_on_main);
    }
}

extern "C" fn drain_on_main(_ctx: *mut c_void) {
    WAKE_PENDING.store(false, Ordering::Release);
    crate::ui::with_controller(Controller::drain_events);
}

struct Ui {
    container: Retained<PassView>,
    top_left: Panel,
    top_right: Panel,
    bottom_right: Panel,
    scrub_panel: Panel,
    back_panel: Panel,
    play_panel: Panel,
    forward_panel: Panel,
    play_button: Retained<NSButton>,
    back_button: Retained<NSButton>,
    forward_button: Retained<NSButton>,
    float_button: Retained<NSButton>,
    airplay: Option<Retained<NSView>>,
    volume_button: Retained<NSButton>,
    volume: Retained<SliderView>,
    subs_button: Retained<NSButton>,
    audio_button: Retained<NSButton>,
    speed_button: Retained<NSButton>,
    title: Retained<NSTextField>,
    /// "Episode 3 · Psyche" under the title, when the show is known.
    episode: Retained<NSTextField>,
    elapsed: Retained<NSTextField>,
    remaining: Retained<NSTextField>,
    scrubber: Retained<SliderView>,
    preview: ScrubPreview,
    spinner: Retained<NSProgressIndicator>,
    toast: Panel,
    toast_label: Retained<NSTextField>,
    action: Panel,
    action_button: Retained<NSButton>,
}

struct PluginItem {
    id: String,
    tag: isize,
    command: String,
    view: Option<Retained<NSButton>>,
    menu_item: Option<Retained<NSMenuItem>>,
}

#[derive(Default)]
struct State {
    /// The show the Anime plugin recognized, if any.
    show: Option<ShowInfo>,
    /// The title as shown: the show and episode, or mpv's media title.
    display_title: String,
    paused: bool,
    duration: f64,
    title: String,
    volume: f64,
    muted: bool,
    speed: f64,
    fullscreen: bool,
    ontop: bool,
    buffering: bool,
    cache_paused: bool,
    seeking: bool,
    started: bool,
    loaded_any: bool,
    failures: u32,
    has_media: bool,
    video_size: Option<(i64, i64)>,
    sized_window: bool,
    controls_visible: bool,
    /// The `sub-pos` last handed to mpv (see `effective_sub_pos`).
    applied_sub_pos: u32,
    last_activity: Option<Instant>,
    scrubbing: bool,
    floating: bool,
    saved_frame: Option<NSRect>,
    drag_moved: bool,
    visible_on_screen: bool,
    elapsed_text: String,
    remaining_text: String,
    plugin_items: Vec<PluginItem>,
    next_tag: isize,
    action: Option<ActionKind>,
    hdr_active: bool,
    drawable: (i32, i32),
    view_size: (i64, i64),
    shutting_down: bool,
    /// Chapter start times and titles, for the scrub preview.
    chapters: Vec<(f64, String)>,
    /// The time the scrub preview shows, while it is up.
    preview_time: Option<f64>,
}

#[derive(Debug, Clone)]
enum ActionKind {
    Mpv(String),
    OpenUrl(String),
    DownloadUpdate,
    RestartToUpdate,
    OpenSettings(SettingsTab),
}

#[derive(Default)]
struct UpdateState {
    available: Option<Release>,
    staged: Option<std::path::PathBuf>,
    busy: bool,
}

const SUB_SMALLER: isize = 1;
const SUB_LARGER: isize = 2;
const SUB_DELAY_LESS: isize = 3;
const SUB_DELAY_MORE: isize = 4;
const SUB_DELAY_RESET: isize = 5;
const SUB_LOAD_FILE: isize = 6;
const SUB_TRANSLATE: isize = 7;

pub struct Controller {
    mtm: MainThreadMarker,
    mpv: Arc<Mpv>,
    renderer: RefCell<Option<VideoRenderer>>,
    opts: LaunchOptions,
    paths: Paths,
    bridge: Retained<Bridge>,
    window: Retained<NSWindow>,
    root: Retained<RootView>,
    video_view: Retained<NSView>,
    ui: Ui,
    translation: RefCell<SubtitleTranslation>,
    plugins_menu: Retained<NSMenu>,
    now_playing: Option<NowPlaying>,
    state: RefCell<State>,
    sleep_guard: RefCell<DisplaySleepGuard>,
    auto_quit: Cell<bool>,
    poll_timer: RefCell<Option<Retained<NSTimer>>>,
    hide_timer: RefCell<Option<Retained<NSTimer>>>,
    settings: RefCell<Settings>,
    quality: Quality,
    settings_window: RefCell<Option<SettingsWindow>>,
    update: RefCell<UpdateState>,
    thumbs: Thumbnailer,
}

fn low_power_mode() -> bool {
    unsafe { msg_send![&*NSProcessInfo::processInfo(), isLowPowerModeEnabled] }
}

fn is_pre_init(name: &str) -> bool {
    name.starts_with("load-") || PRE_INIT_OPTIONS.contains(&name)
}

pub fn format_time(seconds: f64) -> String {
    let t = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    let (h, m, s) = (t / 3600, (t / 60) % 60, t % 60);
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

fn configure_mpv(
    mpv: &Mpv,
    opts: &LaunchOptions,
    paths: &Paths,
    settings: &Settings,
    quality: Quality,
) -> Result<(), String> {
    for (k, v) in DEFAULT_OPTIONS {
        let _ = mpv.set_option(k, v);
    }
    for (k, v) in quality.mpv_options() {
        let _ = mpv.set_option(k, v);
    }
    for (k, v) in settings.subtitle_options().into_iter().chain(settings.language_options()) {
        let _ = mpv.set_option(k, &v);
    }
    let _ = mpv.set_option("config-dir", &paths.config_dir.to_string_lossy());
    let _ = mpv.set_option("config", "yes");
    if opts.load_plugins {
        // libmpv rejects the `-append` list suffix, so set the whole list at once
        // (a later --script on the command line still appends to it).
        let dirs: Vec<String> = discover_plugins(&paths.plugins_dir)
            .into_iter()
            .filter(|p| p.enabled)
            .map(|p| p.dir.to_string_lossy().into_owned())
            .collect();
        if !dirs.is_empty() {
            if let Err(e) = mpv.set_option("scripts", &dirs.join(":")) {
                eprintln!("vega: plugins: {e}");
            }
        }
    }
    for (k, v) in opts.mpv_options.iter().filter(|(k, _)| is_pre_init(k)) {
        if let Err(e) = mpv.set_option(k, v) {
            eprintln!("vega: {e}");
        }
    }
    mpv.request_log_messages(if opts.really_quiet { "no" } else { "warn" });
    mpv.initialize().map_err(|e| e.to_string())?;
    mpv.set_option("vo", "libmpv").map_err(|e| e.to_string())?;
    for (k, v) in opts.mpv_options.iter().filter(|(k, _)| !is_pre_init(k)) {
        let result = if k == "profile" { mpv.command(&["apply-profile", v]) } else { mpv.set_option(k, v) };
        if let Err(e) = result {
            eprintln!("vega: {e}");
        }
    }
    for (id, name, format) in OBSERVED {
        mpv.observe(*id, name, *format);
    }
    mpv.set_string("user-data/vega/version", env!("CARGO_PKG_VERSION"));
    if let Ok(exe) = std::env::current_exe() {
        mpv.set_string("user-data/vega/exe", &exe.to_string_lossy());
    }
    mpv.set_string("user-data/vega/cache-dir", &paths.data_dir.join("cache").to_string_lossy());
    Ok(())
}

fn build_window(
    mtm: MainThreadMarker,
    bridge: &Bridge,
) -> (Retained<NSWindow>, Retained<RootView>, Retained<NSView>, Retained<CALayer>) {
    let frame = rect(0.0, 0.0, 960.0, 540.0);
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable
        | NSWindowStyleMask::FullSizeContentView;
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(objc2_app_kit::NSWindowTitleVisibility::Hidden);
    window.setTitle(&NSString::from_str("Vega"));
    window.setBackgroundColor(Some(&objc2_app_kit::NSColor::blackColor()));
    window.setCollectionBehavior(NSWindowCollectionBehavior::FullScreenPrimary | NSWindowCollectionBehavior::Managed);
    window.setContentMinSize(NSSize::new(360.0, 200.0));
    window.setDelegate(Some(bridge.as_window_delegate()));

    let root = RootView::new(mtm, frame);
    root.setWantsLayer(true);
    window.setContentView(Some(&root));

    let video_view = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let layer = CALayer::new();
    widgets::set_layer_color(&layer, &Color::black(1.0));
    layer.setOpaque(true);
    unsafe {
        let gravity = NSString::from_str("resizeAspect");
        let _: () = msg_send![&*layer, setContentsGravity: &*gravity];
    }
    video_view.setLayer(Some(&layer));
    video_view.setWantsLayer(true);
    root.addSubview(&video_view);
    (window, root, video_view, layer)
}

fn add_button(panel: &Panel, button: &NSButton) {
    panel.content.addSubview(button);
}

fn build_ui(mtm: MainThreadMarker, root: &RootView, bridge: &Bridge) -> Ui {
    let target: &AnyObject = bridge;
    let container = PassView::new(mtm);
    root.addSubview(&container);

    let top_left = glass_panel(mtm, PILL_H / 2.0);
    let float_button =
        icon_button(mtm, "pip.enter", 15.0, WEIGHT_MEDIUM, target, sel!(toggleFloat:), tr(T::FloatOnTop));
    add_button(&top_left, &float_button);
    let airplay = AnyClass::get(c"AVRoutePickerView").map(|cls| unsafe {
        let alloc: objc2::rc::Allocated<NSView> = msg_send![cls, alloc];
        let view: Retained<NSView> = msg_send![alloc, initWithFrame: rect(0.0, 0.0, SLOT, SLOT)];
        let _: () = msg_send![&*view, setRoutePickerButtonBordered: false];
        let white = objc2_app_kit::NSColor::whiteColor();
        let _: () = msg_send![&*view, setRoutePickerButtonColor: &*white, forState: 0isize];
        top_left.content.addSubview(&view);
        view
    });

    let top_right = glass_panel(mtm, PILL_H / 2.0);
    let volume = SliderView::new(mtm, SliderKind::Volume);
    let volume_button =
        icon_button(mtm, "speaker.wave.3.fill", 15.0, WEIGHT_MEDIUM, target, sel!(toggleMute:), tr(T::Mute));
    top_right.content.addSubview(&volume);
    add_button(&top_right, &volume_button);

    let bottom_right = glass_panel(mtm, PILL_H / 2.0);
    let subs_button =
        icon_button(mtm, "captions.bubble", 15.0, WEIGHT_MEDIUM, target, sel!(showSubtitleMenu:), tr(T::Subtitles));
    let audio_button = icon_button(mtm, "waveform", 15.0, WEIGHT_MEDIUM, target, sel!(showAudioMenu:), tr(T::Audio));
    let speed_button = icon_button(
        mtm,
        "gauge.with.dots.needle.67percent",
        15.0,
        WEIGHT_MEDIUM,
        target,
        sel!(showSpeedMenu:),
        tr(T::PlaybackSpeed),
    );
    for b in [&subs_button, &audio_button, &speed_button] {
        add_button(&bottom_right, b);
    }

    let scrub_panel = glass_panel(mtm, 14.0);
    let time_font = mono_digit_font(11.0, WEIGHT_SEMIBOLD);
    let elapsed = label(mtm, "00:00", &time_font, 0.72);
    let remaining = label(mtm, "-00:00", &time_font, 0.72);
    remaining.setAlignment(NSTextAlignment::Right);
    let scrubber = SliderView::new(mtm, SliderKind::Seek);
    scrub_panel.content.addSubview(&elapsed);
    scrub_panel.content.addSubview(&scrubber);
    scrub_panel.content.addSubview(&remaining);

    let back_panel = glass_panel(mtm, 25.0);
    let play_panel = glass_panel(mtm, 36.0);
    let forward_panel = glass_panel(mtm, 25.0);
    let back_button = icon_button(mtm, "gobackward.10", 21.0, WEIGHT_SEMIBOLD, target, sel!(skipBack:), tr(T::Back10));
    let play_button = icon_button(mtm, "pause.fill", 30.0, WEIGHT_BOLD, target, sel!(togglePlay:), tr(T::PlayPause));
    let forward_button =
        icon_button(mtm, "goforward.10", 21.0, WEIGHT_SEMIBOLD, target, sel!(skipForward:), tr(T::Forward10));
    add_button(&back_panel, &back_button);
    add_button(&play_panel, &play_button);
    add_button(&forward_panel, &forward_button);

    let title = label(mtm, "", &system_font(22.0, WEIGHT_BOLD), 1.0);
    add_text_shadow(&title);
    let episode = label(mtm, "", &system_font(15.0, WEIGHT_MEDIUM), 0.78);
    add_text_shadow(&episode);
    episode.setHidden(true);

    let spinner = NSProgressIndicator::new(mtm);
    spinner.setStyle(NSProgressIndicatorStyle::Spinning);
    spinner.setControlSize(NSControlSize::Large);
    spinner.setDisplayedWhenStopped(false);

    for p in [&top_left, &top_right, &bottom_right, &scrub_panel, &back_panel, &play_panel, &forward_panel] {
        container.addSubview(&p.outer);
    }
    container.addSubview(&title);
    container.addSubview(&episode);
    let preview = ScrubPreview::new(mtm);
    container.addSubview(&preview.view);
    root.addSubview(&spinner);

    let toast = glass_panel(mtm, PILL_H / 2.0);
    let toast_label = label(mtm, "", &system_font(13.0, WEIGHT_SEMIBOLD), 0.95);
    toast_label.setAlignment(NSTextAlignment::Center);
    toast.content.addSubview(&toast_label);
    toast.outer.setHidden(true);
    root.addSubview(&toast.outer);

    let action = glass_panel(mtm, 18.0);
    let action_button = text_button(mtm, "", target, sel!(runAction:));
    action.content.addSubview(&action_button);
    action.outer.setHidden(true);
    // Inside the controls container, so Skip Intro and similar buttons only
    // appear (and fade) together with the rest of the interface.
    container.addSubview(&action.outer);

    Ui {
        container,
        top_left,
        top_right,
        bottom_right,
        scrub_panel,
        back_panel,
        play_panel,
        forward_panel,
        play_button,
        back_button,
        forward_button,
        float_button,
        airplay,
        volume_button,
        volume,
        subs_button,
        audio_button,
        speed_button,
        title,
        episode,
        elapsed,
        remaining,
        scrubber,
        preview,
        spinner,
        toast,
        toast_label,
        action,
        action_button,
    }
}

impl Controller {
    pub fn new(
        mtm: MainThreadMarker,
        opts: LaunchOptions,
        paths: Paths,
        bridge: Retained<Bridge>,
        plugins_menu: Retained<NSMenu>,
    ) -> Result<Rc<Self>, String> {
        if let Err(e) = paths.ensure_defaults() {
            eprintln!("vega: could not create {}: {e}", paths.config_dir.display());
        }
        let settings = Settings::load(&paths.config_dir);
        let quality = opts.quality.unwrap_or(if low_power_mode() { Quality::Efficient } else { settings.quality });

        let (window, root, video_view, layer) = build_window(mtm, &bridge);
        let ui = build_ui(mtm, &root, &bridge);
        window.center();
        window.makeKeyAndOrderFront(None);
        window.makeFirstResponder(Some(&root));
        unsafe { ui.spinner.startAnimation(None) };
        ui.play_button.setHidden(true);

        let mpv = Arc::new(Mpv::create().map_err(|e| e.to_string())?);
        configure_mpv(&mpv, &opts, &paths, &settings, quality)?;
        let renderer = VideoRenderer::start(Arc::clone(&mpv), layer)?;

        let now_playing = NowPlaying::install();
        let controller = Rc::new(Controller {
            mtm,
            mpv,
            renderer: RefCell::new(Some(renderer)),
            opts,
            paths,
            bridge,
            window,
            root,
            video_view,
            ui,
            translation: RefCell::new(SubtitleTranslation::default()),
            plugins_menu,
            now_playing,
            state: RefCell::new(State {
                volume: 100.0,
                speed: 1.0,
                controls_visible: true,
                applied_sub_pos: settings.sub_position,
                visible_on_screen: true,
                buffering: true,
                ..Default::default()
            }),
            sleep_guard: RefCell::new(DisplaySleepGuard::new()),
            auto_quit: Cell::new(false),
            poll_timer: RefCell::new(None),
            hide_timer: RefCell::new(None),
            settings: RefCell::new(settings),
            quality,
            settings_window: RefCell::new(None),
            update: RefCell::new(UpdateState::default()),
            thumbs: Thumbnailer::new(quality == Quality::Efficient, thumbnail_landed),
        });

        controller.populate_plugins_menu();
        unsafe { controller.mpv.set_wakeup_callback(on_mpv_wakeup, ptr::null_mut()) };
        controller.layout();
        if controller.opts.floating {
            controller.toggle_floating();
        }
        Ok(controller)
    }

    fn target(&self) -> &AnyObject {
        &self.bridge
    }

    pub fn command(&self, args: &[&str]) {
        if let Err(e) = self.mpv.command_async(args) {
            eprintln!("vega: {e}");
        }
    }

    pub fn load_files(&self, files: &[String], append: bool) {
        for (i, file) in files.iter().enumerate() {
            let mode = if i == 0 && !append { "replace" } else { "append-play" };
            self.command(&["loadfile", file, mode]);
        }
        if !files.is_empty() {
            self.state.borrow_mut().has_media = true;
            self.set_buffering(true);
            self.update_media_chrome();
        }
        self.drain_events();
    }

    pub fn set_auto_quit(&self, enabled: bool) {
        self.auto_quit.set(enabled && !self.opts.keep_running);
    }

    pub fn show_empty_state(&self) {
        self.set_buffering(false);
        self.ui.title.setStringValue(&NSString::from_str(tr(T::DropHint)));
        self.update_media_chrome();
    }

    fn update_media_chrome(&self) {
        let has_media = self.state.borrow().has_media;
        for p in [
            &self.ui.scrub_panel,
            &self.ui.back_panel,
            &self.ui.play_panel,
            &self.ui.forward_panel,
            &self.ui.bottom_right,
        ] {
            p.outer.setHidden(!has_media);
        }
        self.apply_sub_lift();
    }

    pub fn drain_events(&self) {
        if self.state.borrow().shutting_down {
            return;
        }
        while let Some(event) = self.mpv.next_event() {
            self.handle_event(event);
            if self.state.borrow().shutting_down {
                return;
            }
        }
    }

    fn handle_event(&self, event: Event) {
        match event {
            Event::Shutdown => self.quit(),
            Event::Log { level, prefix, text } => {
                if !self.opts.really_quiet {
                    eprint!("[{prefix}] {level}: {text}");
                }
            }
            Event::StartFile => {
                self.state.borrow_mut().started = true;
                self.set_buffering(true);
                self.thumbs.set_source(None);
                self.hide_preview();
            }
            Event::FileLoaded => self.file_loaded(),
            Event::EndFile { reason: EndReason::Error, error } => {
                self.state.borrow_mut().failures += 1;
                self.show_toast(&format!("{} ({error})", tr(T::PlaybackFailed)), 4.0);
            }
            Event::EndFile { .. } => {}
            Event::VideoReconfig => self.video_reconfig(),
            Event::Seek => self.flash_controls(),
            Event::PlaybackRestart => {
                let waiting = self.state.borrow().cache_paused;
                self.set_buffering(waiting);
                self.refresh_time();
                self.update_now_playing();
            }
            Event::ClientMessage(args) => {
                if let Some(req) = plugins::parse(&args) {
                    self.plugin_request(req);
                }
            }
            Event::Property { id, value } => self.property_changed(id, value),
            Event::Other => {}
        }
    }

    fn file_loaded(&self) {
        {
            let mut s = self.state.borrow_mut();
            s.loaded_any = true;
            s.has_media = true;
        }
        self.update_media_chrome();
        self.add_external_tracks();
        self.thumbs.set_source(self.thumbnail_source());
        self.load_chapters();
        if let Some(msg) = &self.opts.term_playing_msg {
            let text = self.mpv.expand_text(msg).unwrap_or_else(|| msg.clone());
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{text}");
            let _ = out.flush();
        }
        self.refresh_time();
        self.update_now_playing();
    }

    fn add_external_tracks(&self) {
        for (i, sub) in self.opts.sub_files.iter().enumerate() {
            self.command(&["sub-add", sub, if i == 0 { "select" } else { "auto" }]);
        }
        for (i, audio) in self.opts.audio_files.iter().enumerate() {
            self.command(&["audio-add", audio, if i == 0 { "select" } else { "auto" }]);
        }
    }

    fn property_changed(&self, id: u64, value: Value) {
        if self.translation_property(id, &value) {
            return;
        }
        match id {
            PROP_PAUSE => {
                let paused = value.as_bool();
                self.state.borrow_mut().paused = paused;
                let symbol = if paused { "play.fill" } else { "pause.fill" };
                set_button_symbol(&self.ui.play_button, symbol, 30.0, WEIGHT_BOLD);
                self.update_sleep_guard();
                self.update_now_playing();
                if paused {
                    self.show_controls();
                } else {
                    self.touch();
                }
                self.update_poll_timer();
            }
            PROP_DURATION => {
                self.state.borrow_mut().duration = value.as_f64().unwrap_or(0.0);
                self.refresh_time();
            }
            PROP_TITLE => {
                self.state.borrow_mut().title = value.as_str().unwrap_or("").to_owned();
                self.refresh_title();
            }
            PROP_ANIME => {
                self.state.borrow_mut().show = show_info(value.as_str().unwrap_or(""));
                self.refresh_title();
            }
            PROP_VOLUME => {
                self.state.borrow_mut().volume = value.as_f64().unwrap_or(100.0);
                self.update_volume_ui();
            }
            PROP_MUTE => {
                self.state.borrow_mut().muted = value.as_bool();
                self.update_volume_ui();
            }
            PROP_SPEED => {
                self.state.borrow_mut().speed = value.as_f64().unwrap_or(1.0);
                self.update_now_playing();
            }
            PROP_FULLSCREEN => {
                let want = value.as_bool();
                if want != self.window_is_fullscreen() {
                    if want && self.state.borrow().floating {
                        self.toggle_floating();
                    }
                    self.window.toggleFullScreen(None);
                }
            }
            PROP_ONTOP => {
                let on = value.as_bool();
                let floating = {
                    let mut s = self.state.borrow_mut();
                    s.ontop = on;
                    s.floating
                };
                if !floating {
                    self.window.setLevel(if on { 3 } else { 0 });
                }
            }
            PROP_IDLE => {
                let started = self.state.borrow().started;
                if value.as_bool() && started && self.auto_quit.get() {
                    self.quit();
                } else if value.as_bool() && started {
                    self.set_buffering(false);
                }
                if value.as_bool() {
                    self.thumbs.set_source(None);
                    self.hide_preview();
                }
            }
            PROP_CACHE_PAUSE => {
                let waiting = value.as_bool();
                self.state.borrow_mut().cache_paused = waiting;
                self.set_buffering(waiting);
            }
            PROP_SEEKING => self.state.borrow_mut().seeking = value.as_bool(),
            _ => {}
        }
    }

    fn quit(&self) {
        objc2_app_kit::NSApplication::sharedApplication(self.mtm).terminate(None);
    }

    fn window_is_fullscreen(&self) -> bool {
        self.window.styleMask().contains(NSWindowStyleMask::FullScreen)
    }

    fn set_buffering(&self, on: bool) {
        let changed = {
            let mut s = self.state.borrow_mut();
            let changed = s.buffering != on;
            s.buffering = on;
            changed
        };
        if !changed {
            return;
        }
        if on {
            self.ui.play_button.setHidden(true);
            unsafe { self.ui.spinner.startAnimation(None) };
        } else {
            unsafe { self.ui.spinner.stopAnimation(None) };
            self.ui.play_button.setHidden(false);
        }
    }

    fn update_sleep_guard(&self) {
        let active = {
            let s = self.state.borrow();
            !s.paused && s.video_size.is_some()
        };
        self.sleep_guard.borrow_mut().set_active(active);
    }

    /// Shows "Serial Experiments Lain" with "Episode 3 · Psyche" under it
    /// when the Anime plugin knows the show; else mpv's media title.
    fn refresh_title(&self) {
        let (main, line) = {
            let s = self.state.borrow();
            match &s.show {
                Some(show) => (show.title.clone(), show.line()),
                None if s.title.is_empty() => ("Vega".to_owned(), None),
                None => (s.title.clone(), None),
            }
        };
        self.ui.title.setStringValue(&NSString::from_str(&main));
        self.ui.episode.setStringValue(&NSString::from_str(line.as_deref().unwrap_or("")));
        let previewing = self.state.borrow().preview_time.is_some();
        self.ui.episode.setHidden(line.is_none() || previewing);
        let full = match &line {
            Some(l) => format!("{main} — {l}"),
            None => main,
        };
        self.window.setTitle(&NSString::from_str(&full));
        self.state.borrow_mut().display_title = full;
        self.layout();
        self.update_now_playing();
    }

    fn update_now_playing(&self) {
        let Some(np) = &self.now_playing else { return };
        let (title, duration, speed, paused, loaded) = {
            let s = self.state.borrow();
            let title = if s.display_title.is_empty() { s.title.clone() } else { s.display_title.clone() };
            (title, s.duration, s.speed, s.paused, s.loaded_any)
        };
        if !loaded {
            return;
        }
        let position = self.mpv.get_f64("time-pos").unwrap_or(0.0);
        np.update(&title, duration, position, speed, !paused);
    }

    fn update_volume_ui(&self) {
        let (volume, muted) = {
            let s = self.state.borrow();
            (s.volume, s.muted)
        };
        if !self.ui.volume.is_dragging() {
            self.ui.volume.set_value(volume / 100.0);
        }
        let symbol = match (muted, volume) {
            (true, _) => "speaker.slash.fill",
            (_, v) if v <= 0.0 => "speaker.fill",
            (_, v) if v < 34.0 => "speaker.wave.1.fill",
            (_, v) if v < 67.0 => "speaker.wave.2.fill",
            _ => "speaker.wave.3.fill",
        };
        set_button_symbol(&self.ui.volume_button, symbol, 15.0, WEIGHT_MEDIUM);
    }

    fn video_reconfig(&self) {
        let (Some(w), Some(h)) = (self.mpv.get_i64("dwidth"), self.mpv.get_i64("dheight")) else {
            self.state.borrow_mut().video_size = None;
            self.update_sleep_guard();
            return;
        };
        if w <= 0 || h <= 0 {
            return;
        }
        let (first, changed) = {
            let mut s = self.state.borrow_mut();
            let changed = s.video_size != Some((w, h));
            s.video_size = Some((w, h));
            let first = !s.sized_window;
            s.sized_window = true;
            (first, changed)
        };
        self.update_sleep_guard();
        self.update_hdr();
        if !changed {
            return;
        }
        self.layout();
        self.window.setContentAspectRatio(NSSize::new(w as f64, h as f64));
        let (fullscreen, floating) = {
            let s = self.state.borrow();
            (self.window_is_fullscreen(), s.floating)
        };
        if fullscreen || floating {
            return;
        }
        self.fit_window(w as f64, h as f64, first);
    }

    fn fit_window(&self, w: f64, h: f64, center: bool) {
        let screen = self.window.screen().or_else(|| NSScreen::mainScreen(self.mtm));
        let Some(screen) = screen else { return };
        let visible = screen.visibleFrame();
        let (max_w, max_h) = (visible.size.width * 0.72, visible.size.height * 0.72);
        let scale = (max_w / w).min(max_h / h);
        let size = NSSize::new((w * scale).round(), (h * scale).round());
        let current = self.window.frame();
        let origin = if center {
            NSPoint::new(
                visible.origin.x + (visible.size.width - size.width) / 2.0,
                visible.origin.y + (visible.size.height - size.height) / 2.0,
            )
        } else {
            NSPoint::new(
                current.origin.x + (current.size.width - size.width) / 2.0,
                current.origin.y + (current.size.height - size.height) / 2.0,
            )
        };
        let content = NSRect::new(origin, size);
        let frame = self.window.frameRectForContentRect(content);
        self.window.setFrame_display_animate(frame, true, !center);
    }

    pub fn layout(&self) {
        let b = self.root.bounds();
        let (w, h) = (b.size.width, b.size.height);
        self.video_view.setFrame(b);
        self.ui.container.setFrame(b);

        let scale = self.window.backingScaleFactor();
        let video = self.state.borrow().video_size;
        let drawable = drawable_size(w * scale, h * scale, video, self.quality.renders_at_source_resolution());
        let changed = {
            let mut s = self.state.borrow_mut();
            let changed = s.drawable != drawable;
            s.drawable = drawable;
            changed
        };
        if changed {
            if let Some(r) = self.renderer.borrow().as_ref() {
                r.resize(drawable.0, drawable.1);
            }
        }

        let fullscreen = self.window_is_fullscreen();
        let top = if fullscreen { MARGIN + 4.0 } else { 34.0 };
        let ui = &self.ui;

        let mut top_items: Vec<&NSView> = vec![&ui.float_button];
        if let Some(a) = &ui.airplay {
            top_items.push(a);
        }
        let tl_w = 8.0 + SLOT * top_items.len() as f64;
        ui.top_left.set_frame(rect(MARGIN, top, tl_w, PILL_H));
        for (i, v) in top_items.iter().enumerate() {
            v.setFrame(rect(4.0 + SLOT * i as f64, 0.0, SLOT, SLOT));
        }

        let tr_w = 168.0;
        ui.top_right.set_frame(rect(w - MARGIN - tr_w, top, tr_w, PILL_H));
        ui.volume.setFrame(rect(8.0, 5.0, tr_w - 50.0, 20.0));
        ui.volume_button.setFrame(rect(tr_w - 38.0, 0.0, SLOT, SLOT));

        let scrub_h = 28.0;
        let scrub_y = h - MARGIN - scrub_h - 4.0;
        let scrub_w = w - MARGIN * 2.0;
        ui.scrub_panel.set_frame(rect(MARGIN, scrub_y, scrub_w, scrub_h));
        let label_w = 64.0;
        ui.elapsed.setFrame(rect(12.0, 6.0, label_w, 16.0));
        ui.remaining.setFrame(rect(scrub_w - 12.0 - label_w, 6.0, label_w, 16.0));
        ui.scrubber.setFrame(rect(12.0 + label_w - 8.0, 4.0, scrub_w - 2.0 * (12.0 + label_w) + 16.0, 20.0));

        let plugin_buttons: Vec<Retained<NSButton>> =
            self.state.borrow().plugin_items.iter().filter_map(|p| p.view.clone()).collect();
        let mut br_items: Vec<&NSButton> = plugin_buttons.iter().map(|b| &**b).collect();
        br_items.extend([&*ui.subs_button, &*ui.audio_button, &*ui.speed_button]);
        let br_w = 8.0 + SLOT * br_items.len() as f64;
        let br_y = scrub_y - 10.0 - PILL_H;
        ui.bottom_right.set_frame(rect(w - MARGIN - br_w, br_y, br_w, PILL_H));
        for (i, v) in br_items.iter().enumerate() {
            v.setFrame(rect(4.0 + SLOT * i as f64, 0.0, SLOT, SLOT));
        }

        let title_w = w - MARGIN * 2.0 - br_w - 24.0;
        if ui.episode.isHidden() {
            ui.title.setFrame(rect(MARGIN + 2.0, br_y - 2.0, title_w, 32.0));
        } else {
            ui.title.setFrame(rect(MARGIN + 2.0, br_y - 24.0, title_w, 32.0));
            ui.episode.setFrame(rect(MARGIN + 2.0, br_y + 10.0, title_w, 22.0));
        }

        let (cx, cy) = ((w / 2.0).round(), (h / 2.0).round());
        let gap = 112.0;
        ui.play_panel.set_frame(rect(cx - 36.0, cy - 36.0, 72.0, 72.0));
        ui.play_button.setFrame(rect(0.0, 0.0, 72.0, 72.0));
        ui.back_panel.set_frame(rect(cx - gap - 25.0, cy - 25.0, 50.0, 50.0));
        ui.back_button.setFrame(rect(0.0, 0.0, 50.0, 50.0));
        ui.forward_panel.set_frame(rect(cx + gap - 25.0, cy - 25.0, 50.0, 50.0));
        ui.forward_button.setFrame(rect(0.0, 0.0, 50.0, 50.0));
        ui.spinner.setFrame(rect(cx - 16.0, cy - 16.0, 32.0, 32.0));

        if !ui.toast.outer.isHidden() {
            ui.toast_label.sizeToFit();
            let lw = ui.toast_label.frame().size.width.min(w - 80.0);
            let tw = lw + 32.0;
            ui.toast.set_frame(rect(cx - tw / 2.0, top, tw, PILL_H));
            ui.toast_label.setFrame(rect(16.0, 6.0, lw, 18.0));
        }
        if !ui.action.outer.isHidden() {
            ui.action_button.sizeToFit();
            let bw = ui.action_button.frame().size.width + 36.0;
            ui.action.set_frame(rect(w - MARGIN - bw, br_y - 14.0 - 38.0, bw, 38.0));
            ui.action_button.setFrame(rect(0.0, 0.0, bw, 38.0));
        }
        let resized = {
            let mut s = self.state.borrow_mut();
            let size = (w.round() as i64, h.round() as i64);
            std::mem::replace(&mut s.view_size, size) != size
        };
        if resized {
            self.relayout_overlay();
        }
        self.apply_sub_lift();
    }

    fn touch(&self) {
        self.state.borrow_mut().last_activity = Some(Instant::now());
        self.schedule_hide(HIDE_DELAY);
    }

    pub fn pointer_activity(&self) {
        let visible = self.state.borrow().controls_visible;
        if !visible {
            self.show_controls();
        }
        self.touch();
    }

    pub fn pointer_moved(&self, event: &NSEvent) {
        if self.pointer_inside(event.locationInWindow()) {
            self.pointer_activity();
        }
        self.hover_scrubber(event.locationInWindow());
    }

    fn pointer_inside(&self, window_point: NSPoint) -> bool {
        let p = self.root.convertPoint_fromView(window_point, None);
        let b = self.root.bounds();
        p.x >= 0.0 && p.y >= 0.0 && p.x <= b.size.width && p.y <= b.size.height
    }

    pub fn pointer_exited(&self) {
        let (has_media, scrubbing) = {
            let s = self.state.borrow();
            (s.has_media, s.scrubbing)
        };
        if !scrubbing {
            self.hide_preview();
        }
        if has_media && !scrubbing && !self.ui.volume.is_dragging() {
            self.hide_controls(false);
        }
    }

    fn flash_controls(&self) {
        let (has_media, visible) = {
            let s = self.state.borrow();
            (s.has_media, s.controls_visible)
        };
        if has_media {
            if !visible {
                self.reveal_controls(false);
            }
            self.touch();
            self.refresh_time();
        }
    }

    fn schedule_hide(&self, after: f64) {
        if self.hide_timer.borrow().is_some() {
            return;
        }
        let timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                after,
                self.target(),
                sel!(hideTick:),
                None,
                false,
            )
        };
        timer.setTolerance(0.15);
        *self.hide_timer.borrow_mut() = Some(timer);
    }

    pub fn hide_tick(&self) {
        self.hide_timer.borrow_mut().take();
        let (visible, paused, scrubbing, last, has_media) = {
            let s = self.state.borrow();
            (s.controls_visible, s.paused, s.scrubbing, s.last_activity, s.has_media)
        };
        if !visible || paused || !has_media {
            return;
        }
        let idle_for = last.map_or(HIDE_DELAY, |t| t.elapsed().as_secs_f64());
        if scrubbing || self.pointer_over_chrome() || self.ui.volume.is_dragging() {
            self.schedule_hide(HIDE_DELAY);
        } else if idle_for + 0.05 < HIDE_DELAY {
            self.schedule_hide(HIDE_DELAY - idle_for);
        } else {
            self.hide_controls(true);
        }
    }

    fn pointer_over_chrome(&self) -> bool {
        let p = self.window.mouseLocationOutsideOfEventStream();
        let p = self.root.convertPoint_fromView(p, None);
        let ui = &self.ui;
        [
            &ui.top_left,
            &ui.top_right,
            &ui.bottom_right,
            &ui.scrub_panel,
            &ui.back_panel,
            &ui.play_panel,
            &ui.forward_panel,
            &ui.action,
        ]
        .iter()
        .any(|panel| panel.contains(p))
    }

    fn titlebar_view(&self) -> Option<Retained<NSView>> {
        let close = self.window.standardWindowButton(objc2_app_kit::NSWindowButton::CloseButton)?;
        unsafe { close.superview() }
    }

    pub fn show_controls(&self) {
        self.reveal_controls(true);
    }

    fn reveal_controls(&self, fade: bool) {
        let was_visible = {
            let mut s = self.state.borrow_mut();
            let was = s.controls_visible;
            s.controls_visible = true;
            was
        };
        unsafe {
            let _: () = msg_send![NSObject::class(), cancelPreviousPerformRequestsWithTarget: self.target(), selector: sel!(finishHide:), object: Option::<&AnyObject>::None];
        }
        if !was_visible {
            self.ui.container.setHidden(false);
            let titlebar = self.titlebar_view();
            if fade {
                animate_alpha(&self.ui.container, 1.0);
                if let Some(tb) = &titlebar {
                    animate_alpha(tb, 1.0);
                }
            } else {
                self.ui.container.setAlphaValue(1.0);
                if let Some(tb) = &titlebar {
                    tb.setAlphaValue(1.0);
                }
            }
            self.refresh_time();
            self.mpv.set_string("user-data/vega/controls-visible", "yes");
            self.apply_sub_lift();
        }
        self.update_poll_timer();
    }

    fn hide_controls(&self, fade: bool) {
        {
            let mut s = self.state.borrow_mut();
            if !s.controls_visible {
                return;
            }
            s.controls_visible = false;
        }
        self.hide_preview();
        let titlebar = self.titlebar_view();
        if fade {
            animate_alpha(&self.ui.container, 0.0);
            if let Some(tb) = &titlebar {
                animate_alpha(tb, 0.0);
            }
            objc2_app_kit::NSCursor::setHiddenUntilMouseMoves(true);
            unsafe {
                let _: () = msg_send![self.target(), performSelector: sel!(finishHide:), withObject: Option::<&AnyObject>::None, afterDelay: 0.3f64];
            }
        } else {
            self.ui.container.setAlphaValue(0.0);
            self.ui.container.setHidden(true);
            if let Some(tb) = &titlebar {
                tb.setAlphaValue(0.0);
            }
        }
        self.mpv.set_string("user-data/vega/controls-visible", "no");
        self.apply_sub_lift();
        self.update_poll_timer();
    }

    /// Where subtitles should sit right now (mpv `sub-pos`, 0-100). While the
    /// controls are up, subtitles move above the title and scrub bar instead of
    /// drawing underneath them; they drop back when the controls fade out.
    fn effective_sub_pos(&self) -> u32 {
        let user = self.settings.borrow().sub_position;
        let visible = {
            let s = self.state.borrow();
            s.controls_visible && s.has_media
        };
        let h = self.root.bounds().size.height;
        if !visible || h <= 0.0 {
            return user;
        }
        let ui = &self.ui;
        let mut top = ui.bottom_right.outer.frame().origin.y;
        if !ui.title.isHidden() && !ui.title.stringValue().to_string().trim().is_empty() {
            top = top.min(ui.title.frame().origin.y);
        }
        // Share of the window covered by the bottom controls, plus breathing
        // room, minus the margin subtitles already keep from the bottom edge.
        let covered = (h - top + 10.0) / h * 100.0;
        let baseline = 34.0 / 720.0 * 100.0;
        let lifted = (100.0 - covered + baseline).floor().clamp(50.0, 100.0) as u32;
        user.min(lifted)
    }

    fn apply_sub_lift(&self) {
        let pos = self.effective_sub_pos();
        let changed = {
            let mut s = self.state.borrow_mut();
            std::mem::replace(&mut s.applied_sub_pos, pos) != pos
        };
        if changed {
            self.mpv.set_string("sub-pos", &pos.to_string());
            self.relayout_overlay();
        }
    }

    pub fn finish_hide(&self) {
        if !self.state.borrow().controls_visible {
            self.ui.container.setHidden(true);
        }
    }

    fn update_poll_timer(&self) {
        let want = {
            let s = self.state.borrow();
            s.controls_visible && !s.paused && s.visible_on_screen && s.has_media
        };
        let running = self.poll_timer.borrow().is_some();
        if want && !running {
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                    POLL_INTERVAL,
                    self.target(),
                    sel!(pollTick:),
                    None,
                    true,
                )
            };
            timer.setTolerance(0.1);
            *self.poll_timer.borrow_mut() = Some(timer);
        } else if !want && running {
            if let Some(t) = self.poll_timer.borrow_mut().take() {
                t.invalidate();
            }
        }
    }

    pub fn refresh_time(&self) {
        let (duration, scrubbing, visible) = {
            let s = self.state.borrow();
            (s.duration, s.scrubbing, s.controls_visible)
        };
        if !visible || scrubbing {
            return;
        }
        let position = self.mpv.get_f64("time-pos").unwrap_or(0.0);
        self.set_time_labels(position, duration);
        if duration > 0.0 {
            self.ui.scrubber.set_value(position / duration);
            if let Some(cache) = self.mpv.get_f64("demuxer-cache-time") {
                self.ui.scrubber.set_buffered(cache / duration);
            }
        }
    }

    fn set_time_labels(&self, position: f64, duration: f64) {
        let elapsed = format_time(position);
        let remaining = if duration > 0.0 { format!("-{}", format_time(duration - position)) } else { "--:--".into() };
        let mut s = self.state.borrow_mut();
        if s.elapsed_text != elapsed {
            self.ui.elapsed.setStringValue(&NSString::from_str(&elapsed));
            s.elapsed_text = elapsed;
        }
        if s.remaining_text != remaining {
            self.ui.remaining.setStringValue(&NSString::from_str(&remaining));
            s.remaining_text = remaining;
        }
    }

    pub fn slider_changed(&self, kind: SliderKind, value: f64, phase: DragPhase) {
        self.touch();
        match kind {
            SliderKind::Seek => {
                let duration = self.state.borrow().duration;
                if duration <= 0.0 {
                    return;
                }
                let target = value * duration;
                let end = phase == DragPhase::End;
                self.state.borrow_mut().scrubbing = !end;
                self.set_time_labels(target, duration);
                // With frame previews, dragging only moves the preview and the
                // player seeks once, on release; streams stay smooth that way.
                let live = !self.thumbs.has_source() || self.state.borrow().video_size.is_none();
                if end || live {
                    let t = format!("{target:.3}");
                    let flags = if end { "absolute+exact" } else { "absolute+keyframes" };
                    self.command(&["seek", &t, flags]);
                }
                if end {
                    let p = self.window.mouseLocationOutsideOfEventStream();
                    self.hover_scrubber(p);
                } else {
                    self.show_preview(target);
                }
            }
            SliderKind::Volume => {
                self.mpv.set_f64("volume", (value * 100.0).round());
                if self.state.borrow().muted {
                    self.mpv.set_bool("mute", false);
                }
            }
        }
    }

    /// How the thumbnail instance can open the current file, or `None` when
    /// it has no moving picture to preview (audio, cover art, still images).
    fn thumbnail_source(&self) -> Option<thumbs::Source> {
        self.mpv.get_string("current-tracks/video/id")?;
        for flag in ["current-tracks/video/albumart", "current-tracks/video/image"] {
            if self.mpv.get_bool(flag) == Some(true) {
                return None;
            }
        }
        let url = self
            .mpv
            .get_string("stream-open-filename")
            .filter(|u| !u.is_empty())
            .or_else(|| self.mpv.get_string("path"))?;
        let options = thumbs::NETWORK_OPTIONS
            .iter()
            .filter_map(|name| self.mpv.get_string(name).filter(|v| !v.is_empty()).map(|v| ((*name).to_owned(), v)))
            .collect();
        Some(thumbs::Source { url, options })
    }

    /// Plugins (skip-intro and the like) can add chapters at any time, so
    /// this runs again whenever the preview comes up.
    fn load_chapters(&self) {
        let count = self.mpv.get_i64("chapter-list/count").unwrap_or(0).clamp(0, 1000);
        let chapters = (0..count)
            .filter_map(|i| {
                let time = self.mpv.get_f64(&format!("chapter-list/{i}/time"))?;
                let title = self.mpv.get_string(&format!("chapter-list/{i}/title")).unwrap_or_default();
                Some((time, title))
            })
            .collect();
        self.state.borrow_mut().chapters = chapters;
    }

    /// Shows or hides the preview for the pointer at `window_point`.
    fn hover_scrubber(&self, window_point: NSPoint) {
        let (visible, has_media, scrubbing, duration) = {
            let s = self.state.borrow();
            (s.controls_visible, s.has_media, s.scrubbing, s.duration)
        };
        if scrubbing {
            return;
        }
        let p = self.root.convertPoint_fromView(window_point, None);
        let on_track = {
            let local = self.ui.scrubber.convertPoint_fromView(window_point, None);
            local.x >= 0.0 && local.x <= self.ui.scrubber.bounds().size.width
        };
        if !visible || !has_media || duration <= 0.0 || !on_track || !self.ui.scrub_panel.contains(p) {
            self.hide_preview();
            return;
        }
        self.show_preview(self.ui.scrubber.value_at(window_point) * duration);
    }

    fn show_preview(&self, time: f64) {
        let (duration, video, first) = {
            let mut s = self.state.borrow_mut();
            let first = s.preview_time.replace(time).is_none();
            (s.duration, s.video_size, first)
        };
        if duration <= 0.0 {
            return;
        }
        if first {
            self.load_chapters();
        }
        {
            let s = self.state.borrow();
            self.ui.preview.set_text(&format_time(time), chapter_at(&s.chapters, time));
        }
        let preview = video.and_then(|_| self.thumbs.request(time, duration, low_power_mode()));
        let b = self.root.bounds();
        let frame = preview.as_ref().map(|p| {
            let aspect = match (&p.image, video) {
                (Some(img), _) => img.width as f64 / img.height as f64,
                (None, Some((w, h))) if h > 0 => w as f64 / h as f64,
                _ => 16.0 / 9.0,
            };
            preview_frame_size((b.size.width * 0.18).clamp(150.0, 220.0), aspect)
        });
        if let Some(p) = &preview {
            let image = p.image.as_ref().map_or(ptr::null(), |t| t.image.as_ptr());
            self.ui.preview.set_image(image, p.exact);
        }
        // The card covers the title's spot, as on Apple TV.
        self.ui.title.setHidden(true);
        self.ui.episode.setHidden(true);
        self.ui.preview.layout(&PreviewLayout {
            anchor_x: self.ui.scrubber.x_in(&self.ui.container, time / duration),
            bar_top: self.ui.scrub_panel.outer.frame().origin.y,
            min_x: MARGIN,
            max_x: b.size.width - MARGIN,
            frame,
        });
    }

    fn hide_preview(&self) {
        let was_up = self.state.borrow_mut().preview_time.take().is_some();
        if was_up || self.ui.preview.is_visible() {
            self.ui.preview.hide();
            self.thumbs.end_hover();
            self.ui.title.setHidden(false);
            self.ui.episode.setHidden(self.state.borrow().show.is_none());
        }
    }

    /// A frame landed in the thumbnail cache (posted from its worker thread).
    pub fn thumbnail_ready(&self, generation: u64, _bucket: u32) {
        let time = self.state.borrow().preview_time;
        if let Some(time) = time {
            if generation == self.thumbs.generation() {
                self.show_preview(time);
            }
        }
    }

    pub fn toggle_pause(&self) {
        self.command(&["cycle", "pause"]);
    }

    pub fn seek_relative(&self, seconds: f64) {
        self.command(&["seek", &seconds.to_string(), "relative"]);
    }

    pub fn toggle_mute(&self) {
        self.command(&["cycle", "mute"]);
    }

    pub fn set_speed(&self, speed: f64) {
        self.mpv.set_f64("speed", speed);
    }

    pub fn select_track(&self, property: &str, id: isize) {
        if id <= 0 {
            self.mpv.set_string(property, "no");
        } else {
            self.mpv.set_string(property, &id.to_string());
        }
    }

    pub fn remote(&self, action: Remote) {
        match action {
            Remote::Toggle => self.toggle_pause(),
            Remote::Play => self.mpv.set_bool("pause", false),
            Remote::Pause => self.mpv.set_bool("pause", true),
            Remote::SkipForward => self.seek_relative(10.0),
            Remote::SkipBackward => self.seek_relative(-10.0),
            Remote::Seek(t) => self.command(&["seek", &format!("{t:.3}"), "absolute"]),
            Remote::Next => self.command(&["playlist-next"]),
            Remote::Previous => self.command(&["playlist-prev"]),
        }
    }

    fn popup(&self, menu: &NSMenu, anchor: Option<&NSView>) {
        let Some(anchor) = anchor else { return };
        let r = anchor.convertRect_toView(anchor.bounds(), Some(&self.root));
        let above = r.origin.y > self.root.bounds().size.height / 2.0;
        let y = if above { r.origin.y - 6.0 - menu.size().height } else { r.origin.y + r.size.height + 6.0 };
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(r.origin.x, y), Some(&self.root));
        self.touch();
    }

    fn menu_item(&self, title: &str, action: Sel, tag: isize, checked: bool) -> Retained<NSMenuItem> {
        let item = menu::item(self.mtm, title, Some(action), "", NSEventModifierFlags::empty(), Some(self.target()));
        item.setTag(tag);
        item.setState(if checked { 1 } else { 0 });
        item
    }

    pub fn show_track_menu(&self, kind: &str, anchor: Option<&NSView>) {
        let menu = NSMenu::new(self.mtm);
        menu.setAutoenablesItems(false);
        let action = if kind == "sub" { sel!(selectSubtitle:) } else { sel!(selectAudio:) };
        let count = self.mpv.get_i64("track-list/count").unwrap_or(0);
        let mut any_selected = false;
        let mut items = Vec::new();
        let mut names = Vec::new();
        let mut tracks = Vec::new();
        for i in 0..count {
            let p = |field: &str| format!("track-list/{i}/{field}");
            if self.mpv.get_string(&p("type")).as_deref() != Some(kind) {
                continue;
            }
            let id = self.mpv.get_i64(&p("id")).unwrap_or(0) as isize;
            let selected = self.mpv.get_bool(&p("selected")).unwrap_or(false);
            any_selected |= selected;
            let file = self.mpv.get_string(&p("external-filename")).filter(|f| !f.is_empty());
            let mut lang = self.mpv.get_string(&p("lang")).unwrap_or_default();
            if crate::translate::short_language(&lang).is_empty() {
                lang = match (kind, &file) {
                    ("sub", Some(f)) => self.file_language(f).unwrap_or_default(),
                    ("audio", _) => self.guessed_audio_language().unwrap_or_default(),
                    _ => String::new(),
                };
            }
            let title = self.mpv.get_string(&p("title")).unwrap_or_default();
            names.push(track_name(&lang, &title, file.as_deref(), names.len() + 1));
            tracks.push((id, selected));
        }
        for (i, name) in names.iter().enumerate() {
            // Two tracks in the same language: number them.
            let same = names.iter().filter(|n| *n == name).count();
            let label = if same > 1 {
                let k = names[..=i].iter().filter(|n| *n == name).count();
                format!("{name} {k}")
            } else {
                name.clone()
            };
            let (id, selected) = tracks[i];
            items.push(self.menu_item(&label, action, id, selected));
        }
        if kind == "sub" {
            menu.addItem(&self.menu_item(tr(T::Off), action, 0, !any_selected));
        }
        if items.is_empty() && kind != "sub" {
            let none = self.menu_item(tr(T::NoAudioTracks), action, -1, false);
            none.setEnabled(false);
            menu.addItem(&none);
        }
        for item in &items {
            menu.addItem(item);
        }
        if kind == "sub" {
            self.append_subtitle_tools(&menu);
        }
        self.popup(&menu, anchor);
    }

    /// Streams often leave the audio track's language out. For anime the
    /// Anime plugin knows the show's original language; a dub says so in its
    /// title or address, so this only answers when nothing mentions one.
    fn guessed_audio_language(&self) -> Option<String> {
        let audio_tracks = (0..self.mpv.get_i64("track-list/count").unwrap_or(0))
            .filter(|i| self.mpv.get_string(&format!("track-list/{i}/type")).as_deref() == Some("audio"))
            .count();
        if audio_tracks != 1 {
            return None;
        }
        let names = [self.mpv.get_string("media-title"), self.mpv.get_string("path")];
        if names.iter().flatten().any(|n| n.to_lowercase().contains("dub")) {
            return None;
        }
        let info = user_data_json(&self.mpv.get_string("user-data/vega/anime")?)?;
        info.get("language").and_then(|l| l.as_str()).filter(|l| !l.is_empty()).map(str::to_owned)
    }

    pub fn show_speed_menu(&self, anchor: Option<&NSView>) {
        let menu = NSMenu::new(self.mtm);
        let current = self.state.borrow().speed;
        for speed in [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0] {
            let title = if speed == 1.0 { tr(T::Normal).to_owned() } else { format!("{speed}×") };
            let tag = (speed * 100.0f64).round() as isize;
            menu.addItem(&self.menu_item(&title, sel!(selectSpeed:), tag, (current - speed).abs() < 0.01));
        }
        self.popup(&menu, anchor);
    }

    pub fn toggle_floating(&self) {
        if self.window_is_fullscreen() {
            self.window.toggleFullScreen(None);
            return;
        }
        let (floating, saved, ontop, video) = {
            let s = self.state.borrow();
            (s.floating, s.saved_frame, s.ontop, s.video_size)
        };
        if floating {
            self.window.setLevel(if ontop { 3 } else { 0 });
            self.window.setCollectionBehavior(
                NSWindowCollectionBehavior::FullScreenPrimary | NSWindowCollectionBehavior::Managed,
            );
            if let Some(frame) = saved {
                self.window.setFrame_display_animate(frame, true, true);
            }
            self.state.borrow_mut().floating = false;
            set_button_symbol(&self.ui.float_button, "pip.enter", 15.0, WEIGHT_MEDIUM);
        } else {
            let Some(screen) = self.window.screen().or_else(|| NSScreen::mainScreen(self.mtm)) else { return };
            let visible = screen.visibleFrame();
            let aspect = video.map_or(16.0 / 9.0, |(w, h)| w as f64 / h as f64);
            let width = (visible.size.width * 0.28).clamp(320.0, 560.0);
            let size = NSSize::new(width.round(), (width / aspect).round());
            let origin =
                NSPoint::new(visible.origin.x + visible.size.width - size.width - 20.0, visible.origin.y + 20.0);
            {
                let mut s = self.state.borrow_mut();
                s.saved_frame = Some(self.window.frame());
                s.floating = true;
            }
            self.window.setLevel(3);
            self.window.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
            self.window.setFrame_display_animate(NSRect::new(origin, size), true, true);
            set_button_symbol(&self.ui.float_button, "pip.exit", 15.0, WEIGHT_MEDIUM);
        }
    }

    pub fn key_down(&self, event: &NSEvent) {
        if let Some(name) = keys::mpv_key_name(event) {
            self.command(&["keypress", &name]);
        }
    }

    pub fn mouse_down(&self, event: &NSEvent) {
        self.pointer_activity();
        let clicks = event.clickCount();
        let click_to_pause = self.settings.borrow().click_to_pause && self.state.borrow().has_media;
        if clicks >= 2 {
            self.state.borrow_mut().drag_moved = true;
            if click_to_pause && clicks == 2 {
                self.toggle_pause();
            }
            self.window.toggleFullScreen(None);
        } else {
            self.state.borrow_mut().drag_moved = false;
        }
    }

    pub fn mouse_dragged(&self, event: &NSEvent) {
        let already = self.state.borrow().drag_moved;
        if already || self.window_is_fullscreen() {
            return;
        }
        self.state.borrow_mut().drag_moved = true;
        self.window.performWindowDragWithEvent(event);
    }

    pub fn mouse_up(&self, event: &NSEvent) {
        let moved = self.state.borrow().drag_moved;
        let click_to_pause = self.settings.borrow().click_to_pause && self.state.borrow().has_media;
        if !moved && event.clickCount() == 1 && click_to_pause {
            self.toggle_pause();
        }
    }

    pub fn fullscreen_changed(&self, fullscreen: bool) {
        self.state.borrow_mut().fullscreen = fullscreen;
        self.mpv.set_bool("fullscreen", fullscreen);
        self.layout();
    }

    pub fn occlusion_changed(&self) {
        let visible = self.window.occlusionState().contains(NSWindowOcclusionState::Visible);
        self.state.borrow_mut().visible_on_screen = visible;
        if let Some(r) = self.renderer.borrow().as_ref() {
            r.set_visible(visible);
        }
        self.update_poll_timer();
    }

    pub fn open_panel(&self) {
        let panel = NSOpenPanel::openPanel(self.mtm);
        panel.setAllowsMultipleSelection(true);
        panel.setCanChooseDirectories(false);
        if panel.runModal() != 1 {
            return;
        }
        let files: Vec<String> = panel.URLs().iter().filter_map(|u| u.path().map(|p| p.to_string())).collect();
        self.load_files(&files, false);
    }

    pub fn open_url_dialog(&self) {
        let alert = NSAlert::new(self.mtm);
        alert.setMessageText(&NSString::from_str("Open URL"));
        alert.setInformativeText(&NSString::from_str("Paste a video or stream URL."));
        alert.addButtonWithTitle(&NSString::from_str("Open"));
        alert.addButtonWithTitle(&NSString::from_str("Cancel"));
        let field = NSTextField::initWithFrame(NSTextField::alloc(self.mtm), rect(0.0, 0.0, 380.0, 24.0));
        field.setPlaceholderString(Some(&NSString::from_str("https://")));
        let clip = NSPasteboard::generalPasteboard().stringForType(&NSString::from_str("public.utf8-plain-text"));
        if let Some(clip) = clip.map(|c| c.to_string()) {
            if clip.contains("://") && !clip.contains('\n') {
                field.setStringValue(&NSString::from_str(clip.trim()));
            }
        }
        alert.setAccessoryView(Some(&field));
        alert.window().setInitialFirstResponder(Some(&field));
        if alert.runModal() != 1000 {
            return;
        }
        let url = field.stringValue().to_string();
        let url = url.trim();
        if !url.is_empty() {
            self.load_files(&[url.to_owned()], false);
        }
    }

    pub fn open_plugins_folder(&self) {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&self.paths.plugins_dir.to_string_lossy()));
        NSWorkspace::sharedWorkspace().openURL(&url);
    }

    fn populate_plugins_menu(&self) {
        let plugins = discover_plugins(&self.paths.plugins_dir);
        if plugins.is_empty() {
            let item = menu::item(self.mtm, "No plugins installed", None, "", NSEventModifierFlags::empty(), None);
            item.setEnabled(false);
            self.plugins_menu.addItem(&item);
        }
        for p in plugins {
            let mut title = p.manifest.name.clone();
            if !p.manifest.version.is_empty() {
                title.push(' ');
                title.push_str(&p.manifest.version);
            }
            if !p.enabled || !self.opts.load_plugins {
                title.push_str(" (disabled)");
            }
            let item = menu::item(self.mtm, &title, None, "", NSEventModifierFlags::empty(), None);
            item.setEnabled(false);
            if !p.manifest.description.is_empty() {
                item.setToolTip(Some(&NSString::from_str(&p.manifest.description)));
            }
            self.plugins_menu.addItem(&item);
        }
        self.plugins_menu.addItem(&NSMenuItem::separatorItem(self.mtm));
    }

    fn next_tag(&self) -> isize {
        let mut s = self.state.borrow_mut();
        s.next_tag += 1;
        s.next_tag
    }

    fn remove_plugin_item(&self, id: &str) {
        let removed: Vec<PluginItem> = {
            let mut s = self.state.borrow_mut();
            let (gone, keep): (Vec<_>, Vec<_>) = s.plugin_items.drain(..).partition(|p| p.id == id);
            s.plugin_items = keep;
            gone
        };
        for item in removed {
            if let Some(v) = item.view {
                v.removeFromSuperview();
            }
            if let Some(m) = item.menu_item {
                self.plugins_menu.removeItem(&m);
            }
        }
    }

    fn plugin_request(&self, req: PluginRequest) {
        match req {
            PluginRequest::Toast { text, seconds } => self.show_toast(&text, seconds),
            PluginRequest::ActionShow { label, command, seconds } => {
                self.show_action_button(&label, ActionKind::Mpv(command), seconds);
            }
            PluginRequest::ActionHide => self.hide_action_button(),
            PluginRequest::MenuAdd { id, title, command } => {
                self.remove_plugin_item(&id);
                let tag = self.next_tag();
                let item = menu::item(
                    self.mtm,
                    &title,
                    Some(sel!(pluginAction:)),
                    "",
                    NSEventModifierFlags::empty(),
                    Some(self.target()),
                );
                item.setTag(tag);
                self.plugins_menu.addItem(&item);
                self.state.borrow_mut().plugin_items.push(PluginItem {
                    id,
                    tag,
                    command,
                    view: None,
                    menu_item: Some(item),
                });
            }
            PluginRequest::MenuRemove { id } | PluginRequest::ButtonRemove { id } => {
                self.remove_plugin_item(&id);
                self.layout();
            }
            PluginRequest::ButtonAdd { id, symbol, tooltip, command } => {
                self.remove_plugin_item(&id);
                let tag = self.next_tag();
                let button =
                    icon_button(self.mtm, &symbol, 15.0, WEIGHT_MEDIUM, self.target(), sel!(pluginAction:), &tooltip);
                button.setTag(tag);
                self.ui.bottom_right.content.addSubview(&button);
                self.state.borrow_mut().plugin_items.push(PluginItem {
                    id,
                    tag,
                    command,
                    view: Some(button),
                    menu_item: None,
                });
                self.layout();
            }
            PluginRequest::Settings { tab, extension } => self.show_settings_tab(SettingsTab::parse(&tab, &extension)),
            PluginRequest::Controls { visible } => {
                if visible {
                    self.pointer_activity();
                } else {
                    self.hide_controls(true);
                }
            }
        }
    }

    pub fn run_plugin_action(&self, tag: isize) {
        let command = self.state.borrow().plugin_items.iter().find(|p| p.tag == tag).map(|p| p.command.clone());
        if let Some(cmd) = command {
            if let Err(e) = self.mpv.command_string(&cmd) {
                eprintln!("vega: plugin command failed: {e}");
            }
        }
    }

    pub fn show_toast(&self, text: &str, seconds: f64) {
        self.ui.toast_label.setStringValue(&NSString::from_str(text));
        self.ui.toast.outer.setHidden(false);
        self.layout();
        unsafe {
            let _: () = msg_send![NSObject::class(), cancelPreviousPerformRequestsWithTarget: self.target(), selector: sel!(toastTimeout:), object: Option::<&AnyObject>::None];
            let _: () = msg_send![self.target(), performSelector: sel!(toastTimeout:), withObject: Option::<&AnyObject>::None, afterDelay: seconds.max(0.5)];
        }
    }

    pub fn hide_toast(&self) {
        self.ui.toast.outer.setHidden(true);
    }

    fn show_action_button(&self, label: &str, action: ActionKind, seconds: f64) {
        self.ui.action_button.setTitle(&NSString::from_str(label));
        self.state.borrow_mut().action = Some(action);
        self.ui.action.outer.setHidden(false);
        self.layout();
        unsafe {
            let _: () = msg_send![NSObject::class(), cancelPreviousPerformRequestsWithTarget: self.target(), selector: sel!(actionTimeout:), object: Option::<&AnyObject>::None];
            if seconds > 0.0 {
                let _: () = msg_send![self.target(), performSelector: sel!(actionTimeout:), withObject: Option::<&AnyObject>::None, afterDelay: seconds];
            }
        }
    }

    pub fn hide_action_button(&self) {
        self.state.borrow_mut().action = None;
        self.ui.action.outer.setHidden(true);
    }

    pub fn run_action_button(&self) {
        let action = self.state.borrow_mut().action.take();
        self.hide_action_button();
        match action {
            Some(ActionKind::Mpv(cmd)) => {
                if let Err(e) = self.mpv.command_string(&cmd) {
                    eprintln!("vega: action failed: {e}");
                }
            }
            Some(ActionKind::OpenUrl(url)) => self.open_url(&url),
            Some(ActionKind::DownloadUpdate) => self.download_update(),
            Some(ActionKind::RestartToUpdate) => self.restart_to_update(),
            Some(ActionKind::OpenSettings(tab)) => self.show_settings_tab(tab),
            None => {}
        }
    }

    pub fn shutdown(&self) -> i32 {
        {
            let mut s = self.state.borrow_mut();
            if s.shutting_down {
                return 0;
            }
            s.shutting_down = true;
        }
        self.window.orderOut(None);
        self.mpv.clear_wakeup_callback();
        self.mpv.set_bool("mute", true);
        for timer in [&self.poll_timer, &self.hide_timer] {
            if let Some(t) = timer.borrow_mut().take() {
                t.invalidate();
            }
        }
        self.sleep_guard.borrow_mut().set_active(false);
        if let Some(np) = &self.now_playing {
            np.clear();
        }
        self.install_staged_update(false);

        let renderer = self.renderer.borrow_mut().take();
        let mpv = Arc::clone(&self.mpv);
        let thumbs = self.thumbs.stop();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Some(mut r) = renderer {
                r.stop();
            }
            mpv.terminate();
            if let Some(t) = thumbs {
                let _ = t.join();
            }
            let _ = done_tx.send(());
        });
        if done_rx.recv_timeout(Duration::from_millis(700)).is_err() {
            self.remove_ipc_socket();
        }

        let s = self.state.borrow();
        if s.started && !s.loaded_any && s.failures > 0 {
            2
        } else {
            0
        }
    }

    fn remove_ipc_socket(&self) {
        if let Some((_, path)) = self.opts.mpv_options.iter().find(|(k, _)| k == "input-ipc-server") {
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn screen_changed(&self) {
        self.layout();
        self.update_hdr();
    }

    fn update_hdr(&self) {
        let wanted = self.hdr_colorspace();
        let hdr = wanted.is_some();
        if std::mem::replace(&mut self.state.borrow_mut().hdr_active, hdr) == hdr {
            return;
        }
        set_layer_edr(&self.video_view, hdr);
        if hdr {
            let primaries = self.mpv.get_string("video-params/primaries").unwrap_or_else(|| "bt.2020".into());
            self.mpv.set_string("target-prim", &primaries);
            self.mpv.set_string("target-trc", "pq");
        } else {
            self.mpv.set_string("target-prim", "auto");
            self.mpv.set_string("target-trc", "auto");
        }
        if let Some(r) = self.renderer.borrow().as_ref() {
            r.set_hdr(wanted);
        }
    }

    fn hdr_colorspace(&self) -> Option<String> {
        if !self.settings.borrow().hdr {
            return None;
        }
        let gamma = self.mpv.get_string("video-params/gamma")?;
        let primaries = self.mpv.get_string("video-params/primaries")?;
        if gamma != "pq" && gamma != "hlg" {
            return None;
        }
        let screen = self.window.screen()?;
        let headroom: f64 = unsafe { msg_send![&*screen, maximumPotentialExtendedDynamicRangeColorComponentValue] };
        if headroom <= 1.0 {
            return None;
        }
        match primaries.as_str() {
            "bt.2020" => Some("kCGColorSpaceITUR_2100_PQ".into()),
            "display-p3" => Some("kCGColorSpaceDisplayP3_PQ".into()),
            _ => None,
        }
    }

    fn append_subtitle_tools(&self, menu: &NSMenu) {
        let action = sel!(subtitleAction:);
        let delay = self.mpv.get_f64("sub-delay").unwrap_or(0.0);
        menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        let size_header = self.menu_item(tr(T::TextSize), action, 0, false);
        size_header.setEnabled(false);
        menu.addItem(&size_header);
        menu.addItem(&self.menu_item(&format!("    {}", tr(T::Smaller)), action, SUB_SMALLER, false));
        menu.addItem(&self.menu_item(&format!("    {}", tr(T::Larger)), action, SUB_LARGER, false));
        menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        let delay_header = self.menu_item(&trf(T::SubtitleDelay, &format!("{delay:+.1} s")), action, 0, false);
        delay_header.setEnabled(false);
        menu.addItem(&delay_header);
        menu.addItem(&self.menu_item("    −0.1 s", action, SUB_DELAY_LESS, false));
        menu.addItem(&self.menu_item("    +0.1 s", action, SUB_DELAY_MORE, false));
        menu.addItem(&self.menu_item(&format!("    {}", tr(T::ResetDelay)), action, SUB_DELAY_RESET, false));
        menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        menu.addItem(&self.menu_item(tr(T::LoadSubtitle), action, SUB_LOAD_FILE, false));
        menu.addItem(&NSMenuItem::separatorItem(self.mtm));
        let translating = self.settings.borrow().translate != crate::settings::TranslateMode::Off;
        menu.addItem(&self.menu_item(tr(T::TranslateSubtitles), action, SUB_TRANSLATE, translating));
    }

    pub fn subtitle_action(&self, tag: isize) {
        match tag {
            SUB_SMALLER => self.command(&["add", "sub-scale", "-0.1"]),
            SUB_LARGER => self.command(&["add", "sub-scale", "0.1"]),
            SUB_DELAY_LESS => self.command(&["add", "sub-delay", "-0.1"]),
            SUB_DELAY_MORE => self.command(&["add", "sub-delay", "0.1"]),
            SUB_DELAY_RESET => self.mpv.set_f64("sub-delay", 0.0),
            SUB_TRANSLATE => self.toggle_translate(),
            SUB_LOAD_FILE => {
                let panel = NSOpenPanel::openPanel(self.mtm);
                panel.setAllowsMultipleSelection(false);
                if panel.runModal() == 1 {
                    if let Some(path) = panel.URLs().iter().next().and_then(|u| u.path()) {
                        self.command(&["sub-add", &path.to_string(), "select"]);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn show_settings_tab(&self, tab: SettingsTab) {
        self.show_settings();
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.select_tab(&tab);
        }
    }

    pub fn show_settings(&self) {
        if self.settings_window.borrow().is_none() {
            let plugins = discover_plugins(&self.paths.plugins_dir);
            let config_dir = self.paths.config_dir.clone();
            let window = SettingsWindow::new(self.mtm, self.target(), &self.settings.borrow(), &plugins, |p, key| {
                crate::config::script_opt(&config_dir, &crate::config::script_name(p), key)
            });
            *self.settings_window.borrow_mut() = Some(window);
            let key = self.settings.borrow().deepl_key.clone();
            self.check_deepl_key(key);
        }
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.set_update_status(&self.update_status_text());
            w.show();
        }
    }

    pub fn extension_selected(&self) {
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.extension_selected();
        }
    }

    pub fn open_extension_link(&self, tag: isize) {
        let url = self.settings_window.borrow().as_ref().and_then(|w| w.link(tag).map(str::to_owned));
        if let Some(url) = url {
            self.open_url(&url);
        }
    }

    /// Saves what changed on the Extensions tab. Options go to the plugin's
    /// script-opts file and to the running mpv, so most apply at once;
    /// enabling or disabling a plugin applies on the next launch.
    pub fn extension_changed(&self) {
        let shown = match self.settings_window.borrow().as_ref() {
            Some(w) => w.read_extensions(),
            None => return,
        };
        for ext in shown {
            let marker = ext.dir.join(crate::config::DISABLED_MARKER);
            if ext.enabled == marker.exists() {
                let result = if ext.enabled { std::fs::remove_file(&marker) } else { std::fs::write(&marker, b"") };
                if let Err(e) = result {
                    eprintln!("vega: {}: {e}", marker.display());
                }
            }
            let saved = crate::config::read_script_opts(&self.paths.config_dir, &ext.script);
            for (key, value) in ext.options {
                let current = saved.iter().rev().find(|(k, _)| *k == key).map(|(_, v)| v.as_str());
                if current == Some(value.as_str()) {
                    continue;
                }
                // Untouched options stay out of the file, so a plugin update can change their default.
                if current.is_none() && self.option_default(&ext.dir, &key).as_deref() == Some(value.as_str()) {
                    continue;
                }
                if let Err(e) = crate::config::write_script_opt(&self.paths.config_dir, &ext.script, &key, &value) {
                    eprintln!("vega: could not save {} options: {e}", ext.script);
                    continue;
                }
                self.command(&["change-list", "script-opts", "append", &format!("{}-{key}={value}", ext.script)]);
            }
        }
    }

    fn option_default(&self, dir: &std::path::Path, key: &str) -> Option<String> {
        let text = std::fs::read_to_string(dir.join(crate::config::MANIFEST_FILE)).ok()?;
        crate::config::parse_manifest(&text, "").options.into_iter().find(|o| o.key == key).map(|o| o.default)
    }

    pub fn settings_changed(&self) {
        let next = {
            let window = self.settings_window.borrow();
            let Some(window) = window.as_ref() else { return };
            window.read(&self.settings.borrow())
        };
        if let Err(e) = next.save(&self.paths.config_dir) {
            eprintln!("vega: could not save settings: {e}");
        }
        let previous = self.settings.replace(next.clone());
        for (k, v) in next.subtitle_options().into_iter().chain(next.language_options()) {
            self.mpv.set_string(k, &v);
        }
        self.state.borrow_mut().applied_sub_pos = next.sub_position;
        self.apply_sub_lift();
        if previous.quality != next.quality && self.opts.quality.is_none() {
            let _ = self.mpv.command(&["apply-profile", "default"]);
            for (k, v) in next.quality.mpv_options() {
                if *k == "profile" {
                    let _ = self.mpv.command(&["apply-profile", v]);
                } else {
                    self.mpv.set_string(k, v);
                }
            }
        }
        if previous.hdr != next.hdr {
            self.update_hdr();
        }
        if previous.deepl_key != next.deepl_key {
            self.check_deepl_key(next.deepl_key.clone());
        }
        self.apply_translation_settings(&previous);
    }

    /// Checks a DeepL key in the background and shows the answer under it.
    fn check_deepl_key(&self, key: String) {
        let status =
            if key.trim().is_empty() { crate::deepl::KeyStatus::Empty } else { crate::deepl::KeyStatus::Checking };
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.set_deepl_status(&status);
        }
        if status == crate::deepl::KeyStatus::Empty {
            return;
        }
        std::thread::spawn(move || {
            let status = crate::deepl::check(&key);
            crate::sys::main_async(move || {
                crate::ui::with_controller(|c| {
                    // Only if the key wasn't changed again meanwhile.
                    if c.settings.borrow().deepl_key == key {
                        if let Some(w) = c.settings_window.borrow().as_ref() {
                            w.set_deepl_status(&status);
                        }
                    }
                });
            });
        });
    }

    pub fn start_update_check(&self) {
        if let Some(outcome) = updater::take_install_outcome(updater::CURRENT_VERSION) {
            match outcome {
                updater::InstallOutcome::Installed(v) => self.show_toast(&trf(T::UpdatedTo, &v), 4.0),
                updater::InstallOutcome::NotInstalled { expected } => {
                    self.show_toast(&trf(T::UpdateNotInstalled, &expected), 6.0);
                }
            }
        }
        let auto = self.settings.borrow().auto_update;
        if auto && updater::current_bundle().is_some() && updater::due_for_check() {
            self.check_for_updates(false);
        }
    }

    pub fn check_for_updates(&self, manual: bool) {
        {
            let mut u = self.update.borrow_mut();
            if u.busy {
                return;
            }
            if manual && u.staged.is_some() {
                drop(u);
                self.show_action_button(tr(T::RestartToUpdate), ActionKind::RestartToUpdate, 0.0);
                self.refresh_update_status();
                return;
            }
            u.busy = true;
        }
        self.refresh_update_status();
        std::thread::spawn(move || {
            let result = updater::check(updater::CURRENT_VERSION);
            main_async(move || crate::ui::with_controller(|c| c.update_checked(result, manual)));
        });
    }

    fn update_checked(&self, result: Result<Option<Release>, String>, manual: bool) {
        self.update.borrow_mut().busy = false;
        match result {
            Ok(Some(release)) => {
                let label = trf(T::UpdateAvailable, &release.version);
                self.update.borrow_mut().available = Some(release);
                self.show_toast(&label, 5.0);
                self.show_action_button(tr(T::UpdateNow), ActionKind::DownloadUpdate, 0.0);
            }
            Ok(None) => {
                self.update.borrow_mut().available = None;
                if manual {
                    self.show_toast(tr(T::UpToDate), 2.5);
                }
            }
            Err(e) if manual => self.show_toast(&trf(T::UpdateFailed, &e), 4.0),
            Err(_) => {}
        }
        self.refresh_update_status();
    }

    /// One or two lines for Settings: the installed version and what the last check found.
    fn update_status_text(&self) -> String {
        let installed = trf(T::InstalledVersion, updater::CURRENT_VERSION);
        let u = self.update.borrow();
        let detail = if u.busy {
            tr(T::Checking).to_owned()
        } else if let Some(staged) = &u.staged {
            let version = updater::bundle_version(staged).unwrap_or_default();
            trf(T::UpdateReady, &version)
        } else if let Some(release) = &u.available {
            trf(T::UpdateAvailable, &release.version)
        } else {
            let status = updater::load_status();
            if status.checked == 0 {
                tr(T::NeverChecked).to_owned()
            } else if let Some(e) = &status.error {
                format!("{} · {}", trf(T::UpdateFailed, e), trf(T::LastChecked, &format_date(status.checked)))
            } else if status.confirms_latest(updater::CURRENT_VERSION) {
                format!("{} · {}", tr(T::IsLatest), trf(T::LastChecked, &format_date(status.checked)))
            } else {
                trf(T::LastChecked, &format_date(status.checked))
            }
        };
        format!("{installed}\n{detail}")
    }

    fn refresh_update_status(&self) {
        let text = self.update_status_text();
        if let Some(w) = self.settings_window.borrow().as_ref() {
            w.set_update_status(&text);
        }
    }

    fn download_update(&self) {
        let release = {
            let mut u = self.update.borrow_mut();
            if u.busy {
                return;
            }
            let Some(release) = u.available.clone() else { return };
            u.busy = true;
            release
        };
        self.show_toast(tr(T::Downloading), 30.0);
        std::thread::spawn(move || {
            let result = updater::download(&release);
            main_async(move || crate::ui::with_controller(|c| c.update_downloaded(result)));
        });
    }

    fn update_downloaded(&self, result: Result<std::path::PathBuf, String>) {
        self.update.borrow_mut().busy = false;
        self.hide_toast();
        match result {
            Ok(path) => {
                self.update.borrow_mut().staged = Some(path);
                self.show_action_button(tr(T::RestartToUpdate), ActionKind::RestartToUpdate, 0.0);
            }
            Err(e) => self.show_toast(&trf(T::UpdateFailed, &e), 5.0),
        }
        self.refresh_update_status();
    }

    fn restart_to_update(&self) {
        self.install_staged_update(true);
        self.quit();
    }

    fn install_staged_update(&self, relaunch: bool) {
        let Some(staged) = self.update.borrow_mut().staged.take() else { return };
        let Some(target) = updater::current_bundle() else { return };
        let Some(version) = updater::bundle_version(&staged) else { return };
        if let Err(e) = updater::install_on_exit(&staged, &target, &version, relaunch) {
            eprintln!("vega: update install failed: {e}");
        }
    }
}

/// A Unix time as a short, localized date and time.
fn thumbnail_landed(generation: u64, bucket: u32) {
    sys::main_async(move || crate::ui::with_controller(|c| c.thumbnail_ready(generation, bucket)));
}

/// The title of the chapter playing at `time`.
fn chapter_at(chapters: &[(f64, String)], time: f64) -> &str {
    chapters.iter().rev().find(|(start, _)| *start <= time).map_or("", |(_, title)| title.as_str())
}

/// A recognized show, from the Anime plugin's `user-data/vega/anime`.
#[derive(Debug, Clone, PartialEq)]
struct ShowInfo {
    title: String,
    episode: Option<u32>,
    episode_title: Option<String>,
}

impl ShowInfo {
    /// "Episode 3 · Psyche", "Episode 3", or the episode's name alone.
    fn line(&self) -> Option<String> {
        let number = self.episode.map(|n| trf(T::EpisodeN, &n.to_string()));
        match (number, self.episode_title.as_deref().filter(|t| !t.is_empty())) {
            (Some(n), Some(t)) => Some(format!("{n} · {t}")),
            (Some(n), None) => Some(n),
            (None, Some(t)) => Some(t.to_owned()),
            (None, None) => None,
        }
    }
}

/// Reads a JSON object a plugin stored in `user-data`. Observed as a string,
/// mpv hands it over JSON-quoted, so a string is unwrapped once more.
fn user_data_json(text: &str) -> Option<serde_json::Value> {
    match serde_json::from_str(text).ok()? {
        serde_json::Value::String(inner) => serde_json::from_str(&inner).ok(),
        v => Some(v),
    }
}

fn show_info(json: &str) -> Option<ShowInfo> {
    let v = user_data_json(json)?;
    let title = v.get("title")?.as_str()?.trim().to_owned();
    if title.is_empty() {
        return None;
    }
    Some(ShowInfo {
        title,
        episode: v.get("episode").and_then(serde_json::Value::as_u64).map(|e| e as u32),
        episode_title: v.get("episode_title").and_then(|t| t.as_str()).map(str::to_owned),
    })
}

/// What the track menus call a track: its language ("English"), with the
/// track's own title when it adds something ("English — Signs & Songs"). A
/// file name is no title: external tracks get one from mpv.
fn track_name(lang: &str, title: &str, file: Option<&str>, n: usize) -> String {
    let base_name = file.map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f).split(['?', '#']).next().unwrap_or(""));
    let looks_like_file = |t: &str| {
        let lower = t.to_ascii_lowercase();
        Some(t) == base_name || [".vtt", ".srt", ".ass", ".ssa", ".sub", ".m3u8"].iter().any(|e| lower.ends_with(e))
    };
    let title = title.trim();
    let title = (!title.is_empty() && !looks_like_file(title)).then_some(title);
    match (crate::i18n::language_name(lang), title) {
        (Some(language), Some(t)) if !t.to_lowercase().contains(&language.to_lowercase()) => {
            format!("{language} — {t}")
        }
        (Some(language), _) => language,
        (None, Some(t)) => t.to_owned(),
        (None, None) => trf(T::Track, &n.to_string()),
    }
}

/// The preview frame's size in points: `width` wide at the video's aspect,
/// narrower for portrait video so it never gets taller than 3/4 of `width`.
fn preview_frame_size(width: f64, aspect: f64) -> (f64, f64) {
    let aspect = if aspect.is_finite() && aspect > 0.0 { aspect } else { 16.0 / 9.0 };
    let height = width / aspect;
    let max_h = width * 0.75;
    if height > max_h {
        (max_h * aspect, max_h)
    } else {
        (width, height)
    }
}

fn format_date(secs: u64) -> String {
    use objc2_foundation::{NSDate, NSDateFormatter, NSDateFormatterStyle};
    let date = NSDate::dateWithTimeIntervalSince1970(secs as f64);
    NSDateFormatter::localizedStringFromDate_dateStyle_timeStyle(
        &date,
        NSDateFormatterStyle::MediumStyle,
        NSDateFormatterStyle::ShortStyle,
    )
    .to_string()
}

fn drawable_size(width_px: f64, height_px: f64, video: Option<(i64, i64)>, source_resolution: bool) -> (i32, i32) {
    let mut scale = 1.0;
    if let (true, Some((vw, vh))) = (source_resolution, video) {
        if vw > 0 && vh > 0 && width_px > 0.0 && height_px > 0.0 {
            let aspect = vw as f64 / vh as f64;
            let shown_width = width_px.min(height_px * aspect);
            scale = (vw as f64 / shown_width).clamp(0.25, 1.0);
        }
    }
    ((width_px * scale).round().max(1.0) as i32, (height_px * scale).round().max(1.0) as i32)
}

fn set_layer_edr(view: &NSView, enabled: bool) {
    let Some(layer) = widgets::layer_of(view) else { return };
    unsafe {
        let responds: bool = msg_send![&*layer, respondsToSelector: sel!(setWantsExtendedDynamicRangeContent:)];
        if responds {
            let _: () = msg_send![&*layer, setWantsExtendedDynamicRangeContent: enabled];
        }
        let responds: bool = msg_send![&*layer, respondsToSelector: sel!(setPreferredDynamicRange:)];
        if responds {
            let range = NSString::from_str(if enabled { "high" } else { "standard" });
            let _: () = msg_send![&*layer, setPreferredDynamicRange: &*range];
        }
    }
}

fn animate_alpha(view: &NSView, alpha: f64) {
    unsafe {
        let proxy: Retained<NSView> = msg_send![view, animator];
        proxy.setAlphaValue(alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::{chapter_at, format_time, preview_frame_size, show_info, track_name};

    #[test]
    fn show_line() {
        crate::i18n::set_language("en");
        let show = show_info(r#"{"title":"Serial Experiments Lain","episode":3,"episode_title":"Psyche"}"#).unwrap();
        assert_eq!(show.title, "Serial Experiments Lain");
        assert_eq!(show.line().as_deref(), Some("Episode 3 · Psyche"));
        let show = show_info(r#"{"title":"Lain","episode":3}"#).unwrap();
        assert_eq!(show.line().as_deref(), Some("Episode 3"));
        assert!(show_info("").is_none());
        let quoted = serde_json::to_string(r#"{"title":"Lain","episode":3}"#).unwrap();
        assert_eq!(show_info(&quoted).unwrap().title, "Lain");
    }

    #[test]
    fn tracks_are_named_by_language() {
        crate::i18n::set_language("en");
        assert_eq!(track_name("jpn", "", None, 1), "Japanese");
        assert_eq!(track_name("en", "Signs & Songs", None, 1), "English — Signs & Songs");
        assert_eq!(track_name("eng", "English", None, 1), "English");
        assert_eq!(track_name("pt-BR", "", None, 1), "Portuguese (Brazil)");
        let file = Some("https://cdn.example/378y35gaydnds9e5.vtt");
        assert_eq!(track_name("en", "378y35gaydnds9e5.vtt", file, 1), "English");
        assert_eq!(track_name("", "378y35gaydnds9e5.vtt", file, 2), "Track 2");
        assert_eq!(track_name("und", "Commentary", None, 1), "Commentary");
    }

    #[test]
    fn source_resolution_drawable() {
        use super::drawable_size;
        assert_eq!(drawable_size(2560.0, 1664.0, Some((1920, 1080)), true), (1920, 1248));
        assert_eq!(drawable_size(2560.0, 1664.0, Some((3840, 2160)), true), (2560, 1664));
        assert_eq!(drawable_size(2560.0, 1664.0, Some((1920, 1080)), false), (2560, 1664));
        assert_eq!(drawable_size(1000.0, 500.0, None, true), (1000, 500));
    }

    #[test]
    fn chapter_lookup() {
        let chapters = vec![(0.0, "Intro".to_owned()), (90.0, "Part A".to_owned()), (600.0, "Credits".to_owned())];
        assert_eq!(chapter_at(&chapters, 10.0), "Intro");
        assert_eq!(chapter_at(&chapters, 90.0), "Part A");
        assert_eq!(chapter_at(&chapters, 1200.0), "Credits");
        assert_eq!(chapter_at(&[], 5.0), "");
        assert_eq!(chapter_at(&chapters[1..], 5.0), "");
    }

    #[test]
    fn preview_frame_keeps_aspect() {
        assert_eq!(preview_frame_size(192.0, 16.0 / 9.0), (192.0, 108.0));
        assert_eq!(preview_frame_size(200.0, 0.5), (75.0, 150.0));
        assert_eq!(preview_frame_size(160.0, 0.0), (160.0, 90.0));
    }

    #[test]
    fn time_format_matches_apple_tv() {
        assert_eq!(format_time(147.0), "02:27");
        assert_eq!(format_time(8419.0), "02:20:19");
        assert_eq!(format_time(f64::NAN), "00:00");
    }
}
