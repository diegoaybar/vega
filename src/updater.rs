//! Self-update from GitHub Releases.
//!
//! The release workflow publishes `latest.txt` (version, url, sha256) next to
//! the zip. The app reads it from `releases/latest/download/latest.txt`,
//! downloads the zip, checks the SHA-256 and code signature, and swaps the
//! bundle after the app quits. The outcome of every check is saved so Settings
//! can say which version is installed, which is the newest, and when that was
//! last confirmed. A marker written before installing lets the next launch
//! verify that the new version is actually the one running.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MANIFEST_NAME: &str = "latest.txt";
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// After a failed check, try again sooner than a full day.
const RETRY_INTERVAL: Duration = Duration::from_secs(60 * 60);
const STATUS_FILE: &str = "update-status";
const PENDING_FILE: &str = "pending-install";

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub notes: String,
}

pub fn manifest_url() -> String {
    format!("{}/releases/latest/download/{MANIFEST_NAME}", repo())
}

fn repo() -> &'static str {
    REPOSITORY.trim_end_matches('/')
}

pub fn parse_manifest(text: &str) -> Option<Release> {
    let mut version = None;
    let mut url = None;
    let mut sha256 = None;
    let mut notes = String::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim().to_owned();
        match k.trim() {
            "version" => version = Some(v.trim_start_matches('v').to_owned()),
            "url" => url = Some(v),
            "sha256" => sha256 = Some(v.to_ascii_lowercase()),
            "notes" => notes = v,
            _ => {}
        }
    }
    let release = Release { version: version?, url: url?, sha256: sha256?, notes };
    let valid_hash = release.sha256.len() == 64 && release.sha256.chars().all(|c| c.is_ascii_hexdigit());
    let valid_version = !version_parts(&release.version).0.is_empty();
    // Only accept archives published as assets of this repository's releases.
    let own_release = release.url.starts_with(&format!("{}/releases/download/", repo()));
    (own_release && valid_hash && valid_version).then_some(release)
}

/// Numeric core plus an optional pre-release tag (`0.2.0-beta.1` → ([0,2,0], Some("beta.1"))).
fn version_parts(v: &str) -> (Vec<u64>, Option<&str>) {
    let v = v.trim().trim_start_matches('v');
    let v = v.split('+').next().unwrap_or(v);
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    (core.split('.').map_while(|p| p.parse::<u64>().ok()).collect(), pre)
}

fn compare_pre(a: &str, b: &str) -> Ordering {
    for (x, y) in a.split('.').zip(b.split('.')) {
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if o.is_ne() {
            return o;
        }
    }
    a.split('.').count().cmp(&b.split('.').count())
}

/// Semantic-version ordering: `0.1.10 > 0.1.9`, `0.2.0 > 0.2.0-rc.1 > 0.2.0-beta.2`.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let ((ca, pa), (cb, pb)) = (version_parts(a), version_parts(b));
    let len = ca.len().max(cb.len());
    let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    (0..len).map(|i| at(&ca, i).cmp(&at(&cb, i))).find(|o| o.is_ne()).unwrap_or_else(|| match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => compare_pre(x, y),
    })
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    compare_versions(remote, current).is_gt()
}

pub fn cache_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("Library/Caches/Vega")
}

pub fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

/// What the last check found. Persisted so Settings can show it across launches.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Status {
    /// Unix time of the last check attempt.
    pub checked: u64,
    /// Newest published version, if the last successful check saw one.
    pub latest: Option<String>,
    /// Error from the last check, if it failed.
    pub error: Option<String>,
}

impl Status {
    fn parse(text: &str) -> Status {
        let mut s = Status::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("checked", v)) => s.checked = v.trim().parse().unwrap_or(0),
                Some(("latest", v)) if !v.trim().is_empty() => s.latest = Some(v.trim().to_owned()),
                Some(("error", v)) if !v.trim().is_empty() => s.error = Some(v.trim().to_owned()),
                _ => {}
            }
        }
        s
    }

    fn serialize(&self) -> String {
        let one_line = |s: &str| s.replace(['\n', '\r'], " ");
        format!(
            "checked={}\nlatest={}\nerror={}\n",
            self.checked,
            self.latest.as_deref().unwrap_or(""),
            one_line(self.error.as_deref().unwrap_or(""))
        )
    }

    /// True when the last successful check confirmed nothing newer than `current` exists.
    pub fn confirms_latest(&self, current: &str) -> bool {
        self.error.is_none() && self.latest.as_deref().is_some_and(|l| !is_newer(l, current))
    }
}

