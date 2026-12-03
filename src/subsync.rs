//! Automatic subtitle sync: lines a subtitle file up with the speech in the audio.
//!
//! Works like ffsubsync, with no extra dependencies:
//!
//! 1. The audio is decoded by a second, headless libmpv core into 8 kHz mono
//!    PCM (`ao=pcm`, untimed, so a 24-minute episode takes about a second).
//! 2. A small energy voice-activity detector turns it into a speech score per
//!    10 ms frame.
//! 3. The subtitle's cues become an on/off signal at the same rate, and the
//!    offset with the best cross-correlation (computed with an FFT) wins.
//!    That is repeated for the usual frame-rate ratios (PAL 25 fps, 24 fps,
//!    NTSC 23.976 fps), which covers linear drift: a subtitle timed for a PAL
//!    release runs 4 % fast and ends up a minute off by the end of an episode.
//! 4. The file is rewritten with `t' = ratio × t + offset`, touching nothing
//!    but the timestamps, so ASS styling and SRT formatting survive.
//!
//! The result is a corrected copy that replaces the track, rather than
//! `sub-delay`/`sub-speed`: those apply to every subtitle at once, while the
//! Japanese line usually sits next to a primary track that is already right.

use std::f64::consts::PI;
use std::io::Read;
use std::path::Path;

/// Analysis rate: one frame every 10 ms.
pub const FRAME_RATE: f64 = 100.0;
/// Sample rate the audio is decoded at.
pub const SAMPLE_RATE: u32 = 8000;
const FRAME_LEN: usize = (SAMPLE_RATE as f64 / FRAME_RATE) as usize;

/// Speed ratios tried, as `new = ratio × old`. 1.0 is first and wins ties.
pub const RATIOS: &[f64] = &[1.0, 25.0 / 23.976, 23.976 / 25.0, 25.0 / 24.0, 24.0 / 25.0, 24.0 / 23.976, 23.976 / 24.0];

/// A different speed must beat 1.0 by this factor, so noise never stretches a good file.
const RATIO_MARGIN: f64 = 1.03;
/// How far apart the correlation peak must stand from the rest (in standard deviations).
const MIN_PEAK_Z: f64 = 5.0;

// ---------------------------------------------------------------- the fit

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    /// Seconds added after scaling.
    pub offset: f64,
    /// Speed factor applied to every timestamp.
    pub ratio: f64,
    /// Normalised correlation at the chosen offset (0..1).
    pub score: f64,
    /// How far the peak stands out from other offsets, in standard deviations.
    pub peak_z: f64,
}

impl Fit {
    pub fn apply(&self, t: f64) -> f64 {
        self.ratio * t + self.offset
    }

    /// Changes nothing worth a new file (under 50 ms, same speed).
    pub fn is_identity(&self) -> bool {
        self.ratio == 1.0 && self.offset.abs() < 0.05
    }

    pub fn is_confident(&self) -> bool {
        self.peak_z >= MIN_PEAK_Z
    }

    /// "PAL → 23.976" style label for a speed change, if any.
    pub fn ratio_label(&self) -> Option<&'static str> {
        let near = |a: f64, b: f64| (self.ratio - a / b).abs() < 1e-9;
        Some(match () {
            _ if near(25.0, 23.976) => "25 → 23.976 fps",
            _ if near(23.976, 25.0) => "23.976 → 25 fps",
            _ if near(25.0, 24.0) => "25 → 24 fps",
            _ if near(24.0, 25.0) => "24 → 25 fps",
            _ if near(24.0, 23.976) => "24 → 23.976 fps",
            _ if near(23.976, 24.0) => "23.976 → 24 fps",
            _ => return None,
        })
    }
}

