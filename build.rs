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
    build_swift_bridge();
}

/// Compiles swift/*.swift into a static library. Apple's Translation and
/// SpeechAnalyzer frameworks are Swift-only, so this is the one piece of Vega
/// not in Rust.
fn build_swift_bridge() {
    let sources = ["swift/Translate.swift", "swift/Speech.swift"];
    for source in sources {
        println!("cargo:rerun-if-changed={source}");
    }
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x86_64",
        _ => "arm64",
    };
    let lib = out.join("libvegatranslate.a");
    let status = Command::new("xcrun")
        .args(["swiftc", "-emit-library", "-static", "-parse-as-library", "-O", "-swift-version", "5"])
        .args(["-module-name", "VegaTranslate", "-target", &format!("{arch}-apple-macos14.0")])
        .args(sources)
        .arg("-o")
        .arg(&lib)
        .status()
        .expect("xcrun swiftc not found; install the Xcode Command Line Tools");
    assert!(status.success(), "compiling {sources:?} failed");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=vegatranslate");

    if let Some(swiftc) = capture("xcrun", &["--find", "swiftc"]) {
        let toolchain_lib = Path::new(&swiftc).parent().and_then(Path::parent).map(|p| p.join("lib/swift/macosx"));
        if let Some(dir) = toolchain_lib {
            println!("cargo:rustc-link-search=native={}", dir.display());
        }
    }
    if let Some(sdk) = capture("xcrun", &["--show-sdk-path"]) {
        println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    }
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    for framework in ["Translation", "NaturalLanguage", "Speech", "AVFoundation", "CoreMedia", "Foundation"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn capture(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !text.is_empty()).then_some(text)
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