pub fn load_status() -> Status {
    fs::read_to_string(cache_dir().join(STATUS_FILE)).map(|t| Status::parse(&t)).unwrap_or_default()
}

fn save_status(status: &Status) {
    let dir = cache_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join(STATUS_FILE), status.serialize());
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn due_for_check() -> bool {
    let status = load_status();
    let interval = if status.error.is_some() { RETRY_INTERVAL } else { CHECK_INTERVAL };
    now().saturating_sub(status.checked) >= interval.as_secs()
}

fn run(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if err.is_empty() { format!("exit status {}", out.status) } else { err })
    }
}

fn fetch_manifest() -> Result<Release, String> {
    // `no-cache` asks GitHub's CDN for the current redirect target, so a
    // release published minutes ago is seen instead of a cached older one.
    let body = run(Command::new("/usr/bin/curl").args([
        "-fsSL",
        "--max-time",
        "15",
        "--retry",
        "2",
        "-H",
        "Cache-Control: no-cache",
        &manifest_url(),
    ]))?;
    parse_manifest(&String::from_utf8_lossy(&body)).ok_or_else(|| "invalid update manifest".to_owned())
}

/// Asks GitHub for the newest release. `Ok(None)` means `current` is the newest.
pub fn check(current: &str) -> Result<Option<Release>, String> {
    let result = fetch_manifest();
    let mut status = Status { checked: now(), ..Status::default() };
    match &result {
        Ok(release) => status.latest = Some(release.version.clone()),
        Err(e) => {
            status.latest = load_status().latest;
            status.error = Some(e.clone());
        }
    }
    save_status(&status);
    let release = result?;
    if !is_newer(&release.version, current) {
        clear_staged();
        return Ok(None);
    }
    Ok(Some(release))
}

fn staging_root() -> PathBuf {
    cache_dir().join("update")
}

fn clear_staged() {
    let _ = fs::remove_dir_all(staging_root());
}

pub fn download(release: &Release) -> Result<PathBuf, String> {
    let dir = staging_root();
    let staging = dir.join(format!("v{}", release.version));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let archive = dir.join(format!("Vega-{}.zip", release.version));
    run(Command::new("/usr/bin/curl")
        .args(["-fsSL", "--max-time", "600", "--retry", "2", "-o"])
        .arg(&archive)
        .arg(&release.url))?;

    let digest = run(Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(&archive))?;
    let digest = String::from_utf8_lossy(&digest);
    if digest.split_whitespace().next() != Some(release.sha256.as_str()) {
        let _ = fs::remove_file(&archive);
        return Err("checksum mismatch".into());
    }

    run(Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&archive).arg(&staging))?;
    let _ = fs::remove_file(&archive);
    let app = staging.join("Vega.app");
    if !app.join("Contents/MacOS/vega").is_file() {
        return Err("archive does not contain Vega.app".into());
    }
    let bundled = bundle_version(&app).ok_or("archive has no version")?;
    if compare_versions(&bundled, &release.version).is_ne() {
        return Err(format!("archive is version {bundled}, expected {}", release.version));
    }
    run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app))?;
    Ok(app)
}

/// `CFBundleShortVersionString` of an app bundle.
pub fn bundle_version(app: &Path) -> Option<String> {
    let out = run(Command::new("/usr/bin/defaults")
        .arg("read")
        .arg(app.join("Contents/Info.plist"))
        .arg("CFBundleShortVersionString"))
    .ok()?;
    let v = String::from_utf8_lossy(&out).trim().to_owned();
    (!v.is_empty()).then_some(v)
}

