//! Checks a Jimaku API key, so Settings can say whether a pasted key works.

use std::io::Write;
use std::process::{Command, Stdio};

/// A cheap authenticated request: a search that always succeeds with a valid key.
const CHECK_URL: &str = "https://jimaku.cc/api/entries/search?anime=true&query=lain";

#[derive(Debug, Clone, PartialEq)]
pub enum KeyStatus {
    Empty,
    Checking,
    Valid,
    /// Jimaku answered 401/403.
    Rejected,
    /// No answer, or an unexpected one: the key may still be fine.
    Unreachable(String),
}

/// Maps curl's `%{http_code}` output to a status.
pub fn classify(http_code: &str) -> KeyStatus {
    match http_code.trim() {
        "200" => KeyStatus::Valid,
        "401" | "403" => KeyStatus::Rejected,
        "000" | "" => KeyStatus::Unreachable("no connection".into()),
        other => KeyStatus::Unreachable(format!("HTTP {other}")),
    }
}

/// Blocking; run it off the main thread. The key goes to curl on stdin
/// (`-H @-`), so it never shows up in the process list.
pub fn check(key: &str) -> KeyStatus {
    let key = key.trim();
    if key.is_empty() {
        return KeyStatus::Empty;
    }
    let child = Command::new("/usr/bin/curl")
        .args(["-s", "-o", "/dev/null", "-w", "%{http_code}", "--max-time", "10", "-H", "@-", CHECK_URL])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return KeyStatus::Unreachable(e.to_string()),
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "Authorization: {key}");
    }
    match child.wait_with_output() {
        Ok(out) => classify(&String::from_utf8_lossy(&out.stdout)),
        Err(e) => KeyStatus::Unreachable(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_http_codes() {
        assert_eq!(classify("200"), KeyStatus::Valid);
        assert_eq!(classify("401"), KeyStatus::Rejected);
        assert_eq!(classify("403\n"), KeyStatus::Rejected);
        assert_eq!(classify("000"), KeyStatus::Unreachable("no connection".into()));
        assert_eq!(classify("503"), KeyStatus::Unreachable("HTTP 503".into()));
    }

    #[test]
    fn empty_key_is_not_sent() {
        assert_eq!(check("   "), KeyStatus::Empty);
    }

    /// Talks to jimaku.cc; run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn bogus_key_is_rejected() {
        assert_eq!(check("not-a-real-key"), KeyStatus::Rejected);
    }
}
