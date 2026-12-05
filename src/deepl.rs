//! DeepL's translation API (https://developers.deepl.com), used when the
//! user picks DeepL as the subtitle translator and pastes their own key.
//!
//! Requests go through curl like the updater's. The key is passed in a curl
//! config read from stdin, so it never appears in a process list or a log.
//! Free keys end in ":fx" and use api-free.deepl.com.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

pub const ACCOUNT_URL: &str = "https://www.deepl.com/your-account/keys";
/// How many lines one request carries; DeepL allows 50.
pub const BATCH: usize = 25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 401/403: the key is wrong or was revoked.
    Rejected,
    /// 456: the monthly character allowance is used up.
    Quota,
    /// 429: too many requests; try again shortly.
    Busy,
    /// 400 about the language: DeepL can't translate into or from it.
    Unsupported(String),
    /// No answer (offline, DNS, timeout).
    Network(String),
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyStatus {
    Empty,
    Checking,
    /// Characters used and allowed this billing period.
    Valid {
        used: u64,
        limit: u64,
    },
    Rejected,
    Unreachable(String),
}

fn host(key: &str) -> &'static str {
    if key.trim().ends_with(":fx") {
        "https://api-free.deepl.com"
    } else {
        "https://api.deepl.com"
    }
}

/// DeepL's code for a target language: "en" → "EN-US", "pt-PT" → "PT-PT",
/// "zh-Hant" → "ZH-HANT". `region` is the user's region ("GB", "BR"), used
/// for the languages DeepL splits by region.
pub fn target_code(language: &str, region: &str) -> String {
    let mut parts = language.split(['-', '_']);
    let base = parts.next().unwrap_or("en").to_ascii_lowercase();
    let rest = parts.next().unwrap_or("").to_string();
    match base.as_str() {
        "en" => {
            let r = if rest.is_empty() { region } else { rest.as_str() };
            if matches!(r.to_ascii_uppercase().as_str(), "GB" | "UK" | "IE" | "AU" | "NZ" | "IN") {
                "EN-GB".into()
            } else {
                "EN-US".into()
            }
        }
        "pt" => {
            let r = if rest.is_empty() { region } else { rest.as_str() };
            if r.eq_ignore_ascii_case("PT") {
                "PT-PT".into()
            } else {
                "PT-BR".into()
            }
        }
        "zh" => {
            if rest.eq_ignore_ascii_case("hant") || matches!(region, "TW" | "HK" | "MO") && rest.is_empty() {
                "ZH-HANT".into()
            } else {
                "ZH-HANS".into()
            }
        }
        "nb" | "no" => "NB".into(),
        other => other.to_ascii_uppercase(),
    }
}

/// DeepL's code for a source language ("ja" → "JA"), or None to let DeepL detect.
pub fn source_code(language: &str) -> Option<String> {
    let base = language.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    match base.as_str() {
        "" => None,
        "no" => Some("NB".into()),
        b if b.len() == 2 => Some(b.to_ascii_uppercase()),
        _ => None,
    }
}

/// Runs curl against `path` with the key in a stdin config. Returns (HTTP code, body).
fn request(key: &str, path: &str, body: Option<&Value>) -> Result<(u32, String), Error> {
    let body_file = match body {
        Some(b) => {
            let file = std::env::temp_dir().join(format!(
                "vega-deepl-{}-{}.json",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
            ));
            std::fs::write(&file, b.to_string()).map_err(|e| Error::Other(e.to_string()))?;
            Some(file)
        }
        None => None,
    };
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args(["-sS", "--max-time", "30", "--connect-timeout", "10", "-K", "-", "-w", "\n%{http_code}"]);
    if let Some(file) = &body_file {
        cmd.args(["-H", "Content-Type: application/json", "--data-binary"]).arg(format!("@{}", file.display()));
    }
    cmd.arg(format!("{}{}", host(key), path));
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let result = (|| {
        let mut child = cmd.spawn().map_err(|e| Error::Network(e.to_string()))?;
        if let Some(mut stdin) = child.stdin.take() {
            let key = key.trim().replace(['"', '\\', '\n', '\r'], "");
            let _ = writeln!(stdin, "header = \"Authorization: DeepL-Auth-Key {key}\"");
        }
        let out = child.wait_with_output().map_err(|e| Error::Network(e.to_string()))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let (body, code) = text.rsplit_once('\n').unwrap_or(("", text.as_str()));
        let code: u32 = code.trim().parse().unwrap_or(0);
        if code == 0 {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(Error::Network(if err.is_empty() { "no answer".into() } else { err }));
        }
        Ok((code, body.to_owned()))
    })();
    if let Some(file) = body_file {
        let _ = std::fs::remove_file(file);
    }
    result
}

fn classify(code: u32, body: &str) -> Error {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| body.chars().take(120).collect());
    match code {
        401 | 403 => Error::Rejected,
        456 => Error::Quota,
        429 | 503 | 529 => Error::Busy,
        400 if message.to_ascii_lowercase().contains("lang") => Error::Unsupported(message),
        _ => Error::Other(format!("HTTP {code}: {message}")),
    }
}

