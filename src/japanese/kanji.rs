//! KANJIDIC2 (EDRDG, CC BY-SA 4.0): meanings, readings and levels for single
//! kanji, used for the kanji breakdown on the word card.

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};

use super::dict::{tag_text, unescape};

pub const SOURCE_URL: &str = "https://www.edrdg.org/kanjidic/kanjidic2.xml.gz";
const FILE_NAME: &str = "kanjidic-v1.tsv";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Kanji {
    pub meanings: Vec<String>,
    pub on: Vec<String>,
    pub kun: Vec<String>,
    /// School grade (1–6 elementary, 8 secondary, 9–10 jinmeiyō).
    pub grade: Option<u8>,
    /// Old (pre-2010) JLPT level, 4 (easiest) to 1.
    pub jlpt: Option<u8>,
    /// Rank among the 2,500 most used kanji in newspapers.
    pub freq: Option<u16>,
    pub strokes: Option<u8>,
}

impl Kanji {
    /// The old JLPT level in today's N-levels (old 2 covers both N3 and N2).
    pub fn jlpt_label(&self) -> Option<&'static str> {
        Some(match self.jlpt? {
            4 => "N5",
            3 => "N4",
            2 => "N3–N2",
            1 => "N1",
            _ => return None,
        })
    }
}

#[derive(Default)]
pub struct Kanjidic {
    map: HashMap<char, Kanji>,
}

impl Kanjidic {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("jmdict").join(FILE_NAME)
    }

    pub fn from_tsv(text: &str) -> Self {
        let list = |s: &str| s.split(';').filter(|x| !x.is_empty()).map(str::to_owned).collect::<Vec<_>>();
        let map = text
            .lines()
            .filter_map(|line| {
                let mut c = line.split('\t');
                let literal = c.next()?.chars().next()?;
                let kanji = Kanji {
                    meanings: list(c.next()?),
                    on: list(c.next()?),
                    kun: list(c.next()?),
                    grade: c.next().and_then(|n| n.parse().ok()),
                    jlpt: c.next().and_then(|n| n.parse().ok()),
                    freq: c.next().and_then(|n| n.parse().ok()),
                    strokes: c.next().and_then(|n| n.parse().ok()),
                };
                Some((literal, kanji))
            })
            .collect();
        Kanjidic { map }
    }

    pub fn get(&self, c: char) -> Option<&Kanji> {
        self.map.get(&c)
    }
}

fn attr_tag<'a>(line: &'a str, open: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(open)?;
    let end = rest.rfind("</")?;
    Some(&rest[..end])
}

/// Converts KANJIDIC2 XML into one line per kanji:
/// `literal \t meanings;… \t on;… \t kun;… \t grade \t jlpt \t freq \t strokes`.
pub fn convert(reader: impl BufRead, out: &Path) -> io::Result<usize> {
    let mut w = BufWriter::new(fs::File::create(out)?);
    let mut count = 0;
    let mut literal = String::new();
    let (mut meanings, mut on, mut kun) = (Vec::<String>::new(), Vec::<String>::new(), Vec::<String>::new());
    let (mut grade, mut jlpt, mut freq, mut strokes) = (String::new(), String::new(), String::new(), String::new());
    let clean = |s: &str| unescape(s).replace(['\t', ';', '\n'], " ");
    for line in reader.lines() {
        let line = line?;
        let line = line.trim();
        if line == "<character>" {
            literal.clear();
            meanings.clear();
            on.clear();
            kun.clear();
            grade.clear();
            jlpt.clear();
            freq.clear();
            strokes.clear();
        } else if let Some(l) = tag_text(line, "literal") {
            literal = l.to_owned();
        } else if let Some(m) = attr_tag(line, "<meaning>") {
            meanings.push(clean(m));
        } else if let Some(r) = attr_tag(line, "<reading r_type=\"ja_on\">") {
            on.push(clean(r));
        } else if let Some(r) = attr_tag(line, "<reading r_type=\"ja_kun\">") {
            kun.push(clean(r));
        } else if let Some(g) = tag_text(line, "grade") {
            grade = g.to_owned();
        } else if let Some(j) = tag_text(line, "jlpt") {
            jlpt = j.to_owned();
        } else if let Some(f) = tag_text(line, "freq") {
            freq = f.to_owned();
        } else if let Some(s) = tag_text(line, "stroke_count") {
            // The first count is the accepted one; later ones are common miscounts.
            if strokes.is_empty() {
                strokes = s.to_owned();
            }
        } else if line == "</character>" && !literal.is_empty() {
            writeln!(
                w,
                "{literal}\t{}\t{}\t{}\t{grade}\t{jlpt}\t{freq}\t{strokes}",
                meanings.join(";"),
                on.join(";"),
                kun.join(";")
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

    const SAMPLE: &str = r#"<kanjidic2>
<character>
<literal>食</literal>
<misc>
<grade>2</grade>
<stroke_count>9</stroke_count>
<stroke_count>10</stroke_count>
<freq>328</freq>
<jlpt>4</jlpt>
</misc>
<reading_meaning>
<rmgroup>
<reading r_type="pinyin">shi2</reading>
<reading r_type="ja_on">ショク</reading>
<reading r_type="ja_on">ジキ</reading>
<reading r_type="ja_kun">く.う</reading>
<reading r_type="ja_kun">た.べる</reading>
<meaning>eat</meaning>
<meaning>food</meaning>
<meaning m_lang="fr">manger</meaning>
</rmgroup>
</reading_meaning>
</character>
<character>
<literal>々</literal>
</character>
</kanjidic2>
"#;

    #[test]
    fn converts_kanjidic() {
        let out = std::env::temp_dir().join(format!("vega-kanjidic-test-{}.tsv", std::process::id()));
        assert_eq!(convert(SAMPLE.as_bytes(), &out).unwrap(), 2);
        let k = Kanjidic::from_tsv(&fs::read_to_string(&out).unwrap());
        let _ = fs::remove_file(&out);
        let eat = k.get('食').unwrap();
        assert_eq!(eat.meanings, vec!["eat", "food"]);
        assert_eq!(eat.on, vec!["ショク", "ジキ"]);
        assert_eq!(eat.kun, vec!["く.う", "た.べる"]);
        assert_eq!((eat.grade, eat.jlpt, eat.freq, eat.strokes), (Some(2), Some(4), Some(328), Some(9)));
        assert_eq!(eat.jlpt_label(), Some("N5"));
        assert_eq!(k.get('々').unwrap().jlpt_label(), None);
        assert!(k.get('x').is_none());
    }
}
