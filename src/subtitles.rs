//! Reads a whole subtitle file (SRT, WebVTT or ASS/SSA) into timed lines.
//! mpv only exposes the line on screen, so translating ahead of playback and
//! naming a track by its language read the external file the track came from.

#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Decodes subtitle bytes: UTF-8 or UTF-16 (with or without a BOM), else
/// Shift-JIS, which older Japanese fansubs still use.
pub fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, false);
    }
    // UTF-16 without a BOM: ASCII text leaves every other byte zero.
    let sample = &bytes[..bytes.len().min(200)];
    let zeros_odd = sample.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    let zeros_even = sample.iter().step_by(2).filter(|b| **b == 0).count();
    if zeros_odd > sample.len() / 4 {
        return utf16(bytes, true);
    }
    if zeros_even > sample.len() / 4 {
        return utf16(bytes, false);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    legacy_japanese(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(target_os = "macos")]
fn legacy_japanese(bytes: &[u8]) -> Option<String> {
    use objc2::rc::Retained;
    use objc2::{msg_send, AllocAnyThread};
    use objc2_foundation::NSString;
    // NSShiftJISStringEncoding, NSJapaneseEUCStringEncoding.
    for encoding in [8usize, 3] {
        let s: Option<Retained<NSString>> = unsafe {
            msg_send![NSString::alloc(), initWithBytes: bytes.as_ptr().cast::<std::ffi::c_void>(), length: bytes.len(), encoding: encoding]
        };
        if let Some(s) = s {
            return Some(s.to_string());
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
fn legacy_japanese(_bytes: &[u8]) -> Option<String> {
    None
}

/// "0:01:02.34" (ASS), "00:01:02,345" (SRT) or "01:02.345" (VTT) → seconds.
fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (h.parse::<f64>().ok()?, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Removes `{\override}` blocks and turns ASS line breaks into newlines.
/// Returns None for vector drawings (`\p1`), which have no text.
fn clean_ass(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            rest = &rest[open..];
            break;
        };
        let block = &rest[open..open + close];
        if block.contains("\\p1") || block.contains("\\p2") || block.contains("\\p4") {
            return None;
        }
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    Some(out.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " "))
}

/// Removes `<i>`-style tags from SRT and WebVTT text.
fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ")
}

fn parse_ass(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut in_events = false;
    let (mut start_i, mut end_i, mut text_i, mut fields) = (1, 2, 9, 10);
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with('[') {
            in_events = line.eq_ignore_ascii_case("[events]");
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(format) = line.strip_prefix("Format:") {
            let names: Vec<String> = format.split(',').map(|n| n.trim().to_ascii_lowercase()).collect();
            let find = |n: &str| names.iter().position(|x| x == n);
            if let (Some(s), Some(e), Some(t)) = (find("start"), find("end"), find("text")) {
                (start_i, end_i, text_i, fields) = (s, e, t, names.len());
            }
        } else if let Some(body) = line.strip_prefix("Dialogue:") {
            let cols: Vec<&str> = body.splitn(fields, ',').collect();
            if cols.len() < fields || text_i != fields - 1 {
                continue;
            }
            let (Some(start), Some(end)) = (parse_time(cols[start_i]), parse_time(cols[end_i])) else { continue };
            if let Some(text) = clean_ass(cols[text_i]) {
                cues.push(Cue { start, end, text });
            }
        }
    }
    cues
}

fn parse_srt_vtt(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((a, b)) = line.split_once("-->") else { continue };
        // VTT may follow the end time with cue settings ("align:start").
        let b = b.split_whitespace().next().unwrap_or("");
        let (Some(start), Some(end)) = (parse_time(a), parse_time(b)) else { continue };
        let mut body = Vec::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() {
                break;
            }
            body.push(strip_tags(next));
            lines.next();
        }
        cues.push(Cue { start, end, text: body.join("\n") });
    }
    cues
}

