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
    /// Downloaded data (dictionary, subtitle cache): ~/.local/share/vega.
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn resolve() -> Self {
        let env_dir = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let home = env_dir("HOME").or_else(|| env_dir("USERPROFILE")).unwrap_or_else(std::env::temp_dir);
        // Windows keeps settings in %APPDATA% and caches in %LOCALAPPDATA%.
        let (config_base, data_base) = if cfg!(windows) {
            (env_dir("APPDATA"), env_dir("LOCALAPPDATA"))
        } else {
            (env_dir("XDG_CONFIG_HOME"), env_dir("XDG_DATA_HOME"))
        };
        let config_dir = env_dir("VEGA_CONFIG_DIR")
            .or_else(|| config_base.map(|d| d.join("vega")))
            .unwrap_or_else(|| home.join(".config/vega"));
        let data_dir = data_base.map_or_else(|| home.join(".local/share/vega"), |d| d.join("vega"));
        Paths { plugins_dir: config_dir.join("plugins"), config_dir, shims_dir: data_dir.join("shims"), data_dir }
    }

    pub fn migrate_legacy(&self) {
        let legacy = self.config_dir.with_file_name("hikari");
        if !self.config_dir.exists() && legacy.is_dir() {
            let _ = fs::rename(&legacy, &self.config_dir);
        }
    }

    pub fn ensure_defaults(&self) -> io::Result<()> {
        fs::create_dir_all(&self.plugins_dir)?;
        if let Some(bundled) = bundled_plugins_dir() {
            install_bundled_plugins(&bundled, &self.plugins_dir)?;
        }
        write_if_missing(&self.config_dir.join("mpv.conf"), DEFAULT_MPV_CONF)?;
        write_if_missing(&self.config_dir.join("input.conf"), DEFAULT_INPUT_CONF)?;
        Ok(())
    }
}

/// Plugins shipped with Vega: in the app bundle on macOS, next to the
/// executable in the Windows and Linux archives, or in `share/vega` when
/// installed under a prefix.
fn bundled_plugins_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let bin = exe.parent()?;
    let prefix = bin.parent()?;
    [prefix.join("Resources/plugins"), bin.join("plugins"), prefix.join("share/vega/plugins")]
        .into_iter()
        .find(|dir| dir.is_dir())
}

/// Records which bundled plugins were already offered, so new ones that ship
/// with an update get installed while ones the user deleted stay deleted.
/// Each line is `name<TAB>fingerprint`: the fingerprint of the copy Vega
/// installed, so an update can tell an untouched copy (safe to refresh) from
/// one the user edited (left alone).
pub const BUNDLED_LIST: &str = ".bundled";

