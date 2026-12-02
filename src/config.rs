use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Efficient,
    Balanced,
    High,
}

impl Quality {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "efficient" | "low" | "fast" => Some(Quality::Efficient),
            "balanced" | "auto" | "default" => Some(Quality::Balanced),
            "high" | "high-quality" => Some(Quality::High),
            _ => None,
        }
    }

    pub fn renders_at_source_resolution(self) -> bool {
        self == Quality::Efficient
    }

    pub fn mpv_options(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Quality::Efficient => &[("profile", "fast")],
            Quality::Balanced => &[("profile", "fast"), ("scale", "spline36"), ("dscale", "mitchell")],
            Quality::High => &[("profile", "high-quality")],
        }
    }
}

pub struct Paths {
    pub config_dir: PathBuf,
    pub plugins_dir: PathBuf,
    pub shims_dir: PathBuf,
}

impl Paths {
    pub fn resolve() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        let config_dir = std::env::var_os("VEGA_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(|d| PathBuf::from(d).join("vega")))
            .unwrap_or_else(|| home.join(".config/vega"));
        let data_dir = std::env::var_os("XDG_DATA_HOME")
            .map(|d| PathBuf::from(d).join("vega"))
            .unwrap_or_else(|| home.join(".local/share/vega"));
        Paths { plugins_dir: config_dir.join("plugins"), config_dir, shims_dir: data_dir.join("shims") }
    }

    pub fn migrate_legacy(&self) {
        let legacy = self.config_dir.with_file_name("hikari");
        if !self.config_dir.exists() && legacy.is_dir() {
            let _ = fs::rename(&legacy, &self.config_dir);
        }
    }

    pub fn ensure_defaults(&self) -> io::Result<()> {
        let first_run = !self.plugins_dir.exists();
        fs::create_dir_all(&self.plugins_dir)?;
        if first_run {
            if let Some(bundled) = bundled_plugins_dir() {
                copy_tree(&bundled, &self.plugins_dir)?;
            }
        }
        write_if_missing(&self.config_dir.join("mpv.conf"), DEFAULT_MPV_CONF)?;
        write_if_missing(&self.config_dir.join("input.conf"), DEFAULT_INPUT_CONF)?;
        Ok(())
    }
}

fn bundled_plugins_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = exe.parent()?.parent()?.join("Resources/plugins");
    dir.is_dir().then_some(dir)
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn write_if_missing(path: &Path, contents: &str) -> io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    fs::write(path, contents)
}

pub const DEFAULT_MPV_CONF: &str = "\
# Vega reads this file like mpv.conf. Any mpv option works here and
# overrides the Settings window. Most people never need to edit it.
#
# save-position-on-quit=yes
screenshot-dir=~~desktop/
";

pub const DEFAULT_INPUT_CONF: &str = "\
# Apple TV-style defaults. Syntax is mpv's input.conf.
SPACE        cycle pause
k            cycle pause
LEFT         seek -10
RIGHT        seek 10
Shift+LEFT   seek -3 exact
Shift+RIGHT  seek 3 exact
j            seek -10
l            seek 10
UP           add volume 5
DOWN         add volume -5
m            cycle mute
f            cycle fullscreen
ESC          set fullscreen no
ENTER        cycle fullscreen
c            cycle sub
v            cycle sub-visibility
a            cycle audio
[            multiply speed 1/1.1
]            multiply speed 1.1
BS           set speed 1.0
.            frame-step
,            frame-back-step
s            screenshot
S            screenshot video
n            playlist-next
p            playlist-prev
Meta+s       screenshot
i            script-binding stats/display-stats-toggle
q            quit
Q            quit-watch-later
";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
}

#[derive(Debug, Clone)]
pub struct Plugin {
    pub manifest: PluginManifest,
    pub dir: PathBuf,
    pub enabled: bool,
}

pub const DISABLED_MARKER: &str = ".disabled";
pub const MANIFEST_FILE: &str = "plugin.toml";

pub fn parse_manifest(text: &str, fallback_id: &str) -> PluginManifest {
    let mut m = PluginManifest { id: fallback_id.to_owned(), name: fallback_id.to_owned(), ..Default::default() };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else { continue };
        let value = unquote(raw.trim());
        match key.trim() {
            "id" => m.id = value,
            "name" => m.name = value,
            "version" => m.version = value,
            "description" => m.description = value,
            "author" => m.author = value,
            _ => {}
        }
    }
    m
}

fn unquote(raw: &str) -> String {
    let inner = raw
        .strip_prefix('"')
        .and_then(|r| r.rfind('"').map(|end| &r[..end]))
        .unwrap_or_else(|| raw.split('#').next().unwrap_or("").trim());
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

pub fn discover_plugins(dir: &Path) -> Vec<Plugin> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut plugins: Vec<Plugin> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter(|p| p.join("main.lua").is_file() || p.join("main.js").is_file())
        .map(|dir| {
            let fallback = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let manifest = fs::read_to_string(dir.join(MANIFEST_FILE))
                .map(|t| parse_manifest(&t, &fallback))
                .unwrap_or_else(|_| parse_manifest("", &fallback));
            let enabled = !dir.join(DISABLED_MARKER).exists();
            Plugin { manifest, dir, enabled }
        })
        .collect();
    plugins.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    plugins
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_subset_of_toml() {
        let m = parse_manifest(
            "# comment\nid = \"chapter-skip\"\nname = \"Chapter Skip\" # trailing\nversion = 1.2\n[extra]\ndescription = \"Skip \\\"OP\\\"\"\n",
            "fallback",
        );
        assert_eq!(m.id, "chapter-skip");
        assert_eq!(m.name, "Chapter Skip");
        assert_eq!(m.version, "1.2");
        assert_eq!(m.description, "Skip \"OP\"");
    }

    #[test]
    fn manifest_fallback() {
        let m = parse_manifest("", "dir-name");
        assert_eq!(m.id, "dir-name");
        assert_eq!(m.name, "dir-name");
    }

    #[test]
    fn quality_parse() {
        assert_eq!(Quality::parse("efficient"), Some(Quality::Efficient));
        assert_eq!(Quality::parse("nope"), None);
    }
}