/// Finds the speed and offset that best line `cues` up with `speech`
/// (one score per frame at [`FRAME_RATE`]). Offsets are searched within
/// ±`max_offset` seconds.
pub fn align(speech: &[f32], cues: &[(f64, f64)], max_offset: f64) -> Option<Fit> {
    if speech.len() < 2 || cues.is_empty() {
        return None;
    }
    let audio = zero_mean(speech.iter().map(|&v| v as f64));
    let audio_norm = norm(&audio);
    if audio_norm == 0.0 {
        return None;
    }
    let max_lag = (max_offset * FRAME_RATE).round() as i64;
    let last_cue = cues.iter().map(|c| c.1).fold(0.0, f64::max);
    let sub_len = (last_cue * RATIOS.iter().cloned().fold(0.0, f64::max) * FRAME_RATE).ceil() as usize + 1;
    let n = (audio.len() + sub_len + max_lag.max(0) as usize).next_power_of_two();

    let mut audio_spec = to_complex(&audio, n);
    fft(&mut audio_spec, false);

    let mut best: Option<Fit> = None;
    for &ratio in RATIOS {
        let subs = zero_mean(subtitle_signal(cues, ratio, sub_len).into_iter());
        let sub_norm = norm(&subs);
        if sub_norm == 0.0 {
            continue;
        }
        let corr = cross_correlate(&audio_spec, &subs, n);
        // corr[lag] = Σ audio[k] · subs[k − lag]; negative lags wrap around.
        let at = |lag: i64| corr[lag.rem_euclid(n as i64) as usize];
        let lags = -max_lag..=max_lag;
        let Some(peak) = lags.clone().max_by(|&a, &b| at(a).total_cmp(&at(b)).then(b.abs().cmp(&a.abs()))) else {
            continue;
        };
        let count = lags.clone().count() as f64;
        let mean = lags.clone().map(at).sum::<f64>() / count;
        let var = lags.map(|l| (at(l) - mean).powi(2)).sum::<f64>() / count;
        let fit = Fit {
            offset: peak as f64 / FRAME_RATE,
            ratio,
            score: at(peak) / (audio_norm * sub_norm),
            peak_z: if var > 0.0 { (at(peak) - mean) / var.sqrt() } else { 0.0 },
        };
        let better = match &best {
            None => true,
            Some(b) if b.ratio == 1.0 => fit.score > b.score * RATIO_MARGIN,
            Some(b) => fit.score > b.score,
        };
        if better {
            best = Some(fit);
        }
    }
    best
}

/// 1.0 while a (scaled) cue is on screen, per frame.
fn subtitle_signal(cues: &[(f64, f64)], ratio: f64, len: usize) -> Vec<f64> {
    let mut out = vec![0.0; len];
    for &(start, end) in cues {
        let a = ((start * ratio * FRAME_RATE).round().max(0.0) as usize).min(len);
        let b = ((end * ratio * FRAME_RATE).round().max(0.0) as usize).min(len);
        for v in &mut out[a..b.max(a)] {
            *v = 1.0;
        }
    }
    out
}

fn zero_mean(values: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut v: Vec<f64> = values.collect();
    let mean = v.iter().sum::<f64>() / v.len().max(1) as f64;
    v.iter_mut().for_each(|x| *x -= mean);
    v
}

fn norm(v: &[f64]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}

fn to_complex(v: &[f64], n: usize) -> Vec<(f64, f64)> {
    let mut out = vec![(0.0, 0.0); n];
    for (o, &x) in out.iter_mut().zip(v) {
        o.0 = x;
    }
    out
}

/// Σ_k a[k] · b[k − lag] for every lag (circular, length `n`).
fn cross_correlate(a_spec: &[(f64, f64)], b: &[f64], n: usize) -> Vec<f64> {
    let mut b_spec = to_complex(b, n);
    fft(&mut b_spec, false);
    // A · conj(B)
    for (bv, av) in b_spec.iter_mut().zip(a_spec) {
        *bv = (av.0 * bv.0 + av.1 * bv.1, av.1 * bv.0 - av.0 * bv.1);
    }
    fft(&mut b_spec, true);
    b_spec.into_iter().map(|c| c.0 / n as f64).collect()
}

/// In-place iterative radix-2 FFT; `data.len()` must be a power of two.
fn fft(data: &mut [(f64, f64)], inverse: bool) {
    let n = data.len();
    debug_assert!(n.is_power_of_two());
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            data.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2;
    while len <= n {
        let angle = sign * 2.0 * PI / len as f64;
        let (wr, wi) = (angle.cos(), angle.sin());
        for chunk in data.chunks_mut(len) {
            let (mut cr, mut ci) = (1.0, 0.0);
            let half = len / 2;
            for k in 0..half {
                let (ar, ai) = chunk[k];
                let (br, bi) = chunk[k + half];
                let (tr, ti) = (br * cr - bi * ci, br * ci + bi * cr);
                chunk[k] = (ar + tr, ai + ti);
                chunk[k + half] = (ar - tr, ai - ti);
                (cr, ci) = (cr * wr - ci * wi, cr * wi + ci * wr);
            }
        }
        len <<= 1;
    }
}

// ---------------------------------------------------------------- speech detection

