use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
pub const MANIFEST_NAME: &str = "latest.txt";
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub notes: String,
}

pub fn manifest_url() -> String {
    format!("{}/releases/latest/download/{MANIFEST_NAME}", REPOSITORY.trim_end_matches('/'))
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
    (release.url.starts_with("https://") && valid_hash).then_some(release)
}

fn version_parts(v: &str) -> Vec<u64> {
    v.trim_start_matches('v').split(['.', '-', '+']).map_while(|p| p.parse::<u64>().ok()).collect()
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    let (r, c) = (version_parts(remote), version_parts(current));
    let len = r.len().max(c.len());
    let pad = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
    (0..len).map(|i| pad(&r, i).cmp(&pad(&c, i))).find(|o| o.is_ne()).is_some_and(|o| o.is_gt())
}

pub fn cache_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
    home.join("Library/Caches/Vega")
}

pub fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

pub fn due_for_check() -> bool {
    let stamp = cache_dir().join("last-update-check");
    let age =
        fs::metadata(&stamp).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
    age.is_none_or(|a| a >= CHECK_INTERVAL)
}

fn mark_checked() {
    let dir = cache_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join("last-update-check"), b"");
}

fn run(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

pub fn check(current: &str) -> Result<Option<Release>, String> {
    let body = run(Command::new("/usr/bin/curl").args(["-fsSL", "--max-time", "15", &manifest_url()]))?;
    mark_checked();
    let release = parse_manifest(&String::from_utf8_lossy(&body)).ok_or("invalid update manifest")?;
    Ok(is_newer(&release.version, current).then_some(release))
}

pub fn download(release: &Release) -> Result<PathBuf, String> {
    let dir = cache_dir().join("update");
    let staging = dir.join(format!("v{}", release.version));
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let archive = dir.join(format!("Vega-{}.zip", release.version));
    run(Command::new("/usr/bin/curl").args(["-fsSL", "--max-time", "600", "-o"]).arg(&archive).arg(&release.url))?;

    let digest = run(Command::new("/usr/bin/shasum").args(["-a", "256"]).arg(&archive))?;
    let digest = String::from_utf8_lossy(&digest);
    if digest.split_whitespace().next() != Some(release.sha256.as_str()) {
        return Err("checksum mismatch".into());
    }

    run(Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&archive).arg(&staging))?;
    let app = staging.join("Vega.app");
    if !app.join("Contents/MacOS/vega").is_file() {
        return Err("archive does not contain Vega.app".into());
    }
    run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app))?;
    Ok(app)
}

pub fn install_on_exit(staged: &Path, target: &Path, relaunch: bool) -> Result<(), String> {
    let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"));
    let relaunch_cmd = if relaunch { format!("/usr/bin/open {}", quote(target)) } else { String::new() };
    let script = format!(
        "while /bin/kill -0 {pid} 2>/dev/null; do sleep 0.2; done; \
         /bin/rm -rf {target} && /usr/bin/ditto {staged} {target} && /usr/bin/xattr -dr com.apple.quarantine {target}; \
         {relaunch_cmd}",
        pid = std::process::id(),
        target = quote(target),
        staged = quote(staged),
    );
    Command::new("/bin/sh")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "3f79bb7b435b05321651daefd374cdc681dc06faa65e374e38337b88ca046dea";

    #[test]
    fn manifest_parses_and_validates() {
        let text =
            format!("version=v0.2.0\nurl=https://github.com/a/b/releases/download/v0.2.0/Vega.zip\nsha256={HASH}\n");
        let r = parse_manifest(&text).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert!(parse_manifest(&text.replace("https://", "http://")).is_none());
        assert!(parse_manifest("version=1\nurl=https://x\nsha256=abc").is_none());
    }

    #[test]
    fn version_ordering() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
    }
}