/// Parses a subtitle file into cues sorted by time, without empty or repeated lines.
pub fn parse(text: &str) -> Vec<Cue> {
    let is_ass = text.lines().take(50).any(|l| {
        let l = l.trim();
        l.eq_ignore_ascii_case("[script info]") || l.eq_ignore_ascii_case("[events]")
    });
    let mut cues = if is_ass { parse_ass(text) } else { parse_srt_vtt(text) };
    for cue in &mut cues {
        let lines: Vec<&str> = cue.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        cue.text = lines.join("\n");
    }
    cues.retain(|c| !c.text.is_empty());
    cues.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.end.total_cmp(&b.end)));
    // Typesetting often stacks several events with the same text and time.
    cues.dedup_by(|b, a| a.text == b.text && (a.start - b.start).abs() < 0.05);
    cues
}

/// Index of the cue being spoken at `time`, or the last one before it.
pub fn cue_at(cues: &[Cue], time: f64) -> Option<usize> {
    let after = cues.partition_point(|c| c.start <= time + 0.05);
    after.checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASS: &str = "[Script Info]\nTitle: x\n\n[V4+ Styles]\nFormat: Name, Fontname\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:02:06.36,0:02:07.86,Default,,0,0,0,,どうして、{\\i1}こないの{\\i0}？\nDialogue: 0,0:02:04.59,0:02:05.86,Default,,0,0,0,,どうして？\\Nほんとに\nDialogue: 0,0:02:04.59,0:02:05.86,Default,,0,0,0,,どうして？\\Nほんとに\nDialogue: 0,0:00:01.00,0:00:02.00,Sign,,0,0,0,,{\\p1}m 0 0 l 10 10{\\p0}\nComment: 0,0:00:03.00,0:00:04.00,Default,,0,0,0,,note\n";

    #[test]
    fn parses_ass() {
        let cues = parse(ASS);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "どうして？\nほんとに");
        assert!((cues[0].start - 124.59).abs() < 1e-6);
        assert_eq!(cues[1].text, "どうして、こないの？");
        assert!((cues[1].end - 127.86).abs() < 1e-6);
    }

    #[test]
    fn parses_srt_and_vtt() {
        let srt = "1\n00:00:01,000 --> 00:00:02,500\n<i>こんにちは</i>\n世界\n\n2\n00:00:03,000 --> 00:00:04,000\n\n3\n00:00:05,000 --> 00:00:06,000\nさようなら\n";
        let cues = parse(srt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "こんにちは\n世界");
        assert_eq!(cues[1].start, 5.0);
        let vtt = "WEBVTT\n\n01:02.500 --> 01:04.000 align:start\nはい\n";
        let cues = parse(vtt);
        assert_eq!(cues[0].start, 62.5);
        assert_eq!(cues[0].end, 64.0);
    }

    #[test]
    fn decodes_utf16_and_utf8() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in "はい".encode_utf16() {
            bytes.extend(u.to_le_bytes());
        }
        assert_eq!(decode(&bytes), "はい");
        assert_eq!(decode("[Events]".as_bytes()), "[Events]");
        let no_bom: Vec<u8> = "[Script Info]\n".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode(&no_bom), "[Script Info]\n");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn decodes_shift_jis() {
        // "はい" in Shift-JIS.
        assert_eq!(decode(&[0x82, 0xCD, 0x82, 0xA2]), "はい");
    }

    #[test]
    fn finds_current_cue() {
        let cue = |start: f64| Cue { start, end: start + 1.0, text: "x".into() };
        let cues = vec![cue(1.0), cue(5.0), cue(9.0)];
        assert_eq!(cue_at(&cues, 0.5), None);
        assert_eq!(cue_at(&cues, 1.0), Some(0));
        assert_eq!(cue_at(&cues, 7.0), Some(1));
        assert_eq!(cue_at(&cues, 100.0), Some(2));
    }
}