/// Translates `texts` in one request. `context` (earlier and later lines) is
/// sent alongside but not translated, so names, pronouns and sentences split
/// across lines come out right. Returns the translations in order and the
/// language DeepL detected for the first line.
pub fn translate(
    key: &str,
    texts: &[String],
    source: Option<&str>,
    target: &str,
    context: &str,
) -> Result<(Vec<String>, Option<String>), Error> {
    if texts.is_empty() {
        return Ok((Vec::new(), None));
    }
    let mut body = json!({
        "text": texts,
        "target_lang": target,
        "preserve_formatting": true,
    });
    if let Some(source) = source {
        body["source_lang"] = json!(source);
    }
    if !context.trim().is_empty() {
        body["context"] = json!(context);
    }
    let (code, text) = request(key, "/v2/translate", Some(&body))?;
    if code != 200 {
        return Err(classify(code, &text));
    }
    parse_translations(&text, texts.len())
}

fn parse_translations(body: &str, expected: usize) -> Result<(Vec<String>, Option<String>), Error> {
    let v: Value = serde_json::from_str(body).map_err(|e| Error::Other(e.to_string()))?;
    let items =
        v.get("translations").and_then(Value::as_array).ok_or_else(|| Error::Other("no translations".into()))?;
    let out: Vec<String> =
        items.iter().map(|t| t.get("text").and_then(Value::as_str).unwrap_or("").to_owned()).collect();
    if out.len() != expected {
        return Err(Error::Other(format!("expected {expected} translations, got {}", out.len())));
    }
    let detected = items
        .first()
        .and_then(|t| t.get("detected_source_language"))
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);
    Ok((out, detected))
}

/// Checks a key against /v2/usage, which also says how much of the month's
/// allowance is used.
pub fn check(key: &str) -> KeyStatus {
    if key.trim().is_empty() {
        return KeyStatus::Empty;
    }
    match request(key, "/v2/usage", None) {
        Ok((200, body)) => {
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
            KeyStatus::Valid { used: n("character_count"), limit: n("character_limit") }
        }
        Ok((401 | 403, _)) => KeyStatus::Rejected,
        Ok((code, body)) => KeyStatus::Unreachable(match classify(code, &body) {
            Error::Other(m) => m,
            e => format!("{e:?}"),
        }),
        Err(Error::Network(e)) => KeyStatus::Unreachable(e),
        Err(e) => KeyStatus::Unreachable(format!("{e:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(host("abc:fx"), "https://api-free.deepl.com");
        assert_eq!(host("abc"), "https://api.deepl.com");
    }

    #[test]
    fn target_codes() {
        assert_eq!(target_code("en", "US"), "EN-US");
        assert_eq!(target_code("en", "GB"), "EN-GB");
        assert_eq!(target_code("en-GB", "US"), "EN-GB");
        assert_eq!(target_code("pt", "BR"), "PT-BR");
        assert_eq!(target_code("pt", "PT"), "PT-PT");
        assert_eq!(target_code("zh-Hans", "CN"), "ZH-HANS");
        assert_eq!(target_code("zh-Hant", "CN"), "ZH-HANT");
        assert_eq!(target_code("zh", "TW"), "ZH-HANT");
        assert_eq!(target_code("es", "PE"), "ES");
    }

    #[test]
    fn source_codes() {
        assert_eq!(source_code("ja"), Some("JA".into()));
        assert_eq!(source_code("zh-Hans"), Some("ZH".into()));
        assert_eq!(source_code(""), None);
    }

    #[test]
    fn errors() {
        assert_eq!(classify(403, ""), Error::Rejected);
        assert_eq!(classify(456, ""), Error::Quota);
        assert_eq!(classify(429, ""), Error::Busy);
        assert!(matches!(
            classify(400, r#"{"message":"Value for 'target_lang' not supported."}"#),
            Error::Unsupported(_)
        ));
    }

    #[test]
    fn parses_batches() {
        let body = r#"{"translations":[{"detected_source_language":"JA","text":"Why?"},{"text":"Lain."}]}"#;
        let (t, d) = parse_translations(body, 2).unwrap();
        assert_eq!(t, vec!["Why?", "Lain."]);
        assert_eq!(d.as_deref(), Some("ja"));
        assert!(parse_translations(body, 3).is_err());
    }

    /// Needs a real key in VEGA_DEEPL_KEY.
    #[test]
    #[ignore]
    fn live() {
        let key = std::env::var("VEGA_DEEPL_KEY").unwrap();
        assert!(matches!(check(&key), KeyStatus::Valid { .. }));
        let (t, _) = translate(&key, &["どうして？".into()], Some("JA"), "EN-US", "").unwrap();
        assert!(!t[0].is_empty());
    }
}