/// Bundled plugins that were merged into another: (old, into, option renames).
/// An untouched installed copy is removed and its saved options carried over.
type Retired = (&'static str, &'static str, &'static [(&'static str, &'static str)]);
const RETIRED: &[Retired] = &[("chapter-skip", "anime", &[("auto", "skip_auto"), ("seconds", "skip_seconds")])];

pub fn install_bundled_plugins(bundled: &Path, plugins_dir: &Path) -> io::Result<()> {
    let list = plugins_dir.join(BUNDLED_LIST);
    let mut offered: Vec<(String, Option<u64>)> = match fs::read_to_string(&list) {
        Ok(text) => text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| match l.split_once('\t') {
                Some((name, fp)) => (name.to_owned(), u64::from_str_radix(fp.trim(), 16).ok()),
                None => (l.trim().to_owned(), None),
            })
            .collect(),
        // Before this list existed, everything bundled was copied on first run.
        Err(_) if fs::read_dir(plugins_dir)?.next().is_some() => vec![("chapter-skip".to_owned(), None)],
        Err(_) => Vec::new(),
    };
    let original = offered.clone();
    for entry in fs::read_dir(bundled)?.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.path().is_dir() {
            continue;
        }
        let shipped = fingerprint(&entry.path())?;
        let target = plugins_dir.join(&name);
        match offered.iter().position(|(n, _)| *n == name) {
            None => {
                if !target.exists() {
                    copy_tree(&entry.path(), &target)?;
                }
                offered.push((name, Some(shipped)));
            }
            // Deleted by the user: stays deleted.
            Some(_) if !target.exists() => {}
            Some(i) => {
                let installed = fingerprint(&target)?;
                if installed == shipped {
                    offered[i].1 = Some(shipped);
                    continue;
                }
                match offered[i].1 {
                    // Edited since Vega installed it: leave it alone.
                    Some(recorded) if recorded != installed => continue,
                    // Untouched copy of an older version: refresh it.
                    Some(_) => {}
                    // Installed before fingerprints were recorded: keep a backup
                    // outside the plugins folder in case it was edited.
                    None => {
                        let backups = plugins_dir.with_file_name("plugin-backups");
                        let backup = backups.join(&name);
                        let _ = fs::remove_dir_all(&backup);
                        copy_tree(&target, &backup)?;
                    }
                }
                fs::remove_dir_all(&target)?;
                copy_tree(&entry.path(), &target)?;
                offered[i].1 = Some(shipped);
            }
        }
    }
    retire_plugins(bundled, plugins_dir, &offered)?;
    if offered != original || !list.exists() {
        offered.sort();
        let text: String = offered
            .iter()
            .map(|(name, fp)| match fp {
                Some(fp) => format!("{name}\t{fp:016x}\n"),
                None => format!("{name}\n"),
            })
            .collect();
        fs::write(list, text)?;
    }
    Ok(())
}

fn retire_plugins(bundled: &Path, plugins_dir: &Path, offered: &[(String, Option<u64>)]) -> io::Result<()> {
    for (old, into, renames) in RETIRED {
        let target = plugins_dir.join(old);
        if bundled.join(old).exists() {
            continue; // Still shipped by this build.
        }
        let Some((_, recorded)) = offered.iter().find(|(n, _)| n == old) else { continue };
        if !target.is_dir() {
            continue;
        }
        let installed = fingerprint(&target)?;
        match recorded {
            // Edited by the user: theirs to keep.
            Some(fp) if *fp != installed => continue,
            Some(_) => {}
            // Installed before fingerprints were recorded: keep a backup.
            None => {
                let backup = plugins_dir.with_file_name("plugin-backups").join(old);
                let _ = fs::remove_dir_all(&backup);
                copy_tree(&target, &backup)?;
            }
        }
        if let Some(config_dir) = plugins_dir.parent() {
            for (key, value) in read_script_opts(config_dir, old) {
                if let Some((_, new_key)) = renames.iter().find(|(k, _)| *k == key) {
                    write_script_opt(config_dir, into, new_key, &value)?;
                }
            }
        }
        fs::remove_dir_all(&target)?;
    }
    Ok(())
}

