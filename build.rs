use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=MPV_LIB_DIR");
    println!("cargo:rerun-if-env-changed=HOMEBREW_PREFIX");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    for dir in library_dirs() {
        if dir.join("libmpv.dylib").exists() || dir.join("libmpv.2.dylib").exists() {
            println!("cargo:rustc-link-search=native={}", dir.display());
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", dir.display());
            break;
        }
    }
    println!("cargo:rustc-link-lib=dylib=mpv");
    for framework in
        ["CoreFoundation", "OpenGL", "IOSurface", "CoreGraphics", "QuartzCore", "IOKit", "MediaPlayer", "AVKit"]
    {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn library_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(dir) = env::var("MPV_LIB_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    if let Some(dir) = pkg_config_libdir() {
        dirs.push(dir);
    }
    if let Ok(prefix) = env::var("HOMEBREW_PREFIX") {
        dirs.push(Path::new(&prefix).join("lib"));
    }
    if let Some(prefix) = brew_prefix() {
        dirs.push(prefix.join("lib"));
    }
    if let Ok(home) = env::var("HOME") {
        dirs.push(Path::new(&home).join(".homebrew/lib"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/lib"));
    dirs.push(PathBuf::from("/usr/local/lib"));
    dirs.push(PathBuf::from("/opt/local/lib"));
    dirs
}

fn pkg_config_libdir() -> Option<PathBuf> {
    let out = Command::new("pkg-config").args(["--variable=libdir", "mpv"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let dir = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}

fn brew_prefix() -> Option<PathBuf> {
    let out = Command::new("brew").arg("--prefix").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let dir = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}
