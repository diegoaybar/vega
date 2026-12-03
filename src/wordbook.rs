//! The wordbook: words saved from the word card, with the sentence and moment
//! they came from, a learning/known status, and a simple spaced-repetition
//! schedule for review. Stored as a small TSV file in Vega's data folder.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const FILE_NAME: &str = "wordbook.tsv";
const HEADER: &str = "#vega-wordbook v1";
/// Days until the next review after answering Good at each level (1–5).
const INTERVALS: [u64; 5] = [1, 3, 7, 16, 35];
const DAY: u64 = 86_400;
/// A word answered Again comes back this many seconds later.
const RETRY: u64 = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Learning,
    Known,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    Again,
    Good,
    Known,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub word: String,
    pub reading: String,
    pub gloss: String,
    pub status: Status,
    /// Spaced-repetition box, 0 (new) to 5.
    pub level: u8,
    /// Unix time the word is next due for review.
    pub due: u64,
    pub sentence: String,
    pub translation: String,
    /// Title of what was playing.
    pub source: String,
    /// Playback position of the sentence, in seconds.
    pub time: f64,
    pub added: u64,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

impl Word {
    fn to_line(&self) -> String {
        let status = match self.status {
            Status::Learning => "learning",
            Status::Known => "known",
        };
        [
            escape(&self.word),
            escape(&self.reading),
            escape(&self.gloss),
            status.to_owned(),
            self.level.to_string(),
            self.due.to_string(),
            escape(&self.sentence),
            escape(&self.translation),
            escape(&self.source),
            format!("{:.2}", self.time),
            self.added.to_string(),
        ]
        .join("\t")
    }

    fn from_line(line: &str) -> Option<Word> {
        let c: Vec<&str> = line.split('\t').collect();
        if c.len() < 11 || c[0].is_empty() {
            return None;
        }
        Some(Word {
            word: unescape(c[0]),
            reading: unescape(c[1]),
            gloss: unescape(c[2]),
            status: if c[3] == "known" { Status::Known } else { Status::Learning },
            level: c[4].parse().unwrap_or(0),
            due: c[5].parse().unwrap_or(0),
            sentence: unescape(c[6]),
            translation: unescape(c[7]),
            source: unescape(c[8]),
            time: c[9].parse().unwrap_or(0.0),
            added: c[10].parse().unwrap_or(0),
        })
    }

    /// Updates the schedule for an answer given at time `now`.
    pub fn answer(&mut self, grade: Grade, now: u64) {
        match grade {
            Grade::Again => {
                self.level = 0;
                self.due = now + RETRY;
            }
            Grade::Good => {
                self.level = (self.level + 1).min(INTERVALS.len() as u8);
                self.due = now + INTERVALS[self.level as usize - 1] * DAY;
                if self.level as usize == INTERVALS.len() && self.due > now + 30 * DAY {
                    // Remembered through every box: it counts as known now.
                    self.status = Status::Known;
                }
            }
            Grade::Known => self.status = Status::Known,
        }
    }
}

#[derive(Debug, Default)]
pub struct Wordbook {
    path: PathBuf,
    pub words: Vec<Word>,
}

impl Wordbook {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(FILE_NAME)
    }

    pub fn load(data_dir: &Path) -> Wordbook {
        let path = Self::path(data_dir);
        let words = fs::read_to_string(&path)
            .map(|text| text.lines().filter(|l| !l.starts_with('#')).filter_map(Word::from_line).collect())
            .unwrap_or_default();
        Wordbook { path, words }
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut text = String::from(HEADER);
        text.push('\n');
        for w in &self.words {
            text.push_str(&w.to_line());
            text.push('\n');
        }
        let part = self.path.with_extension("tsv.part");
        fs::write(&part, text)?;
        fs::rename(&part, &self.path)
    }

    pub fn get(&self, word: &str) -> Option<&Word> {
        self.words.iter().find(|w| w.word == word)
    }

    pub fn get_mut(&mut self, word: &str) -> Option<&mut Word> {
        self.words.iter_mut().find(|w| w.word == word)
    }

    pub fn status(&self, word: &str) -> Option<Status> {
        self.get(word).map(|w| w.status)
    }

    /// Saves `word`, or changes its status if it is already in the book.
    pub fn set(&mut self, word: Word) {
        match self.get_mut(&word.word) {
            Some(existing) => existing.status = word.status,
            None => self.words.push(word),
        }
    }

    pub fn remove(&mut self, word: &str) {
        self.words.retain(|w| w.word != word);
    }

    /// Words still being learned that are due at `now`, most overdue first.
    pub fn due(&self, now: u64) -> Vec<String> {
        let mut due: Vec<&Word> = self.words.iter().filter(|w| w.status == Status::Learning && w.due <= now).collect();
        due.sort_by_key(|w| w.due);
        due.into_iter().map(|w| w.word.clone()).collect()
    }

    pub fn learning(&self) -> Vec<String> {
        self.words.iter().filter(|w| w.status == Status::Learning).map(|w| w.word.clone()).collect()
    }
}