/// FNV-1a over a folder's relative file paths and contents. Ignores `.DS_Store` and Vega's own
/// `.disabled` marker, so toggling a plugin doesn't count as editing it.
fn fingerprint(dir: &Path) -> io::Result<u64> {
    fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".DS_Store" || name == DISABLED_MARKER {
                continue;
            }
            if entry.file_type()?.is_dir() {
                walk(root, &path, files)?;
            } else {
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
                files.push((rel, path));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    files.sort();
    let mut hash = FNV_OFFSET;
    for (rel, path) in files {
        hash = fnv1a(hash, rel.as_bytes());
        hash = fnv1a(hash, &[0]);
        hash = fnv1a(hash, &fs::read(path)?);
        hash = fnv1a(hash, &[0]);
    }
    Ok(hash)
}

pub const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a: stable across Rust versions, unlike `DefaultHasher`.
pub fn fnv1a(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    /// Settings the plugin declares with `[options.<key>]` tables, shown in
    /// Settings › Extensions in the order they appear.
    pub options: Vec<PluginOption>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionKind {
    Text,
    /// Shown as a password field.
    Secret,
    Bool,
    Choice(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginOption {
    pub key: String,
    pub kind: OptionKind,
    pub label: String,
    pub help: String,
    pub default: String,
    /// A web page with a button next to the field, e.g. where to get an API key.
    pub link: String,
    pub link_label: String,
    /// A check Settings runs on the value and shows under it ("anilist").
    pub verify: String,
    /// Heading the option is grouped under on the Extensions tab.
    pub section: String,
}

impl PluginOption {
    fn new(key: &str) -> Self {
        PluginOption {
            key: key.to_owned(),
            kind: OptionKind::Text,
            label: key.replace('_', " "),
            help: String::new(),
            default: String::new(),
            link: String::new(),
            link_label: String::new(),
            verify: String::new(),
            section: String::new(),
        }
    }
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
    // None: top level. Some(None): a table we ignore. Some(Some(i)): options[i].
    let mut section: Option<Option<usize>> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let name = header.split(']').next().unwrap_or("").trim();
            section = Some(match name.strip_prefix("options.") {
                Some(key)
                    if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') =>
                {
                    m.options.push(PluginOption::new(key));
                    Some(m.options.len() - 1)
                }
                _ => None,
            });
            continue;
        }
        let Some((key, raw)) = line.split_once('=') else { continue };
        let key = key.trim();
        match section {
            None => {
                let value = unquote(raw.trim());
                match key {
                    "id" => m.id = value,
                    "name" => m.name = value,
                    "version" => m.version = value,
                    "description" => m.description = value,
                    "author" => m.author = value,
                    _ => {}
                }
            }
            Some(None) => {}
            Some(Some(i)) => {
                let o = &mut m.options[i];
                let raw = raw.trim();
                match key {
                    "type" => {
                        o.kind = match unquote(raw).as_str() {
                            "secret" | "password" => OptionKind::Secret,
                            "bool" | "boolean" => OptionKind::Bool,
                            "choice" => OptionKind::Choice(match &o.kind {
                                OptionKind::Choice(c) => c.clone(),
                                _ => Vec::new(),
                            }),
                            _ => OptionKind::Text,
                        }
                    }
                    "choices" => o.kind = OptionKind::Choice(parse_list(raw)),
                    "label" => o.label = unquote(raw),
                    "help" => o.help = unquote(raw),
                    "default" => o.default = unquote(raw),
                    "link" => o.link = unquote(raw),
                    "link_label" => o.link_label = unquote(raw),
                    "verify" => o.verify = unquote(raw),
                    "section" => o.section = unquote(raw),
                    _ => {}
                }
            }
        }
    }
    for o in &mut m.options {
        if o.kind == OptionKind::Bool {
            o.default = if bool_value(&o.default).unwrap_or(false) { "yes" } else { "no" }.to_owned();
        }
    }
    m
}

/// `["a", "b"]` as a list of strings.
fn parse_list(raw: &str) -> Vec<String> {
    let inner = raw.trim().trim_start_matches('[');
    let inner = inner.rsplit_once(']').map_or(inner, |(a, _)| a);
    inner.split(',').map(|s| unquote(s.trim())).filter(|s| !s.is_empty()).collect()
}

/// mpv's flag spellings.
pub fn bool_value(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "1" | "on" => Some(true),
        "no" | "false" | "0" | "off" | "" => Some(false),
        _ => None,
    }
}

/// Plugin option values live in mpv's own `script-opts/<script>.conf` in
/// Vega's config folder, which mpv reads when the script calls
/// `options.read_options`. Vega rewrites only the keys it manages and keeps
/// every other line, so hand edits survive.
pub fn script_opts_path(config_dir: &Path, script: &str) -> PathBuf {
    config_dir.join("script-opts").join(format!("{script}.conf"))
}

pub fn read_script_opts(config_dir: &Path, script: &str) -> Vec<(String, String)> {
    let Ok(text) = fs::read_to_string(script_opts_path(config_dir, script)) else { return Vec::new() };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.to_owned()))
        .collect()
}

