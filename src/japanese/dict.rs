//! JMdict (EDRDG, CC BY-SA 4.0): downloaded once, converted to a compact
//! tab-separated file, then loaded into memory only while the study line is on.

use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::deinflect::{deinflect, pos_class};
pub use super::kanji::Kanjidic;
use super::romaji::to_hiragana;

pub const SOURCE_URL: &str = "https://www.edrdg.org/pub/Nihongo/JMdict_e.gz";
pub const ATTRIBUTION: &str = "JMdict © EDRDG, CC BY-SA 4.0";
const FILE_NAME: &str = "jmdict-v2.tsv";
/// Older conversions, removed once the current one is in place.
const OLD_FILES: &[&str] = &["jmdict-v1.tsv"];
const MAX_LOOKUP_CHARS: usize = 16;
const MAX_ENTRIES: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sense {
    pub pos: Vec<String>,
    pub glosses: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kanji: Vec<String>,
    pub readings: Vec<String>,
    pub common: bool,
    pub senses: Vec<Sense>,
    /// Approximate frequency rank from JMdict's `nfXX` tags (nf01 = top 500 words).
    pub rank: Option<u32>,
}

impl Entry {
    fn parse(line: &str) -> Option<Entry> {
        let mut cols = line.split('\t');
        let split = |s: &str| s.split(';').filter(|x| !x.is_empty()).map(str::to_owned).collect::<Vec<_>>();
        let kanji = split(cols.next()?);
        let readings = split(cols.next()?);
        let common = cols.next()? == "C";
        let senses = cols
            .next()?
            .split('\x1f')
            .filter_map(|s| {
                let (pos, glosses) = s.split_once('\x1e')?;
                Some(Sense {
                    pos: pos.split(',').filter(|p| !p.is_empty()).map(str::to_owned).collect(),
                    glosses: glosses.to_owned(),
                })
            })
            .collect();
        let rank = cols.next().and_then(|n| n.parse::<u32>().ok()).filter(|n| *n > 0).map(|n| n * 500);
        Some(Entry { kanji, readings, common, senses, rank })
    }

    fn classes(&self) -> u16 {
        self.senses.iter().flat_map(|s| &s.pos).fold(0, |acc, p| acc | pos_class(p))
    }

    /// The written form that best matches what was looked up.
    pub fn headword<'a>(&'a self, looked_up: &'a str) -> &'a str {
        self.kanji
            .iter()
            .chain(&self.readings)
            .find(|k| *k == looked_up)
            .or_else(|| self.kanji.first())
            .or_else(|| self.readings.first())
            .map(String::as_str)
            .unwrap_or(looked_up)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Number of characters of the looked-up text the match covers.
    pub length: usize,
    pub surface: String,
    pub base: String,
    pub reasons: Vec<&'static str>,
    pub entries: Vec<Entry>,
}

pub struct Dictionary {
    text: String,
    lines: Vec<(u32, u32)>,
    index: Vec<(Box<str>, u32)>,
    /// KANJIDIC2 data, for the kanji breakdown (empty if it isn't installed).
    pub kanji: Kanjidic,
}

impl Dictionary {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("jmdict").join(FILE_NAME)
    }

    pub fn is_installed(data_dir: &Path) -> bool {
        Self::path(data_dir).is_file() && Kanjidic::path(data_dir).is_file()
    }

    pub fn load(data_dir: &Path) -> io::Result<Self> {
        let mut dict = Self::from_tsv(fs::read_to_string(Self::path(data_dir))?);
        match fs::read_to_string(Kanjidic::path(data_dir)) {
            Ok(text) => dict.kanji = Kanjidic::from_tsv(&text),
            Err(e) => eprintln!("vega: kanji data unavailable: {e}"),
        }
        Ok(dict)
    }