/// Turns 16-bit mono PCM at [`SAMPLE_RATE`] into one speech score (0..1) per frame.
///
/// Energy after a pre-emphasis filter (which tames bass and most music),
/// on a log scale, normalised between the quiet and loud ends of the file,
/// then smoothed over 100 ms. Crude next to a neural VAD, but correlation over
/// hundreds of lines only needs it to be right more often than not.
pub struct SpeechDetector {
    prev: f64,
    acc: f64,
    filled: usize,
    log_energy: Vec<f32>,
}

impl Default for SpeechDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeechDetector {
    pub fn new() -> Self {
        SpeechDetector { prev: 0.0, acc: 0.0, filled: 0, log_energy: Vec::new() }
    }

    pub fn push(&mut self, samples: &[i16]) {
        for &s in samples {
            let x = s as f64 / 32768.0;
            let y = x - 0.95 * self.prev;
            self.prev = x;
            self.acc += y * y;
            self.filled += 1;
            if self.filled == FRAME_LEN {
                self.log_energy.push((self.acc / FRAME_LEN as f64 + 1e-10).log10() as f32);
                self.acc = 0.0;
                self.filled = 0;
            }
        }
    }

    /// Reads raw little-endian s16 PCM until the end.
    pub fn push_reader(&mut self, mut reader: impl Read) -> std::io::Result<()> {
        let mut buf = vec![0u8; 64 * 1024];
        let mut carry: Option<u8> = None;
        let mut samples = Vec::with_capacity(buf.len() / 2);
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            samples.clear();
            let mut bytes = buf[..n].iter().copied();
            if let Some(lo) = carry.take() {
                if let Some(hi) = bytes.next() {
                    samples.push(i16::from_le_bytes([lo, hi]));
                }
            }
            let rest: Vec<u8> = bytes.collect();
            let mut chunks = rest.chunks_exact(2);
            samples.extend(chunks.by_ref().map(|c| i16::from_le_bytes([c[0], c[1]])));
            carry = chunks.remainder().first().copied();
            self.push(&samples);
        }
    }

    pub fn finish(self) -> Vec<f32> {
        let e = self.log_energy;
        if e.is_empty() {
            return e;
        }
        let mut sorted: Vec<f32> = e.iter().copied().filter(|v| *v > -9.0).collect();
        if sorted.len() < 10 {
            return vec![0.0; e.len()];
        }
        sorted.sort_by(f32::total_cmp);
        let pct = |p: f64| sorted[((sorted.len() - 1) as f64 * p) as usize];
        let (lo, hi) = (pct(0.15), pct(0.95));
        let span = (hi - lo).max(1e-3);
        let raw: Vec<f32> = e.iter().map(|v| ((v - lo) / span).clamp(0.0, 1.0)).collect();
        // 100 ms moving average: syllables and the gaps between them count as one stretch.
        let w = 5usize;
        (0..raw.len())
            .map(|i| {
                let a = i.saturating_sub(w);
                let b = (i + w + 1).min(raw.len());
                raw[a..b].iter().sum::<f32>() / (b - a) as f32
            })
            .collect()
    }
}

// ---------------------------------------------------------------- subtitle files

#[derive(Debug, Clone, Copy, PartialEq)]
struct Stamp {
    hour_digits: usize,
    has_hours: bool,
    sep: u8,
    frac_digits: usize,
}

impl Stamp {
    fn format(&self, seconds: f64) -> String {
        let scale = 10u64.pow(self.frac_digits as u32);
        let total = (seconds.max(0.0) * scale as f64).round() as u64;
        let frac = total % scale;
        let secs = total / scale;
        let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
        let mut out = String::new();
        if self.has_hours || h > 0 {
            out.push_str(&format!("{h:0w$}:", w = self.hour_digits.max(1)));
            out.push_str(&format!("{m:02}:{s:02}"));
        } else {
            out.push_str(&format!("{m:02}:{s:02}"));
        }
        out.push(self.sep as char);
        out.push_str(&format!("{frac:0w$}", w = self.frac_digits));
        out
    }
}

