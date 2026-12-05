//! Checks the AniList token the Anime extension uses, so Settings can say
//! whose account it is instead of leaving a long masked string to eyeball.
//!
//! The token goes to AniList in a curl config read from stdin, so it never
//! appears in a process list or a log.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenStatus {
    Empty,
    Checking,
    /// Not shaped like an AniList token: usually only part of it was copied.
    Incomplete,
    Expired,
    Valid {
        name: String,
        /// Days until it expires.
        days_left: Option<u64>,
    },
    Rejected,
    Unreachable(String),
}

/// The token from what was pasted: the token itself, or the address AniList
/// redirected to (`…#access_token=…&token_type=Bearer`).
pub fn clean_token(pasted: &str) -> String {
    let t: String = pasted.split_whitespace().collect();
    match t.split_once("access_token=") {
        Some((_, rest)) => rest.split('&').next().unwrap_or("").to_owned(),
        None => t,
    }
}

/// Seconds since 1970 when the token expires, if it is a well-formed JWT.
fn expiry(token: &str) -> Result<Option<u64>, ()> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.len() < 8) {
        return Err(());
    }
    let payload = base64url(parts[1]).ok_or(())?;
    let claims: Value = serde_json::from_slice(&payload).map_err(|_| ())?;
    Ok(claims.get("exp").and_then(Value::as_u64))
}

fn base64url(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

pub fn check(pasted: &str) -> TokenStatus {
    let token = clean_token(pasted);
    if token.is_empty() {
        return TokenStatus::Empty;
    }
    let Ok(exp) = expiry(&token) else { return TokenStatus::Incomplete };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if exp.is_some_and(|e| e <= now) {
        return TokenStatus::Expired;
    }
    match viewer(&token) {
        Ok((200, body)) => {
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            match v.pointer("/data/Viewer/name").and_then(Value::as_str) {
                Some(name) => TokenStatus::Valid { name: name.to_owned(), days_left: exp.map(|e| (e - now) / 86_400) },
                None => TokenStatus::Rejected,
            }
        }
        Ok((400 | 401 | 403, _)) => TokenStatus::Rejected,
        Ok((code, _)) => TokenStatus::Unreachable(format!("HTTP {code}")),
        Err(e) => TokenStatus::Unreachable(e),
    }
}

/// Asks AniList whose token it is. Returns (HTTP code, body).
fn viewer(token: &str) -> Result<(u32, String), String> {
    let mut child = Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", "20", "--connect-timeout", "10", "-K", "-", "-w", "\n%{http_code}"])
        .args(["-H", "Content-Type: application/json", "-H", "Accept: application/json"])
        .args(["--data", r#"{"query":"{ Viewer { name } }"}"#, "https://graphql.anilist.co"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let token = token.replace(['"', '\\'], "");
        let _ = writeln!(stdin, "header = \"Authorization: Bearer {token}\"");
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    match code.trim().parse() {
        Ok(code) if code > 0 => Ok((code, body.to_owned())),
        _ => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            Err(if err.is_empty() { "no answer".into() } else { err })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Header and payload of a token shaped like AniList's; the signature is made up.
    const TOKEN: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.eyJhdWQiOiI1ODk4NiIsImV4cCI6MTgyNzk5ODYxMH0.c2lnbmF0dXJl";

    #[test]
    fn reads_expiry() {
        assert_eq!(expiry(TOKEN), Ok(Some(1_827_998_610)));
    }

    #[test]
    fn partial_paste_is_incomplete() {
        assert_eq!(check(&TOKEN[..40]), TokenStatus::Incomplete);
        assert_eq!(check("not a token"), TokenStatus::Incomplete);
        assert_eq!(check("  "), TokenStatus::Empty);
    }

    #[test]
    fn cleans_pasted_redirect() {
        let url =
            format!("https://anilist.co/api/v2/oauth/pin#access_token={TOKEN}&token_type=Bearer&expires_in=31536000");
        assert_eq!(clean_token(&url), TOKEN);
        assert_eq!(clean_token(&format!(" {}\n{} ", &TOKEN[..20], &TOKEN[20..])), TOKEN);
    }
}
