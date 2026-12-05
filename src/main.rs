// The portable front end uses less of the shared code than the macOS one.
#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod anilist;
mod cli;
mod config;
mod deepl;
#[cfg(unix)]
mod discord;
mod i18n;
mod mpv;
mod player;
#[cfg(not(target_os = "macos"))]
mod portable;
#[cfg(target_os = "macos")]
mod render;
mod settings;
#[cfg(target_os = "macos")]
mod subtitles;
#[cfg(target_os = "macos")]
mod sys;
#[cfg(target_os = "macos")]
mod thumbs;
#[cfg(target_os = "macos")]
mod translate;
#[cfg(target_os = "macos")]
mod translation;
#[cfg(target_os = "macos")]
mod ui;
mod updater;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cli::{Command, PluginCommand};
use config::{discover_plugins, Paths, DISABLED_MARKER};

fn main() -> ExitCode {
    #[cfg(windows)]
    attach_console();
    let command = match cli::parse(std::env::args_os()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("vega: {e}\n\n{}", cli::HELP);
            return ExitCode::from(2);
        }
    };
    let paths = Paths::resolve();
    paths.migrate_legacy();
    match command {
        Command::Help => {
            print!("{}", cli::HELP);
            ExitCode::SUCCESS
        }
        Command::Version => {
            println!("vega {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Command::InstallShims(dir) => report(install_shims(dir.unwrap_or_else(|| paths.shims_dir.clone()))),
        Command::Plugins(sub) => report(plugins(sub, &paths)),
        #[cfg(unix)]
        Command::DiscordIpc { app_id, state_file } => discord::run(&app_id, &state_file),
        #[cfg(not(unix))]
        Command::DiscordIpc { .. } => report(Err("Discord Rich Presence needs macOS or Linux".into())),
        Command::Play(options) => play(options, paths),
    }
}

fn play(options: cli::LaunchOptions, paths: Paths) -> ExitCode {
    #[cfg(target_os = "macos")]
    let code = ui::run(options, paths);
    #[cfg(not(target_os = "macos"))]
    let code = portable::run(options, paths);
    ExitCode::from(code.clamp(0, 255) as u8)
}

/// A GUI program opens no console when double-clicked; reconnect to the one
/// it was started from, if any, so command-line output still shows.
#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    unsafe { AttachConsole(u32::MAX) };
}

fn report(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vega: {e}");
            ExitCode::FAILURE
        }
    }
}

fn install_shims(dir: PathBuf) -> Result<(), String> {
    let exe = std::env::current_exe().and_then(fs::canonicalize).map_err(|e| format!("cannot locate vega: {e}"))?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // kari looks for `iina` and `iina-cli` as well as `mpv`.
    for name in ["mpv", "iina-cli", "iina"] {
        let link = dir.join(name);
        if link.symlink_metadata().is_ok() {
            fs::remove_file(&link).map_err(|e| format!("{}: {e}", link.display()))?;
        }
        symlink(&exe, &link).map_err(|e| format!("{}: {e}", link.display()))?;
    }
    let d = dir.display();
    println!("Created shims in {d}");
    println!("They open {} (Vega {})\n", exe.display(), env!("CARGO_PKG_VERSION"));
    if !exe.starts_with("/Applications") {
        println!("Note: this copy of Vega is not in /Applications. Run install-shims from the copy you want");
        println!("ani-cli to open, usually /Applications/Vega.app/Contents/MacOS/vega install-shims\n");
    }
    let shim = dir.join("mpv");
    match std::env::var_os("ANI_CLI_PLAYER").map(PathBuf::from) {
        Some(current) if current == shim => println!("ANI_CLI_PLAYER already points here.\n"),
        Some(current) => {
            println!("Warning: ANI_CLI_PLAYER is set to {}", current.display());
            println!("so ani-cli will not open this Vega. Replace that line in ~/.zshrc with the one below.\n");
        }
        None => {}
    }
    println!("ani-cli (add to ~/.zshrc):\n    export ANI_CLI_PLAYER=\"{d}/mpv\"\n");
    println!("kari (add to ~/.zshrc):\n    alias kari='KARI_PLAYER=mpv PATH=\"{d}:$PATH\" kari'\n");
    println!("Both tools then send their mpv/IINA arguments straight to Vega.");
    Ok(())
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("symlinks are unsupported on this platform"))
}

fn plugins(sub: PluginCommand, paths: &Paths) -> Result<(), String> {
    let all = discover_plugins(&paths.plugins_dir);
    let find = |id: &str| {
        all.iter()
            .find(|p| p.manifest.id == id || p.dir.file_name().is_some_and(|n| n == id))
            .ok_or_else(|| format!("no plugin '{id}' in {}", paths.plugins_dir.display()))
    };
    match sub {
        PluginCommand::Path => println!("{}", paths.plugins_dir.display()),
        PluginCommand::List => {
            if all.is_empty() {
                println!("No plugins in {}", paths.plugins_dir.display());
            }
            for p in &all {
                let state = if p.enabled { "enabled " } else { "disabled" };
                println!("{state}  {:<20} {:<8} {}", p.manifest.id, p.manifest.version, p.manifest.description);
            }
        }
        PluginCommand::Enable(id) => {
            let marker = find(&id)?.dir.join(DISABLED_MARKER);
            if marker.exists() {
                fs::remove_file(&marker).map_err(|e| e.to_string())?;
            }
            println!("Enabled {id}");
        }
        PluginCommand::Disable(id) => {
            fs::write(find(&id)?.dir.join(DISABLED_MARKER), b"").map_err(|e| e.to_string())?;
            println!("Disabled {id}");
        }
    }
    Ok(())
}