/// Parses "H:MM:SS.cc", "HH:MM:SS,mmm" or "MM:SS.mmm" (surrounding spaces allowed).
fn parse_stamp(text: &[u8]) -> Option<(f64, Stamp)> {
    let t = trim(text);
    let sep_at = t.iter().rposition(|&b| b == b'.' || b == b',')?;
    let (clock, frac) = (&t[..sep_at], &t[sep_at + 1..]);
    if frac.is_empty() || !frac.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let parts: Vec<&[u8]> = clock.split(|&b| b == b':').collect();
    if parts.iter().any(|p| p.is_empty() || !p.iter().all(u8::is_ascii_digit)) {
        return None;
    }
    let num = |p: &[u8]| std::str::from_utf8(p).ok()?.parse::<f64>().ok();
    let (h, m, s, hour_digits, has_hours) = match parts.as_slice() {
        [h, m, s] => (num(h)?, num(m)?, num(s)?, h.len(), true),
        [m, s] => (0.0, num(m)?, num(s)?, 0, false),
        _ => return None,
    };
    let f = num(frac)? / 10f64.powi(frac.len() as i32);
    let stamp = Stamp { hour_digits, has_hours, sep: t[sep_at], frac_digits: frac.len() };
    Some((h * 3600.0 + m * 60.0 + s + f, stamp))
}

fn trim(mut t: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = t {
        if first.is_ascii_whitespace() {
            t = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = t {
        if last.is_ascii_whitespace() {
            t = rest;
        } else {
            break;
        }
    }
    t
}

/// A text subtitle file, kept as bytes so unknown encodings (Shift-JIS…)
/// pass through untouched: only ASCII timestamps are read and rewritten.
#[derive(Debug, Clone)]
pub struct SubtitleFile {
    bytes: Vec<u8>,
    /// (byte range, seconds, format) of every timestamp.
    stamps: Vec<(std::ops::Range<usize>, f64, Stamp)>,
    /// Cues used for alignment: dialogue only, signs and drawings left out.
    pub cues: Vec<(f64, f64)>,
}

/// Supported by extension; anything else (image subtitles, embedded tracks) is left alone.
pub fn is_supported(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "srt" | "ass" | "ssa" | "vtt")
}

impl SubtitleFile {
    pub fn parse(raw: &[u8]) -> Option<SubtitleFile> {
        let bytes = decode(raw);
        let mut file = SubtitleFile { bytes, stamps: Vec::new(), cues: Vec::new() };
        let is_ass = find(&file.bytes, b"[Events]").is_some() || find(&file.bytes, b"\nDialogue:").is_some();
        if is_ass {
            file.scan_ass();
        } else {
            file.scan_srt();
        }
        (!file.stamps.is_empty()).then_some(file)
    }

    fn lines(&self) -> Vec<std::ops::Range<usize>> {
        let mut out = Vec::new();
        let mut start = 0;
        for (i, &b) in self.bytes.iter().enumerate() {
            if b == b'\n' {
                out.push(start..i);
                start = i + 1;
            }
        }
        out.push(start..self.bytes.len());
        out
    }

    fn scan_srt(&mut self) {
        for line in self.lines() {
            let text = &self.bytes[line.clone()];
            let Some(arrow) = find(text, b"-->") else { continue };
            let left = line.start..line.start + arrow;
            let right_all = line.start + arrow + 3..line.end;
            let rb = &self.bytes[right_all.clone()];
            // Skip leading spaces, then the stamp runs up to the next space (VTT cue settings follow).
            let lead = rb.iter().take_while(|b| b.is_ascii_whitespace()).count();
            let len = rb[lead..].iter().take_while(|b| !b.is_ascii_whitespace()).count();
            let right = right_all.start + lead..right_all.start + lead + len;
            let (Some((a, sa)), Some((b, sb))) =
                (parse_stamp(&self.bytes[left.clone()]), parse_stamp(&self.bytes[right.clone()]))
            else {
                continue;
            };
            let left = trimmed_range(&self.bytes, left);
            self.stamps.push((left, a, sa));
            self.stamps.push((right, b, sb));
            if b > a {
                self.cues.push((a, b));
            }
        }
    }

    fn scan_ass(&mut self) {
        let (mut start_idx, mut end_idx, mut text_idx) = (1usize, 2usize, 9usize);
        let mut in_events = false;
        for line in self.lines() {
            let text = &self.bytes[line.clone()];
            let t = trim(text);
            if t.starts_with(b"[") {
                in_events = t.eq_ignore_ascii_case(b"[Events]");
                continue;
            }
            if in_events && t.starts_with(b"Format:") {
                let fields: Vec<Vec<u8>> = t[7..].split(|&b| b == b',').map(|f| trim(f).to_ascii_lowercase()).collect();
                let pos = |name: &[u8]| fields.iter().position(|f| f == name);
                start_idx = pos(b"start").unwrap_or(1);
                end_idx = pos(b"end").unwrap_or(2);
                text_idx = pos(b"text").unwrap_or(fields.len().saturating_sub(1));
                continue;
            }
            let lead = text.len() - text.iter().skip_while(|b| b.is_ascii_whitespace()).count();
            let body = &text[lead..];
            let (is_dialogue, prefix) = if body.starts_with(b"Dialogue:") {
                (true, 9)
            } else if body.starts_with(b"Comment:") {
                (false, 8)
            } else {
                continue;
            };
            // Field ranges up to (not including) the text field, which may contain commas.
            let base = line.start + lead + prefix;
            let mut ranges = Vec::new();
            let mut field_start = base;
            for (i, &b) in self.bytes[base..line.end].iter().enumerate() {
                if ranges.len() == text_idx {
                    break;
                }
                if b == b',' {
                    ranges.push(field_start..base + i);
                    field_start = base + i + 1;
                }
            }
            let text_field = &self.bytes[field_start.min(line.end)..line.end];
            let (Some(sr), Some(er)) = (ranges.get(start_idx).cloned(), ranges.get(end_idx).cloned()) else {
                continue;
            };
            let (Some((a, sa)), Some((b, sb))) =
                (parse_stamp(&self.bytes[sr.clone()]), parse_stamp(&self.bytes[er.clone()]))
            else {
                continue;
            };
            self.stamps.push((trimmed_range(&self.bytes, sr), a, sa));
            self.stamps.push((trimmed_range(&self.bytes, er), b, sb));
            let sign = [&b"\\pos("[..], b"\\move(", b"\\p1", b"\\clip("].iter().any(|k| find(text_field, k).is_some());
            if is_dialogue && b > a && !sign {
                self.cues.push((a, b));
            }
        }
    }

    /// The file with every timestamp mapped through `fit`.
    pub fn rewrite(&self, fit: &Fit) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.bytes.len() + 64);
        let mut at = 0;
        for (range, seconds, stamp) in &self.stamps {
            out.extend_from_slice(&self.bytes[at..range.start]);
            out.extend_from_slice(stamp.format(fit.apply(*seconds)).as_bytes());
            at = range.end;
        }
        out.extend_from_slice(&self.bytes[at..]);
        out
    }
}

