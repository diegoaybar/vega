use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::config::Quality;

pub const IGNORED_OPTIONS: &[&str] = &[
    "vo",
    "gpu-context",
    "gpu-api",
    "wid",
    "terminal",
    "input-terminal",
    "force-window",
    "player-operation-mode",
    "focus-on",
    "stdin",
    "no-stdin",
    "keep-running",
    "separate-windows",
    "music-mode",
];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LaunchOptions {
    pub files: Vec<String>,
    pub mpv_options: Vec<(String, String)>,
    pub sub_files: Vec<String>,
    pub audio_files: Vec<String>,
    pub keep_running: bool,
    pub term_playing_msg: Option<String>,
    pub really_quiet: bool,
    pub quality: Option<Quality>,
    pub floating: bool,
    pub load_plugins: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginCommand {
    List,
    Enable(String),
    Disable(String),
    Path,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Play(LaunchOptions),
    Help,
    Version,
    InstallShims(Option<PathBuf>),
    Plugins(PluginCommand),
    /// Internal: the Discord Rich Presence helper (`plugins/discord`).
    DiscordIpc {
        app_id: String,
        state_file: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError(pub String);

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Mpv,
    Iina,
}

pub fn parse<I: IntoIterator<Item = OsString>>(argv: I) -> Result<Command, CliError> {
    let mut iter = argv.into_iter();
    let argv0 = iter.next().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let args: Vec<String> = iter.map(|a| a.to_string_lossy().into_owned()).collect();

    if let Some(cmd) = parse_subcommand(&args)? {
        return Ok(cmd);
    }

    let invoked_as_iina = Path::new(&argv0).file_name().is_some_and(|n| n.to_string_lossy().contains("iina"));
    let iina_flags = args
        .iter()
        .take_while(|a| a.as_str() != "--")
        .any(|a| matches!(a.as_str(), "--keep-running" | "--no-stdin" | "--stdin") || a.starts_with("--mpv-"));
    let style = if invoked_as_iina || iina_flags { Style::Iina } else { Style::Mpv };

    let mut opts = LaunchOptions { load_plugins: true, ..Default::default() };
    let mut only_files = false;
    let mut iina_mpv_section = false;

    for arg in args {
        if only_files {
            opts.files.push(arg);
            continue;
        }
        match arg.as_str() {
            "--" if style == Style::Iina => {
                iina_mpv_section = true;
                continue;
            }
            "--" => {
                only_files = true;
                continue;
            }
            "--{" | "--}" => continue,
            "-" => {
                opts.files.push(arg);
                continue;
            }
            "--keep-running" => {
                opts.keep_running = true;
                continue;
            }
            "--pip" => {
                opts.floating = true;
                continue;
            }
            "-w" | "--stdin" | "--no-stdin" | "--separate-windows" | "--music-mode" => continue,
            _ => {}
        }

        if let Some(body) = arg.strip_prefix("--") {
            let body = if !iina_mpv_section { body.strip_prefix("mpv-").unwrap_or(body) } else { body };
            let (name, value) = split_option(body);
            apply_option(&mut opts, name, value)?;
        } else if arg.starts_with('-') && arg.len() > 1 {
            continue;
        } else {
            opts.files.push(arg);
        }
    }

    Ok(Command::Play(opts))
}

fn parse_subcommand(args: &[String]) -> Result<Option<Command>, CliError> {
    let Some(first) = args.first() else { return Ok(None) };
    let cmd = match first.as_str() {
        "-h" | "--help" | "help" => Command::Help,
        "-V" | "--version" | "version" => Command::Version,
        "install-shims" => Command::InstallShims(args.get(1).map(PathBuf::from)),
        "plugins" => {
            let sub = match (args.get(1).map(String::as_str), args.get(2)) {
                (None | Some("list"), _) => PluginCommand::List,
                (Some("path"), _) => PluginCommand::Path,
                (Some("enable"), Some(id)) => PluginCommand::Enable(id.clone()),
                (Some("disable"), Some(id)) => PluginCommand::Disable(id.clone()),
                (Some(other), _) => return Err(CliError(format!("unknown plugins command '{other}'"))),
            };
            Command::Plugins(sub)
        }
        "discord-ipc" => match (args.get(1), args.get(2)) {
            (Some(app_id), Some(file)) => {
                Command::DiscordIpc { app_id: app_id.clone(), state_file: PathBuf::from(file) }
            }
            _ => return Err(CliError("usage: vega discord-ipc <app-id> <state-file>".into())),
        },
        _ => return Ok(None),
    };
    Ok(Some(cmd))
}

fn split_option(body: &str) -> (String, String) {
    match body.split_once('=') {
        Some((n, v)) => (n.to_owned(), v.to_owned()),
        None => match body.strip_prefix("no-") {
            Some(n) => (n.to_owned(), "no".to_owned()),
            None => (body.to_owned(), "yes".to_owned()),
        },
    }
}

fn apply_option(opts: &mut LaunchOptions, name: String, value: String) -> Result<(), CliError> {
    match name.as_str() {
        "vega-quality" => {
            opts.quality = Some(Quality::parse(&value).ok_or_else(|| CliError(format!("unknown quality '{value}'")))?);
        }
        "vega-plugins" => opts.load_plugins = value != "no",
        "vega-float" | "pip" => opts.floating = value != "no",
        "term-playing-msg" => opts.term_playing_msg = Some(value),
        "really-quiet" => {
            opts.really_quiet = value != "no";
            opts.mpv_options.push((name, value));
        }
        "idle" => opts.keep_running = value != "no",
        "sub-file" | "sub-files-append" | "sub-files-add" => opts.sub_files.push(value),
        "sub-files" | "sub-files-set" => opts.sub_files.extend(split_path_list(&value)),
        "audio-file" | "audio-files-append" | "audio-files-add" => opts.audio_files.push(value),
        "audio-files" | "audio-files-set" => opts.audio_files.extend(split_path_list(&value)),
        n if IGNORED_OPTIONS.contains(&n) => {}
        _ => opts.mpv_options.push((name, value)),
    }
    Ok(())
}

pub fn split_path_list(value: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&':') => {
                current.push(':');
                chars.next();
            }
            ':' => parts.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    parts.push(current);

    let mut merged: Vec<String> = Vec::new();
    for part in parts {
        let is_scheme = |s: &str| {
            !s.is_empty()
                && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        };
        match merged.last_mut() {
            Some(prev) if part.starts_with("//") && is_scheme(prev) => {
                prev.push(':');
                prev.push_str(&part);
            }
            _ => merged.push(part),
        }
    }
    merged.into_iter().filter(|p| !p.is_empty()).collect()
}

pub const HELP: &str = "\
Vega - an energy-efficient, Apple TV-style video player for macOS (libmpv)

USAGE:
    vega [mpv options] <file|url>...
    vega [iina-cli flags] <file|url> -- [mpv options]
    vega install-shims [dir]
    vega plugins [list|enable <id>|disable <id>|path]

PLAYER OPTIONS:
    --<mpv-option>=<value>   Any mpv option (also --mpv-<option>=<value>, IINA style)
    --vega-quality=<q>     efficient | balanced | high (default: auto)
    --vega-plugins=no      Do not load plugins
    --pip, --vega-float    Start as a floating always-on-top window
    --keep-running           Stay open after playback ends
    --term-playing-msg=<s>   Print <s> (property-expanded) once playback starts

INTEGRATION:
    ani-cli:  export ANI_CLI_PLAYER=\"$HOME/.local/share/vega/shims/mpv\"
    kari:     KARI_PLAYER=mpv PATH=\"$HOME/.local/share/vega/shims:$PATH\" kari
    Run `vega install-shims` once to create the shims.
";

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> LaunchOptions {
        let argv = args.iter().map(OsString::from);
        match parse(argv).unwrap() {
            Command::Play(o) => o,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn has(o: &LaunchOptions, n: &str, v: &str) -> bool {
        o.mpv_options.iter().any(|(a, b)| a == n && b == v)
    }

    #[test]
    fn discord_ipc_subcommand() {
        let argv = ["vega", "discord-ipc", "123", "/tmp/s.json"].iter().map(OsString::from);
        assert_eq!(
            parse(argv).unwrap(),
            Command::DiscordIpc { app_id: "123".into(), state_file: PathBuf::from("/tmp/s.json") }
        );
        assert!(parse(["vega", "discord-ipc"].iter().map(OsString::from)).is_err());
    }

    #[test]
    fn ani_cli_mpv_style() {
        let o = run(&[
            "/x/shims/mpv",
            "--force-media-title=One Piece Episode 1",
            "https://cdn/x.m3u8",
            "--referrer=https://allmanga.to",
            "--sub-files=a.vtt",
        ]);
        assert_eq!(o.files, vec!["https://cdn/x.m3u8"]);
        assert!(has(&o, "force-media-title", "One Piece Episode 1"));
        assert!(has(&o, "referrer", "https://allmanga.to"));
        assert_eq!(o.sub_files, vec!["a.vtt"]);
    }

    #[test]
    fn kari_mpv_args() {
        let o = run(&[
            "mpv",
            "--no-ytdl",
            "--term-playing-msg=KARI_PLAYING",
            "--vo=gpu-next,gpu",
            "--gpu-context=auto",
            "--hwdec=auto",
            "--focus-on=open",
            "--input-ipc-server=/tmp/kari.sock",
            "--{",
            "--demuxer-lavf-format=hls",
            "--}",
            "https://cdn/v.m3u8",
        ]);
        assert_eq!(o.term_playing_msg.as_deref(), Some("KARI_PLAYING"));
        assert!(has(&o, "ytdl", "no"));
        assert!(has(&o, "input-ipc-server", "/tmp/kari.sock"));
        assert!(has(&o, "demuxer-lavf-format", "hls"));
        assert!(!o.mpv_options.iter().any(|(n, _)| n == "vo" || n == "gpu-context" || n == "focus-on"));
        assert_eq!(o.files, vec!["https://cdn/v.m3u8"]);
    }

    #[test]
    fn kari_iina_args() {
        let o = run(&[
            "/Applications/IINA.app/Contents/MacOS/iina-cli",
            "--no-stdin",
            "--keep-running",
            "https://cdn/v.m3u8",
            "--",
            "--no-ytdl",
            "--sub-files=/tmp/s.srt",
            "--input-ipc-server=/tmp/k.sock",
        ]);
        assert!(o.keep_running);
        assert_eq!(o.files, vec!["https://cdn/v.m3u8"]);
        assert!(has(&o, "ytdl", "no"));
        assert_eq!(o.sub_files, vec!["/tmp/s.srt"]);
        assert!(has(&o, "input-ipc-server", "/tmp/k.sock"));
    }

    #[test]
    fn ani_cli_iina_prefix() {
        let o = run(&[
            "iina",
            "--no-stdin",
            "--keep-running",
            "--mpv-referrer=https://r",
            "--mpv-force-media-title=T",
            "u",
        ]);
        assert!(has(&o, "referrer", "https://r"));
        assert!(has(&o, "force-media-title", "T"));
        assert_eq!(o.files, vec!["u"]);
    }

    #[test]
    fn ani_cli_current_flags() {
        let o = run(&[
            "/x/shims/mpv",
            "--referrer=https://allmanga.to",
            "--audio-file=https://cdn.example/audio.m3u8",
            "--sub-file=https://cdn.example/eng.vtt",
            "--force-media-title=Frieren Episode 3",
            "https://cdn.example/video.m3u8",
        ]);
        assert_eq!(o.sub_files, vec!["https://cdn.example/eng.vtt"]);
        assert_eq!(o.audio_files, vec!["https://cdn.example/audio.m3u8"]);
        assert!(!o.mpv_options.iter().any(|(n, _)| n.starts_with("sub-file") || n.starts_with("audio-file")));
    }

    #[test]
    fn ani_cli_iina_escaped_sub_files() {
        let o = run(&["iina", "--no-stdin", "--mpv-sub-files=https\\://cdn.example/eng.vtt", "v"]);
        assert_eq!(o.sub_files, vec!["https://cdn.example/eng.vtt"]);
    }

    #[test]
    fn path_list_splitting() {
        assert_eq!(split_path_list("a.srt:b.srt"), vec!["a.srt", "b.srt"]);
        assert_eq!(split_path_list("https://x/a.vtt:/tmp/b.srt"), vec!["https://x/a.vtt", "/tmp/b.srt"]);
        assert_eq!(split_path_list("https\\://x/a.vtt"), vec!["https://x/a.vtt"]);
    }

    #[test]
    fn mpv_double_dash_means_files() {
        let o = run(&["vega", "--", "--weird-name.mkv"]);
        assert_eq!(o.files, vec!["--weird-name.mkv"]);
    }

    #[test]
    fn subcommands() {
        let p = |a: &[&str]| parse(a.iter().map(OsString::from)).unwrap();
        assert_eq!(p(&["vega", "--version"]), Command::Version);
        assert_eq!(p(&["vega", "plugins", "disable", "x"]), Command::Plugins(PluginCommand::Disable("x".into())));
        assert_eq!(p(&["vega", "install-shims"]), Command::InstallShims(None));
    }

    #[test]
    fn quality_and_idle() {
        let o = run(&["vega", "--vega-quality=efficient", "--idle=yes", "f.mkv"]);
        assert_eq!(o.quality, Some(Quality::Efficient));
        assert!(o.keep_running);
    }
}