fn html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\t', " ").replace('\n', "<br>")
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// An Anki-importable text file (File › Import): tab-separated with HTML,
/// one note per word, the word in bold inside its sentence.
pub fn anki_export(words: &[Word]) -> String {
    let mut out = String::from(
        "#separator:tab\n#html:true\n#columns:Word\tReading\tMeaning\tSentence\tSentence translation\tSource\tTime\tTags\n#tags column:8\n",
    );
    for w in words {
        let sentence = html(&w.sentence).replacen(&html(&w.word), &format!("<b>{}</b>", html(&w.word)), 1);
        let status = match w.status {
            Status::Learning => "vega vega::learning",
            Status::Known => "vega vega::known",
        };
        let fields = [
            html(&w.word),
            html(&w.reading),
            html(&w.gloss),
            sentence,
            html(&w.translation),
            html(&w.source),
            clock(w.time),
            status.to_owned(),
        ];
        out.push_str(&fields.join("\t"));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(w: &str) -> Word {
        Word {
            word: w.into(),
            reading: "しあわせ".into(),
            gloss: "happiness; good fortune".into(),
            status: Status::Learning,
            level: 0,
            due: 0,
            sentence: "ねぇ、一緒に幸せな\tところへ".into(),
            translation: "Let's go <somewhere> happy".into(),
            source: "Lain\\01".into(),
            time: 203.27,
            added: 1,
        }
    }

    #[test]
    fn round_trips_through_the_file() {
        let dir = std::env::temp_dir().join(format!("vega-wordbook-test-{}", std::process::id()));
        let mut book = Wordbook::load(&dir);
        assert!(book.words.is_empty());
        book.set(word("幸せ"));
        let mut other = word("一緒");
        other.status = Status::Known;
        book.set(other);
        book.save().unwrap();
        let loaded = Wordbook::load(&dir);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(loaded.words, book.words);
        assert_eq!(loaded.status("一緒"), Some(Status::Known));
        assert_eq!(loaded.get("幸せ").unwrap().sentence, "ねぇ、一緒に幸せな\tところへ");
    }

    #[test]
    fn set_updates_status_only() {
        let mut book = Wordbook::default();
        book.set(word("幸せ"));
        let mut again = word("幸せ");
        again.status = Status::Known;
        again.sentence = "other".into();
        book.set(again);
        assert_eq!(book.words.len(), 1);
        assert_eq!(book.words[0].status, Status::Known);
        assert_eq!(book.words[0].sentence, "ねぇ、一緒に幸せな\tところへ");
        book.remove("幸せ");
        assert!(book.words.is_empty());
    }

    #[test]
    fn schedules_reviews() {
        let mut w = word("幸せ");
        w.answer(Grade::Good, 1000);
        assert_eq!((w.level, w.due), (1, 1000 + DAY));
        w.answer(Grade::Good, 2000);
        assert_eq!((w.level, w.due), (2, 2000 + 3 * DAY));
        w.answer(Grade::Again, 3000);
        assert_eq!((w.level, w.due), (0, 3000 + RETRY));
        for _ in 0..5 {
            w.answer(Grade::Good, 0);
        }
        assert_eq!(w.status, Status::Known);
        let mut k = word("一緒");
        k.answer(Grade::Known, 0);
        assert_eq!(k.status, Status::Known);

        let mut book = Wordbook::default();
        let mut later = word("後");
        later.due = 50;
        let mut sooner = word("前");
        sooner.due = 10;
        book.words = vec![later, sooner, k];
        assert_eq!(book.due(100), vec!["前", "後"]);
        assert_eq!(book.due(20), vec!["前"]);
        assert_eq!(book.learning().len(), 2);
    }

    #[test]
    fn exports_for_anki() {
        let text = anki_export(&[word("幸せ")]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "#separator:tab");
        assert!(lines[2].starts_with("#columns:Word\tReading\tMeaning\tSentence"));
        let fields: Vec<&str> = lines[4].split('\t').collect();
        assert_eq!(fields.len(), 8);
        assert_eq!(fields[3], "ねぇ、一緒に<b>幸せ</b>な ところへ");
        assert_eq!(fields[4], "Let's go &lt;somewhere&gt; happy");
        assert_eq!(fields[6], "3:23");
        assert_eq!(fields[7], "vega vega::learning");
    }
}