fn trimmed_range(bytes: &[u8], r: std::ops::Range<usize>) -> std::ops::Range<usize> {
    let s = &bytes[r.clone()];
    let lead = s.iter().take_while(|b| b.is_ascii_whitespace()).count();
    let tail = s.iter().rev().take_while(|b| b.is_ascii_whitespace()).count();
    r.start + lead..(r.end - tail).max(r.start + lead)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// UTF-16 (with a BOM) becomes UTF-8; anything else stays as it is.
fn decode(raw: &[u8]) -> Vec<u8> {
    let utf16 = |be: bool| {
        let units = raw[2..].chunks_exact(2).map(|c| {
            if be {
                u16::from_be_bytes([c[0], c[1]])
            } else {
                u16::from_le_bytes([c[0], c[1]])
            }
        });
        let mut s = String::from('\u{FEFF}');
        s.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')));
        s.into_bytes()
    };
    match raw {
        [0xFF, 0xFE, ..] => utf16(false),
        [0xFE, 0xFF, ..] => utf16(true),
        _ => raw.to_vec(),
    }
}

// ---------------------------------------------------------------- audio

/// Decodes the audio of `media` (track `aid`, or mpv's default) and returns
/// its speech scores. Blocking: run it off the main thread. `scratch` is a
/// temporary file for the PCM, removed afterwards.
#[cfg(target_os = "macos")]
pub fn analyze_audio(media: &str, aid: Option<i64>, scratch: &Path) -> Result<Vec<f32>, String> {
    use crate::mpv::{Event, Mpv};

    let _ = std::fs::remove_file(scratch);
    let mpv = Mpv::create().map_err(|e| e.to_string())?;
    let scratch_str = scratch.to_string_lossy().into_owned();
    let rate = SAMPLE_RATE.to_string();
    let aid = aid.map(|a| a.to_string()).unwrap_or_else(|| "auto".into());
    let options: &[(&str, &str)] = &[
        ("config", "no"),
        ("terminal", "no"),
        ("load-scripts", "no"),
        ("ytdl", "no"),
        ("osc", "no"),
        ("input-default-bindings", "no"),
        ("resume-playback", "no"),
        ("save-position-on-quit", "no"),
        ("vid", "no"),
        ("sid", "no"),
        ("aid", &aid),
        ("vo", "null"),
        ("ao", "pcm"),
        ("ao-pcm-file", &scratch_str),
        ("ao-pcm-waveheader", "no"),
        ("audio-format", "s16"),
        ("audio-samplerate", &rate),
        ("audio-channels", "mono"),
        ("audio-display", "no"),
        ("untimed", "yes"),
        ("idle", "no"),
        ("keep-open", "no"),
    ];
    for (k, v) in options {
        mpv.set_option(k, v).map_err(|e| e.to_string())?;
    }
    mpv.initialize().map_err(|e| e.to_string())?;
    mpv.command(&["loadfile", media]).map_err(|e| e.to_string())?;
    let mut ok = false;
    loop {
        match mpv.wait_event(5.0) {
            Some(Event::EndFile { reason, .. }) => {
                ok = reason == crate::mpv::EndReason::Eof;
                break;
            }
            Some(Event::Shutdown) => break,
            _ => {}
        }
    }
    mpv.terminate();
    let result = if ok {
        std::fs::File::open(scratch).map_err(|e| e.to_string()).and_then(|f| {
            let mut det = SpeechDetector::new();
            det.push_reader(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
            Ok(det.finish())
        })
    } else {
        Err("could not decode the audio".into())
    };
    let _ = std::fs::remove_file(scratch);
    result
}

/// Everything after the audio: parse, align, rewrite. `None` if the file
/// has no timestamps; `Err` if no confident fit was found.
pub fn sync_file(speech: &[f32], raw: &[u8]) -> Option<Result<(Fit, Vec<u8>), Fit>> {
    let file = SubtitleFile::parse(raw)?;
    let duration = speech.len() as f64 / FRAME_RATE;
    let max_offset = (duration / 2.0).clamp(30.0, 300.0);
    let fit = align(speech, &file.cues, max_offset)?;
    if !fit.is_confident() {
        return Some(Err(fit));
    }
    let out = file.rewrite(&fit);
    Some(Ok((fit, out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small deterministic PRNG so tests need no dependencies.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// Cues like a 24-minute episode: 1.5–4 s lines with 0.3–6 s gaps.
    fn episode_cues(rng: &mut Rng, minutes: f64) -> Vec<(f64, f64)> {
        let mut cues = Vec::new();
        let mut t = 5.0;
        while t < minutes * 60.0 {
            let len = 1.5 + 2.5 * rng.next();
            cues.push((t, t + len));
            t += len + 0.3 + 5.7 * rng.next() * rng.next();
        }
        cues
    }

    /// Speech that matches `truth`, with noise, missed lines and unsubtitled chatter.
    fn speech_for(truth: &[(f64, f64)], seconds: f64, rng: &mut Rng) -> Vec<f32> {
        let n = (seconds * FRAME_RATE) as usize;
        let mut s: Vec<f32> = (0..n).map(|_| 0.35 * rng.next() as f32).collect();
        for &(a, b) in truth {
            if rng.next() < 0.15 {
                continue; // line the VAD misses (music, whispering)
            }
            let (a, b) = ((a * FRAME_RATE) as usize, ((b * FRAME_RATE) as usize).min(n));
            for v in &mut s[a.min(n)..b] {
                *v = 0.5 + 0.5 * rng.next() as f32;
            }
        }
        for _ in 0..40 {
            let a = (rng.next() * n as f64) as usize;
            for v in s.iter_mut().skip(a).take(150) {
                *v = 0.9;
            }
        }
        s
    }

    fn shifted(cues: &[(f64, f64)], ratio: f64, offset: f64) -> Vec<(f64, f64)> {
        cues.iter().map(|&(a, b)| (a * ratio + offset, b * ratio + offset)).collect()
    }

    #[test]
    fn fft_round_trip_and_correlation() {
        let mut v: Vec<(f64, f64)> = (0..16).map(|i| (i as f64, 0.0)).collect();
        let orig = v.clone();
        fft(&mut v, false);
        fft(&mut v, true);
        for (a, b) in v.iter().zip(&orig) {
            assert!((a.0 / 16.0 - b.0).abs() < 1e-9 && (a.1 / 16.0).abs() < 1e-9);
        }
        // a is b delayed by 3 → peak at lag 3.
        let b = [0.0, 1.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let a = [0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 0.0, 0.0];
        let mut spec = to_complex(&a, 16);
        fft(&mut spec, false);
        let c = cross_correlate(&spec, &b, 16);
        let peak = (0..16).max_by(|&x, &y| c[x].total_cmp(&c[y])).unwrap();
        assert_eq!(peak, 3);
        assert!((c[3] - 5.0).abs() < 1e-9);
    }

    #[test]
    fn finds_a_constant_offset() {
        let mut rng = Rng(7);
        let truth = episode_cues(&mut rng, 24.0);
        let speech = speech_for(&truth, 24.0 * 60.0 + 20.0, &mut rng);
        for offset in [-12.34, -0.5, 2.5, 47.0] {
            let subs = shifted(&truth, 1.0, -offset); // the file is `offset` early
            let fit = align(&speech, &subs, 120.0).unwrap();
            assert_eq!(fit.ratio, 1.0, "offset {offset}: {fit:?}");
            assert!((fit.offset - offset).abs() <= 0.02, "offset {offset}: {fit:?}");
            assert!(fit.is_confident(), "{fit:?}");
        }
    }

    #[test]
    fn corrects_pal_speedup_with_an_offset() {
        let mut rng = Rng(42);
        let truth = episode_cues(&mut rng, 24.0);
        let speech = speech_for(&truth, 24.0 * 60.0 + 20.0, &mut rng);
        // A subtitle timed for the 25 fps PAL release (4 % faster), also 1.2 s late.
        let pal = 23.976 / 25.0;
        let subs = shifted(&truth, pal, 1.2);
        let fit = align(&speech, &subs, 120.0).unwrap();
        assert!((fit.ratio - 25.0 / 23.976).abs() < 1e-9, "{fit:?}");
        assert_eq!(fit.ratio_label(), Some("25 → 23.976 fps"));
        // Mapping back must land every cue within a frame of where it belongs.
        for (sub, real) in subs.iter().zip(&truth) {
            assert!((fit.apply(sub.0) - real.0).abs() < 0.03, "{} vs {}", fit.apply(sub.0), real.0);
        }
        // And the other way: NTSC-timed subs on a PAL video.
        let subs = shifted(&truth, 25.0 / 23.976, -3.0);
        let fit = align(&speech, &subs, 120.0).unwrap();
        assert!((fit.ratio - 23.976 / 25.0).abs() < 1e-9, "{fit:?}");
    }

    #[test]
    fn synced_subtitles_are_left_alone() {
        let mut rng = Rng(3);
        let truth = episode_cues(&mut rng, 20.0);
        let speech = speech_for(&truth, 20.0 * 60.0, &mut rng);
        let fit = align(&speech, &truth, 120.0).unwrap();
        assert!(fit.is_identity(), "{fit:?}");
    }

    #[test]
    fn unrelated_audio_is_not_confident() {
        let mut rng = Rng(11);
        let truth = episode_cues(&mut rng, 20.0);
        let other = episode_cues(&mut Rng(999), 20.0);
        let speech = speech_for(&other, 20.0 * 60.0, &mut rng);
        let fit = align(&speech, &truth, 120.0).unwrap();
        assert!(!fit.is_confident(), "{fit:?}");
    }

    #[test]
    fn parses_and_rewrites_srt() {
        let srt = b"1\r\n00:00:01,000 --> 00:00:02,500\r\nHello\r\n\r\n2\r\n00:59:59,990 --> 01:00:01,000\r\nBye\r\n";
        let file = SubtitleFile::parse(srt).unwrap();
        assert_eq!(file.cues, vec![(1.0, 2.5), (3599.99, 3601.0)]);
        let fit = Fit { offset: 0.5, ratio: 1.0, score: 1.0, peak_z: 10.0 };
        let out = String::from_utf8(file.rewrite(&fit)).unwrap();
        assert_eq!(
            out,
            "1\r\n00:00:01,500 --> 00:00:03,000\r\nHello\r\n\r\n2\r\n01:00:00,490 --> 01:00:01,500\r\nBye\r\n"
        );
        // Negative times clamp to zero.
        let back = Fit { offset: -2.0, ..fit };
        assert!(String::from_utf8(file.rewrite(&back)).unwrap().contains("00:00:00,000 --> 00:00:00,500"));
    }

    #[test]
    fn parses_vtt_with_cue_settings() {
        let vtt = b"WEBVTT\n\n00:01.000 --> 00:04.000 line:90%\nHi\n\n01:02:03.000 --> 01:02:04.000\nThere\n";
        let file = SubtitleFile::parse(vtt).unwrap();
        assert_eq!(file.cues, vec![(1.0, 4.0), (3723.0, 3724.0)]);
        let fit = Fit { offset: 0.0, ratio: 2.0, score: 1.0, peak_z: 10.0 };
        let out = String::from_utf8(file.rewrite(&fit)).unwrap();
        assert!(out.contains("00:02.000 --> 00:08.000 line:90%\n"), "{out}");
        assert!(out.contains("02:04:06.000 --> 02:04:08.000"), "{out}");
    }

    #[test]
    fn parses_and_rewrites_ass_keeping_text_and_skipping_signs() {
        let ass = "[Script Info]\nTitle: x\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
                   Dialogue: 0,0:00:16.78,0:00:20.48,Default,,0,0,0,,こんにちは、世界\n\
                   Dialogue: 0,0:00:21.00,0:00:23.00,Sign,,0,0,0,,{\\pos(10,10)}看板\n\
                   Comment: 0,0:00:30.00,0:00:31.00,Default,,0,0,0,,note\n";
        let file = SubtitleFile::parse(ass.as_bytes()).unwrap();
        assert_eq!(file.cues, vec![(16.78, 20.48)]);
        let fit = Fit { offset: -0.5, ratio: 25.0 / 23.976, score: 1.0, peak_z: 10.0 };
        let out = String::from_utf8(file.rewrite(&fit)).unwrap();
        assert!(out.contains("Dialogue: 0,0:00:17.00,0:00:20.85,Default,,0,0,0,,こんにちは、世界\n"), "{out}");
        assert!(out.contains("Comment: 0,0:00:30.78,0:00:31.82,"), "{out}");
        assert!(out.starts_with("[Script Info]\nTitle: x\n"));
    }

    #[test]
    fn reads_utf16_ass_like_jimaku_serves() {
        let text = "[Events]\r\nFormat: Layer, Start, End, Style, Actor, MarginL, MarginR, MarginV, Effect, Text\r\nDialogue: 0,0:00:01.00,0:00:02.00,op,,0,0,0,,歌\r\n";
        let mut raw = vec![0xFF, 0xFE];
        raw.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let file = SubtitleFile::parse(&raw).unwrap();
        assert_eq!(file.cues, vec![(1.0, 2.0)]);
        let out = file.rewrite(&Fit { offset: 1.0, ratio: 1.0, score: 1.0, peak_z: 10.0 });
        let out = String::from_utf8(out).unwrap();
        assert!(out.starts_with('\u{FEFF}'));
        assert!(out.contains("0:00:02.00,0:00:03.00,op,,0,0,0,,歌"));
    }

    #[test]
    fn detector_tracks_loud_stretches() {
        let mut det = SpeechDetector::new();
        let rate = SAMPLE_RATE as usize;
        let mut pcm = Vec::new();
        for second in 0..20 {
            let loud = second % 4 == 1;
            for i in 0..rate {
                let t = i as f64 / rate as f64;
                let amp = if loud { 8000.0 } else { 60.0 };
                pcm.push((amp * (2.0 * PI * 700.0 * t).sin()) as i16);
            }
        }
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        det.push_reader(&bytes[..]).unwrap();
        let s = det.finish();
        assert_eq!(s.len(), 2000);
        assert!(s[150] > 0.9 && s[50] < 0.1 && s[250] < 0.1, "{} {} {}", s[50], s[150], s[250]);
    }

    /// End to end on a real file:
    /// `VEGA_SYNC_MEDIA=video.mkv VEGA_SYNC_SUB=late.srt [VEGA_SYNC_OUT=fixed.srt] cargo test real_file -- --ignored --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn real_file() {
        let (Ok(media), Ok(sub)) = (std::env::var("VEGA_SYNC_MEDIA"), std::env::var("VEGA_SYNC_SUB")) else {
            eprintln!("set VEGA_SYNC_MEDIA and VEGA_SYNC_SUB");
            return;
        };
        let started = std::time::Instant::now();
        let scratch = std::env::temp_dir().join(format!("vega-subsync-test-{}.pcm", std::process::id()));
        let speech = analyze_audio(&media, None, &scratch).unwrap();
        let decoded = started.elapsed();
        let raw = std::fs::read(&sub).unwrap();
        let result = sync_file(&speech, &raw).expect("no timestamps");
        eprintln!(
            "audio {:.1} s analysed in {decoded:?}, total {:?}",
            speech.len() as f64 / FRAME_RATE,
            started.elapsed()
        );
        match result {
            Ok((fit, out)) => {
                eprintln!("{fit:?} {:?}", fit.ratio_label());
                if let Ok(path) = std::env::var("VEGA_SYNC_OUT") {
                    std::fs::write(path, out).unwrap();
                }
            }
            Err(fit) => panic!("not confident: {fit:?}"),
        }
    }

    #[test]
    fn supported_extensions() {
        assert!(is_supported(Path::new("/x/a.ASS")));
        assert!(is_supported(Path::new("a.srt")));
        assert!(!is_supported(Path::new("a.sup")));
        assert!(!is_supported(Path::new("a")));
    }
}