    pub fn from_tsv(text: String) -> Self {
        let mut lines = Vec::new();
        let mut index = Vec::new();
        let mut start = 0usize;
        for line in text.split_inclusive('\n') {
            let body = line.trim_end_matches('\n');
            let id = lines.len() as u32;
            lines.push((start as u32, body.len() as u32));
            let mut cols = body.splitn(3, '\t');
            let keys = [cols.next().unwrap_or(""), cols.next().unwrap_or("")];
            for key in keys.iter().flat_map(|c| c.split(';')).filter(|k| !k.is_empty()) {
                index.push((Box::from(key), id));
            }
            start += line.len();
        }
        index.sort_unstable();
        index.dedup();
        Dictionary { text, lines, index, kanji: Kanjidic::default() }
    }

    fn line(&self, id: u32) -> &str {
        let (start, len) = self.lines[id as usize];
        &self.text[start as usize..(start + len) as usize]
    }

    fn ids<'a>(&'a self, key: &'a str) -> impl Iterator<Item = u32> + 'a {
        let first = self.index.partition_point(|(k, _)| &**k < key);
        self.index[first..].iter().take_while(move |(k, _)| &**k == key).map(|(_, id)| *id)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Longest dictionary word at the start of `text`, after undoing conjugation.
    pub fn lookup(&self, text: &str) -> Option<Match> {
        let chars: Vec<char> = text.chars().take(MAX_LOOKUP_CHARS).collect();
        for length in (1..=chars.len()).rev() {
            let surface: String = chars[..length].iter().collect();
            let mut found: Vec<(u32, Entry, Vec<&'static str>, String)> = Vec::new();
            let mut seen = HashSet::new();
            let candidates = deinflect(&surface);
            let mut variants: Vec<(String, u16, Vec<&'static str>)> =
                candidates.iter().map(|c| (c.term.clone(), c.types, c.reasons.clone())).collect();
            let hira = to_hiragana(&surface);
            if hira != surface {
                variants.push((hira, 0, Vec::new()));
            }
            for (term, types, reasons) in &variants {
                for id in self.ids(term) {
                    if seen.contains(&id) {
                        continue;
                    }
                    let Some(entry) = Entry::parse(self.line(id)) else { continue };
                    if *types != 0 && entry.classes() & types == 0 {
                        continue;
                    }
                    seen.insert(id);
                    found.push((id, entry, reasons.clone(), term.clone()));
                }
            }
            if found.is_empty() {
                continue;
            }
            // Fewest conjugation steps, then common words, then entries where the
            // match is a main spelling (行って → 行く, not the rare 行る for やる).
            found.sort_by_key(|(id, entry, reasons, term)| {
                let primary = entry.kanji.first() == Some(term) || entry.readings.first() == Some(term);
                (reasons.len(), !entry.common, !primary, *id)
            });
            let (_, _, reasons, base) = found[0].clone();
            return Some(Match {
                length,
                surface,
                base,
                reasons,
                entries: found.into_iter().take(MAX_ENTRIES).map(|(_, e, _, _)| e).collect(),
            });
        }
        None
    }
}

/// Downloads JMdict and KANJIDIC2 (whichever is missing) and writes the compact
/// files. Blocking; run off the main thread.
pub fn install(data_dir: &Path) -> Result<(), String> {
    let target = Dictionary::path(data_dir);
    if !target.is_file() {
        fetch_converted(SOURCE_URL, &target, 1000, |r, out| convert(r, out))?;
        let dir = target.parent().ok_or("bad path")?;
        for old in OLD_FILES {
            let _ = fs::remove_file(dir.join(old));
        }
    }
    let kanji = Kanjidic::path(data_dir);
    if !kanji.is_file() {
        // The kanji breakdown is a nicety: without it words still look up.
        if let Err(e) = fetch_converted(super::kanji::SOURCE_URL, &kanji, 1000, |r, out| super::kanji::convert(r, out))
        {
            eprintln!("vega: could not install kanji data: {e}");
        }
    }
    Ok(())
}

/// Downloads a gzipped EDRDG file and converts it into `target`.
pub(super) fn fetch_converted(
    url: &str,
    target: &Path,
    min_entries: usize,
    convert: impl FnOnce(BufReader<std::process::ChildStdout>, &Path) -> io::Result<usize>,
) -> Result<(), String> {
    let dir = target.parent().ok_or("bad path")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("download");
    let gz = dir.join(format!("{name}.gz.part"));
    let status = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--retry", "2", "-o"])
        .arg(&gz)
        .arg(url)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        let _ = fs::remove_file(&gz);
        return Err(format!("download failed ({status})"));
    }
    let mut child =
        Command::new("/usr/bin/gunzip").arg("-c").arg(&gz).stdout(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().ok_or("gunzip produced no output")?;
    let part = dir.join(format!("{name}.part"));
    let written = convert(BufReader::new(stdout), &part);
    let unpacked = child.wait().map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&gz);
    let count = written.map_err(|e| e.to_string())?;
    if !unpacked.success() || count < min_entries {
        let _ = fs::remove_file(&part);
        return Err("the dictionary download was incomplete".into());
    }
    fs::rename(&part, target).map_err(|e| e.to_string())
}

pub(super) fn tag_text<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let rest = line.strip_prefix(open.as_str())?;
    let start = rest.find('>')? + 1;
    let end = rest.rfind("</")?;
    (start <= end).then(|| &rest[start..end])
}

pub(super) fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn clean(s: &str) -> String {
    unescape(s).replace(['\t', '\n', ';', '\x1e', '\x1f'], " ")
}

/// Converts JMdict XML into one line per entry:
/// `kanji;… \t readings;… \t C|- \t pos,…\x1egloss; gloss\x1f… \t nf`, where `nf`
/// is the best `nfXX` frequency band (0 when unranked). Returns the entry count.
pub fn convert(reader: impl BufRead, out: &Path) -> io::Result<usize> {
    let mut w = BufWriter::new(fs::File::create(out)?);
    let mut count = 0;
    let (mut kanji, mut readings, mut senses) = (Vec::<String>::new(), Vec::<String>::new(), Vec::<String>::new());
    let mut common = false;
    let mut nf = 0u32;
    let (mut pos, mut last_pos, mut glosses) = (Vec::<String>::new(), Vec::<String>::new(), Vec::<String>::new());
    for line in reader.lines() {
        let line = line?;
        let line = line.trim();
        if line == "<entry>" {
            kanji.clear();
            readings.clear();
            senses.clear();
            last_pos.clear();
            common = false;
            nf = 0;
        } else if let Some(k) = tag_text(line, "keb") {
            kanji.push(clean(k));
        } else if let Some(r) = tag_text(line, "reb") {
            readings.push(clean(r));
        } else if let Some(p) = tag_text(line, "ke_pri").or_else(|| tag_text(line, "re_pri")) {
            common |= matches!(p, "news1" | "ichi1" | "spec1" | "spec2" | "gai1");
            if let Some(band) = p.strip_prefix("nf").and_then(|n| n.parse::<u32>().ok()) {
                nf = if nf == 0 { band } else { nf.min(band) };
            }
        } else if line == "<sense>" {
            pos.clear();
            glosses.clear();
        } else if let Some(p) = tag_text(line, "pos") {
            pos.push(p.trim_start_matches('&').trim_end_matches(';').to_owned());
        } else if let Some(g) = tag_text(line, "gloss") {
            glosses.push(clean(g));
        } else if line == "</sense>" {
            if pos.is_empty() {
                pos.clone_from(&last_pos);
            } else {
                last_pos.clone_from(&pos);
            }
            if !glosses.is_empty() {
                senses.push(format!("{}\x1e{}", pos.join(","), glosses.join("; ")));
            }
        } else if line == "</entry>" && !senses.is_empty() {
            writeln!(
                w,
                "{}\t{}\t{}\t{}\t{}",
                kanji.join(";"),
                readings.join(";"),
                if common { "C" } else { "-" },
                senses.join("\x1f"),
                nf
            )?;
            count += 1;
        }
    }
    w.flush()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<JMdict>
<entry>
<ent_seq>1358280</ent_seq>
<k_ele>
<keb>食べる</keb>
<ke_pri>ichi1</ke_pri>
<ke_pri>nf03</ke_pri>
</k_ele>
<r_ele>
<reb>たべる</reb>
</r_ele>
<sense>
<pos>&v1;</pos>
<pos>&vt;</pos>
<gloss>to eat</gloss>
</sense>
<sense>
<gloss>to live on (e.g. a salary)</gloss>
<gloss>to subsist on</gloss>
</sense>
</entry>
<entry>
<ent_seq>1</ent_seq>
<k_ele>
<keb>食</keb>
</k_ele>
<r_ele>
<reb>しょく</reb>
</r_ele>
<sense>
<pos>&n;</pos>
<gloss>food &amp; drink</gloss>
</sense>
</entry>
<entry>
<ent_seq>2</ent_seq>
<r_ele>
<reb>ラーメン</reb>
</r_ele>
<sense>
<pos>&n;</pos>
<gloss>ramen</gloss>
</sense>
</entry>
</JMdict>
"#;

    fn sample() -> Dictionary {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("vega-jmdict-test-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let out = dir.join("sample.tsv");
        assert_eq!(convert(SAMPLE.as_bytes(), &out).unwrap(), 3);
        let dict = Dictionary::from_tsv(fs::read_to_string(&out).unwrap());
        let _ = fs::remove_dir_all(&dir);
        dict
    }

    #[test]
    fn converts_and_inherits_pos() {
        let d = sample();
        assert_eq!(d.len(), 3);
        let m = d.lookup("食べる").unwrap();
        let e = &m.entries[0];
        assert!(e.common);
        assert_eq!(e.rank, Some(1500));
        assert_eq!(d.lookup("ラーメン").unwrap().entries[0].rank, None);
        assert_eq!(e.senses[1].pos, vec!["v1", "vt"]);
        assert_eq!(e.senses[1].glosses, "to live on (e.g. a salary); to subsist on");
    }

    #[test]
    fn longest_deinflected_match() {
        let d = sample();
        let m = d.lookup("食べました。おいしい").unwrap();
        assert_eq!(m.length, 5);
        assert_eq!(m.base, "食べる");
        assert_eq!(m.reasons, vec!["past", "polite"]);
    }

    #[test]
    fn falls_back_to_shorter_words() {
        let d = sample();
        let m = d.lookup("食堂").unwrap();
        assert_eq!(m.surface, "食");
        assert_eq!(m.entries[0].senses[0].glosses, "food & drink");
        assert!(d.lookup("xyz").is_none());
    }

    #[test]
    fn katakana_entries() {
        let d = sample();
        assert_eq!(d.lookup("ラーメンを").unwrap().length, 4);
    }
}

#[cfg(test)]
mod real {
    use super::*;

    /// `JMDICT_XML=/path/JMdict_e cargo test --release -- --ignored real_jmdict --nocapture`
    #[test]
    #[ignore]
    fn real_jmdict() {
        let Some(xml) = std::env::var_os("JMDICT_XML") else { return };
        let out = std::env::temp_dir().join("vega-jmdict-real.tsv");
        let t = std::time::Instant::now();
        let n = convert(BufReader::new(fs::File::open(xml).unwrap()), &out).unwrap();
        println!("converted {n} entries in {:?}, {} bytes", t.elapsed(), fs::metadata(&out).unwrap().len());
        let t = std::time::Instant::now();
        let d = Dictionary::from_tsv(fs::read_to_string(&out).unwrap());
        println!("loaded in {:?}", t.elapsed());
        for q in [
            "食べました",
            "行って",
            "死んでいる",
            "美味しくなかった",
            "勉強しました",
            "お前",
            "東京",
            "やっぱり",
            "ラーメン",
            "見せてくれ",
        ] {
            let t = std::time::Instant::now();
            let m = d.lookup(q).unwrap();
            let e = &m.entries[0];
            println!(
                "{q} → {} {:?} [{}] {:?}: {} ({:?})",
                m.surface,
                m.base,
                e.readings.join(","),
                m.reasons,
                e.senses[0].glosses,
                t.elapsed()
            );
        }
    }
}