pub fn script_opt(config_dir: &Path, script: &str, key: &str) -> Option<String> {
    read_script_opts(config_dir, script).into_iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub fn write_script_opt(config_dir: &Path, script: &str, key: &str, value: &str) -> io::Result<()> {
    let path = script_opts_path(config_dir, script);
    let text = fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    let mut written = false;
    for line in text.lines() {
        let is_key = line.trim().split_once('=').is_some_and(|(k, _)| k.trim() == key) && !line.trim().starts_with('#');
        if is_key {
            if !written {
                lines.push(format!("{key}={value}"));
                written = true;
            }
        } else {
            lines.push(line.to_owned());
        }
    }
    if !written {
        lines.push(format!("{key}={value}"));
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut out = lines.join("\n");
    out.push('\n');
    fs::write(&path, out)?;
    #[cfg(unix)]
    {
        // May hold API keys.
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// The script name mpv gives a plugin folder (its folder name).
pub fn script_name(plugin: &Plugin) -> String {
    plugin.dir.file_name().map_or_else(|| plugin.manifest.id.clone(), |n| n.to_string_lossy().into_owned())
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
                .map_or_else(|_| parse_manifest("", &fallback), |t| parse_manifest(&t, &fallback));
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
            "# comment\nid = \"chapter-skip\"\nname = \"Chapter Skip\" # trailing\nversion = 1.2\ndescription = \"Skip \\\"OP\\\"\"\n[extra]\nname = \"ignored\"\n",
            "fallback",
        );
        assert_eq!(m.id, "chapter-skip");
        assert_eq!(m.name, "Chapter Skip");
        assert_eq!(m.version, "1.2");
        assert_eq!(m.description, "Skip \"OP\"");
    }

    #[test]
    fn manifest_options() {
        let m = parse_manifest(
            "id = \"anime\"\n[options.api_key]\ntype = \"secret\"\nlabel = \"API key\"\nlink = \"https://example.com/account\"\n\n[options.chapters]\ntype = \"bool\"\ndefault = true\n\n[options.mode]\ntype = \"choice\"\nchoices = [\"a\", \"b\"]\ndefault = \"b\"\n[other]\nid = \"ignored\"\n",
            "x",
        );
        assert_eq!(m.id, "anime");
        assert_eq!(m.options.len(), 3);
        assert_eq!(m.options[0].kind, OptionKind::Secret);
        assert_eq!(m.options[0].label, "API key");
        assert_eq!(m.options[0].link, "https://example.com/account");
        assert_eq!(m.options[1].kind, OptionKind::Bool);
        assert_eq!(m.options[1].default, "yes");
        assert_eq!(m.options[2].kind, OptionKind::Choice(vec!["a".into(), "b".into()]));
        assert_eq!(m.options[2].default, "b");
    }

    #[test]
    fn script_opts_keep_other_lines() {
        let dir = std::env::temp_dir().join(format!("vega-opts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("script-opts")).unwrap();
        fs::write(script_opts_path(&dir, "anime"), "# mine\nannounce=no\napi_key=old\n").unwrap();
        write_script_opt(&dir, "anime", "api_key", "new").unwrap();
        write_script_opt(&dir, "anime", "chapters", "yes").unwrap();
        assert_eq!(
            fs::read_to_string(script_opts_path(&dir, "anime")).unwrap(),
            "# mine\nannounce=no\napi_key=new\nchapters=yes\n"
        );
        assert_eq!(script_opt(&dir, "anime", "announce").as_deref(), Some("no"));
        assert_eq!(script_opt(&dir, "chapter-skip", "auto"), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_fallback() {
        let m = parse_manifest("", "dir-name");
        assert_eq!(m.id, "dir-name");
        assert_eq!(m.name, "dir-name");
    }

    #[test]
    fn bundled_plugins_install_once() {
        let root = std::env::temp_dir().join(format!("vega-bundled-{}", std::process::id()));
        let (bundled, user) = (root.join("bundled"), root.join("user"));
        for p in ["chapter-skip", "anime"] {
            fs::create_dir_all(bundled.join(p)).unwrap();
            fs::write(bundled.join(p).join("main.lua"), "-- x").unwrap();
        }
        // An existing install from before the list: chapter-skip was offered, anime is new.
        fs::create_dir_all(user.join("mine")).unwrap();
        install_bundled_plugins(&bundled, &user).unwrap();
        assert!(user.join("anime/main.lua").is_file());
        assert!(!user.join("chapter-skip").exists());
        // Deleting a bundled plugin is respected on the next launch.
        fs::remove_dir_all(user.join("anime")).unwrap();
        install_bundled_plugins(&bundled, &user).unwrap();
        assert!(!user.join("anime").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn merged_plugins_are_retired() {
        let root = std::env::temp_dir().join(format!("vega-retire-{}", std::process::id()));
        let (bundled, user) = (root.join("bundled"), root.join("plugins"));
        for p in ["anime", "chapter-skip"] {
            fs::create_dir_all(bundled.join(p)).unwrap();
            fs::write(bundled.join(p).join("main.lua"), "-- v1").unwrap();
        }
        fs::create_dir_all(&user).unwrap();
        install_bundled_plugins(&bundled, &user).unwrap();
        write_script_opt(&root, "chapter-skip", "auto", "yes").unwrap();
        // The next version merges chapter-skip into anime.
        fs::remove_dir_all(bundled.join("chapter-skip")).unwrap();
        install_bundled_plugins(&bundled, &user).unwrap();
        assert!(!user.join("chapter-skip").exists());
        assert!(read_script_opts(&root, "anime").contains(&("skip_auto".to_owned(), "yes".to_owned())));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bundled_plugins_refresh_unless_edited() {
        let root = std::env::temp_dir().join(format!("vega-refresh-{}", std::process::id()));
        let (bundled, user) = (root.join("bundled"), root.join("plugins"));
        for p in ["anime", "chapter-skip"] {
            fs::create_dir_all(bundled.join(p)).unwrap();
            fs::write(bundled.join(p).join("main.lua"), "-- v1").unwrap();
        }
        fs::create_dir_all(&user).unwrap();
        install_bundled_plugins(&bundled, &user).unwrap();
        // The user edits chapter-skip and disables anime (disabling is not an edit).
        fs::write(user.join("chapter-skip/main.lua"), "-- mine").unwrap();
        fs::write(user.join("anime").join(DISABLED_MARKER), "").unwrap();
        // An update ships v2 of both.
        for p in ["anime", "chapter-skip"] {
            fs::write(bundled.join(p).join("main.lua"), "-- v2").unwrap();
        }
        install_bundled_plugins(&bundled, &user).unwrap();
        assert_eq!(fs::read_to_string(user.join("anime/main.lua")).unwrap(), "-- v2");
        assert_eq!(fs::read_to_string(user.join("chapter-skip/main.lua")).unwrap(), "-- mine");
        // Running again changes nothing.
        install_bundled_plugins(&bundled, &user).unwrap();
        assert_eq!(fs::read_to_string(user.join("chapter-skip/main.lua")).unwrap(), "-- mine");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_entries_refresh_with_backup() {
        let root = std::env::temp_dir().join(format!("vega-legacy-{}", std::process::id()));
        let (bundled, user) = (root.join("bundled"), root.join("plugins"));
        fs::create_dir_all(bundled.join("anime")).unwrap();
        fs::write(bundled.join("anime/main.lua"), "-- v2").unwrap();
        fs::create_dir_all(user.join("anime")).unwrap();
        fs::write(user.join("anime/main.lua"), "-- v1").unwrap();
        fs::write(user.join(BUNDLED_LIST), "anime\n").unwrap();
        install_bundled_plugins(&bundled, &user).unwrap();
        assert_eq!(fs::read_to_string(user.join("anime/main.lua")).unwrap(), "-- v2");
        assert_eq!(fs::read_to_string(root.join("plugin-backups/anime/main.lua")).unwrap(), "-- v1");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quality_parse() {
        assert_eq!(Quality::parse("efficient"), Some(Quality::Efficient));
        assert_eq!(Quality::parse("nope"), None);
    }
}
