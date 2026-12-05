//! mpv setup shared by the macOS front end and the portable one.

use crate::cli::LaunchOptions;
use crate::config::{discover_plugins, Paths, Quality};
use crate::mpv::Mpv;
use crate::settings::Settings;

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

fn is_pre_init(name: &str) -> bool {
    name.starts_with("load-") || PRE_INIT_OPTIONS.contains(&name)
}

/// Everything set before `mpv_initialize`. `front_end` holds the options and
/// scripts the calling front end needs on top of Vega's defaults.
pub fn pre_init(
    mpv: &Mpv,
    opts: &LaunchOptions,
    paths: &Paths,
    settings: &Settings,
    quality: Quality,
    front_end: &[(&str, &str)],
    mut scripts: Vec<String>,
) {
    for (k, v) in DEFAULT_OPTIONS.iter().chain(quality.mpv_options()).chain(front_end) {
        let _ = mpv.set_option(k, v);
    }
    for (k, v) in settings.subtitle_options().into_iter().chain(settings.language_options()) {
        let _ = mpv.set_option(k, &v);
    }
    let _ = mpv.set_option("config-dir", &paths.config_dir.to_string_lossy());
    let _ = mpv.set_option("config", "yes");
    if opts.load_plugins {
        scripts.extend(
            discover_plugins(&paths.plugins_dir)
                .into_iter()
                .filter(|p| p.enabled)
                .map(|p| p.dir.to_string_lossy().into_owned()),
        );
    }
    // libmpv rejects the `-append` list suffix, so set the whole list at once
    // (a later --script on the command line still appends to it).
    if !scripts.is_empty() {
        let separator = if cfg!(windows) { ";" } else { ":" };
        if let Err(e) = mpv.set_option("scripts", &scripts.join(separator)) {
            eprintln!("vega: plugins: {e}");
        }
    }
    for (k, v) in opts.mpv_options.iter().filter(|(k, _)| is_pre_init(k)) {
        if let Err(e) = mpv.set_option(k, v) {
            eprintln!("vega: {e}");
        }
    }
    mpv.request_log_messages(if opts.really_quiet { "no" } else { "warn" });
}

/// Command-line options that only apply after `mpv_initialize`, and the
/// `user-data/vega/*` values plugins read.
pub fn post_init(mpv: &Mpv, opts: &LaunchOptions, paths: &Paths) {
    for (k, v) in opts.mpv_options.iter().filter(|(k, _)| !is_pre_init(k)) {
        let result = if k == "profile" { mpv.command(&["apply-profile", v]) } else { mpv.set_option(k, v) };
        if let Err(e) = result {
            eprintln!("vega: {e}");
        }
    }
    mpv.set_string("user-data/vega/version", env!("CARGO_PKG_VERSION"));
    if let Ok(exe) = std::env::current_exe() {
        mpv.set_string("user-data/vega/exe", &exe.to_string_lossy());
    }
    mpv.set_string("user-data/vega/cache-dir", &paths.data_dir.join("cache").to_string_lossy());
}
