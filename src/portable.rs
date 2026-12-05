//! The player on Windows and Linux: mpv opens its own window and Vega's
//! controls are drawn by `assets/vega.lua`. Configuration, plugins, Discord
//! and the anime extras are shared with the macOS app.

use std::fs;
use std::path::Path;

use crate::cli::LaunchOptions;
use crate::config::Paths;
use crate::mpv::{EndReason, Event, Mpv};
use crate::settings::Settings;

const CONTROLS: &str = include_str!("../assets/vega.lua");

pub fn run(opts: LaunchOptions, paths: Paths) -> i32 {
    match play(&opts, &paths) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("vega: {e}");
            1
        }
    }
}

fn play(opts: &LaunchOptions, paths: &Paths) -> Result<i32, String> {
    if let Err(e) = paths.ensure_defaults() {
        eprintln!("vega: could not create {}: {e}", paths.config_dir.display());
    }
    let settings = Settings::load(&paths.config_dir);
    let quality = opts.quality.unwrap_or(settings.quality);
    let controls = install_controls(&paths.data_dir)?;
    let has_files = !opts.files.is_empty();

    let front_end: &[(&str, &str)] = &[
        ("force-window", "yes"),
        ("idle", if has_files { "no" } else { "yes" }),
        ("input-vo-keyboard", "yes"),
        ("autofit-larger", "75%x75%"),
        ("title", "${?media-title:${media-title} — }Vega"),
    ];

    let mpv = Mpv::create().map_err(|e| e.to_string())?;
    crate::player::pre_init(&mpv, opts, paths, &settings, quality, front_end, vec![controls]);
    mpv.initialize().map_err(|e| e.to_string())?;
    crate::player::post_init(&mpv, opts, paths);
    mpv.set_string("user-data/vega/click-to-pause", if settings.click_to_pause { "yes" } else { "no" });
    for file in &opts.files {
        mpv.command(&["loadfile", file, "append-play"]).map_err(|e| e.to_string())?;
    }

    let mut failed = false;
    loop {
        match mpv.wait_event(-1.0) {
            Some(Event::Shutdown) => break,
            Some(Event::Log { prefix, text, .. }) => eprint!("vega: [{prefix}] {text}"),
            Some(Event::EndFile { reason: EndReason::Error, .. }) => failed = true,
            _ => {}
        }
    }
    Ok(i32::from(failed && has_files))
}

/// Writes the controls script where mpv can load it, rewriting it only when
/// this version of Vega ships a different one.
fn install_controls(data_dir: &Path) -> Result<String, String> {
    let dir = data_dir.join("scripts");
    let path = dir.join("vega.lua");
    if fs::read_to_string(&path).ok().as_deref() != Some(CONTROLS) {
        fs::create_dir_all(&dir)
            .and_then(|()| fs::write(&path, CONTROLS))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(path.to_string_lossy().into_owned())
}