/// Replaces `target` with `staged` once this process exits. The new bundle is
/// copied next to the old one first and swapped in with two renames, so a
/// failed copy leaves the installed app untouched.
pub fn install_on_exit(staged: &Path, target: &Path, version: &str, relaunch: bool) -> Result<(), String> {
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"));
    let pid = std::process::id();
    let incoming = target.with_extension(format!("app.new-{pid}"));
    let outgoing = target.with_extension(format!("app.old-{pid}"));
    let relaunch_cmd = if relaunch { format!("/usr/bin/open {}", quote(target)) } else { String::new() };
    let script = format!(
        "while /bin/kill -0 {pid} 2>/dev/null; do sleep 0.2; done; \
         /bin/rm -rf {incoming} {outgoing}; \
         if /usr/bin/ditto {staged} {incoming} && /bin/mv {target} {outgoing}; then \
             if /bin/mv {incoming} {target}; then /bin/rm -rf {outgoing}; else /bin/mv {outgoing} {target}; fi; \
         fi; \
         /bin/rm -rf {incoming}; \
         /usr/bin/xattr -dr com.apple.quarantine {target} 2>/dev/null; \
         {relaunch_cmd}",
        target = quote(target),
        staged = quote(staged),
        incoming = quote(&incoming),
        outgoing = quote(&outgoing),
    );
    let dir = cache_dir();
    let _ = fs::create_dir_all(&dir);
    fs::write(dir.join(PENDING_FILE), version).map_err(|e| e.to_string())?;
    Command::new("/bin/sh")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Result of an update installed on the previous quit, checked once at launch.
#[derive(Debug, Clone, PartialEq)]
pub enum InstallOutcome {
    /// The running app is the version that was installed.
    Installed(String),
    /// The swap did not happen: the app is still older than what was downloaded.
    NotInstalled { expected: String },
}

pub fn take_install_outcome(current: &str) -> Option<InstallOutcome> {
    let path = cache_dir().join(PENDING_FILE);
    let expected = fs::read_to_string(&path).ok()?.trim().to_owned();
    let _ = fs::remove_file(&path);
    clear_staged();
    if expected.is_empty() {
        return None;
    }
    Some(if is_newer(&expected, current) {
        InstallOutcome::NotInstalled { expected }
    } else {
        InstallOutcome::Installed(current.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "3f79bb7b435b05321651daefd374cdc681dc06faa65e374e38337b88ca046dea";

    fn asset(v: &str) -> String {
        format!("{}/releases/download/v{v}/Vega-{v}-arm64.zip", repo())
    }

    #[test]
    fn manifest_parses_and_validates() {
        let text = format!("version=v0.2.0\nurl={}\nsha256={HASH}\n", asset("0.2.0"));
        let r = parse_manifest(&text).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert!(parse_manifest(&text.replace("https://", "http://")).is_none());
        assert!(parse_manifest("version=1\nurl=https://x\nsha256=abc").is_none());
        let foreign = format!("version=0.2.0\nurl=https://example.com/Vega.zip\nsha256={HASH}\n");
        assert!(parse_manifest(&foreign).is_none(), "archives must come from this repository");
        let junk = format!("version=latest\nurl={}\nsha256={HASH}\n", asset("0.2.0"));
        assert!(parse_manifest(&junk).is_none());
    }

    #[test]
    fn version_ordering() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("0.1", "0.1.0"));
    }

    #[test]
    fn prerelease_ordering() {
        assert!(is_newer("0.2.0", "0.2.0-beta.1"));
        assert!(is_newer("0.2.0-rc.1", "0.2.0-beta.2"));
        assert!(is_newer("0.2.0-beta.10", "0.2.0-beta.2"));
        assert!(is_newer("0.2.0-beta.1", "0.1.9"));
        assert!(!is_newer("0.2.0-beta.1", "0.2.0"));
        assert_eq!(compare_versions("1.0.0+build.5", "1.0.0"), Ordering::Equal);
    }

    #[test]
    fn status_round_trips() {
        let s = Status { checked: 42, latest: Some("0.2.0".into()), error: Some("timed\nout".into()) };
        let back = Status::parse(&s.serialize());
        assert_eq!(back.checked, 42);
        assert_eq!(back.latest.as_deref(), Some("0.2.0"));
        assert_eq!(back.error.as_deref(), Some("timed out"));
        assert!(!back.confirms_latest("0.2.0"), "a failed check confirms nothing");
        let ok = Status { checked: 1, latest: Some("0.2.0".into()), error: None };
        assert!(ok.confirms_latest("0.2.0"));
        assert!(!ok.confirms_latest("0.1.0"));
        assert_eq!(Status::parse(""), Status::default());
    }
}
