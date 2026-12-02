//! Splits a Japanese line into words with readings, using CoreFoundation's
//! built-in Japanese tokenizer (the same one macOS uses for text selection),
//! so no morphological dictionary has to ship with Vega.

use std::ffi::c_void;
use std::ptr;

use super::romaji::{has_japanese, has_kanji, is_kanji, particle_romaji, to_hiragana, to_romaji};

type CFIndex = isize;
type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CFRange {
    location: CFIndex,
    length: CFIndex,
}

const UNIT_WORD: usize = 0;
const ATTRIBUTE_LATIN_TRANSCRIPTION: usize = 1 << 16;

extern "C" {
    static kCFStringTransformLatinHiragana: Ref;
    fn CFStringCreateWithCharacters(alloc: Ref, chars: *const u16, len: CFIndex) -> Ref;
    fn CFStringCreateMutableCopy(alloc: Ref, max: CFIndex, string: Ref) -> Ref;
    fn CFStringGetLength(string: Ref) -> CFIndex;
    fn CFStringGetCharacters(string: Ref, range: CFRange, buffer: *mut u16);
    fn CFStringTransform(string: Ref, range: *mut CFRange, transform: Ref, reverse: u8) -> u8;
    fn CFLocaleCreate(alloc: Ref, identifier: Ref) -> Ref;
    fn CFStringTokenizerCreate(alloc: Ref, string: Ref, range: CFRange, options: usize, locale: Ref) -> Ref;
    fn CFStringTokenizerAdvanceToNextToken(tokenizer: Ref) -> usize;
    fn CFStringTokenizerGetCurrentTokenRange(tokenizer: Ref) -> CFRange;
    fn CFStringTokenizerCopyCurrentTokenAttribute(tokenizer: Ref, attribute: usize) -> Ref;
    fn CFRelease(cf: Ref);
}

struct Owned(Ref);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

fn cf_string(units: &[u16]) -> Owned {
    Owned(unsafe { CFStringCreateWithCharacters(ptr::null(), units.as_ptr(), units.len() as CFIndex) })
}

fn rust_string(s: Ref) -> String {
    if s.is_null() {
        return String::new();
    }
    let len = unsafe { CFStringGetLength(s) };
    let mut buf = vec![0u16; len.max(0) as usize];
    unsafe { CFStringGetCharacters(s, CFRange { location: 0, length: len }, buf.as_mut_ptr()) };
    String::from_utf16_lossy(&buf)
}

fn latin_to_hiragana(latin: Ref) -> String {
    unsafe {
        let copy = Owned(CFStringCreateMutableCopy(ptr::null(), 0, latin));
        CFStringTransform(copy.0, ptr::null_mut(), kCFStringTransformLatinHiragana, 0);
        rust_string(copy.0)
    }
}

/// A piece of a word: text plus the furigana that goes above it, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub ruby: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    /// Offset and length in characters within the line.
    pub start: usize,
    pub len: usize,
    /// Reading in hiragana.
    pub reading: String,
    pub romaji: String,
    pub segments: Vec<Segment>,
    /// A Japanese word that can be looked up (not punctuation, spaces or Latin text).
    pub word: bool,
}

/// Parts that attach to the previous word (食べ|まし|た → 食べました).
const AUXILIARIES: &[&str] = &[
    "て",
    "た",
    "ます",
    "まし",
    "ませ",
    "ない",
    "なかっ",
    "なく",
    "たい",
    "たく",
    "たかっ",
    "れる",
    "られ",
    "られる",
    "せる",
    "させ",
    "させる",
    "ちゃ",
    "ちゃう",
    "ちゃっ",
    "ば",
    "う",
    "よう",
    "ず",
    "まい",
    "そう",
    "すぎ",
    "ながら",
];

fn attaches(prev: &Token, next: &Token) -> bool {
    if !prev.word || !next.word || particle_romaji(&prev.text).is_some() || prev.start + prev.len != next.start {
        return false;
    }
    let last = prev.text.chars().last().unwrap_or(' ');
    if last == 'っ' || last == 'ッ' {
        return true;
    }
    match next.text.as_str() {
        "で" | "だ" => matches!(last, 'ん' | 'い'),
        t => AUXILIARIES.contains(&t) && !matches!(prev.text.as_str(), "の" | "と" | "が" | "に" | "も" | "で"),
    }
}

/// Splits `text` around its kanji so furigana sits only over the kanji (食べ → 食[た]べ).
pub fn segments(text: &str, reading: &str) -> Vec<Segment> {
    if !has_kanji(text) || reading.is_empty() {
        return vec![Segment { text: text.to_owned(), ruby: None }];
    }
    let t: Vec<char> = text.chars().collect();
    let r: Vec<char> = reading.chars().collect();
    let th: Vec<char> = to_hiragana(text).chars().collect();
    let mut head = 0;
    while head < t.len() && head < r.len() && !is_kanji(t[head]) && th[head] == r[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < t.len() - head
        && tail < r.len() - head
        && !is_kanji(t[t.len() - 1 - tail])
        && th[t.len() - 1 - tail] == r[r.len() - 1 - tail]
    {
        tail += 1;
    }
    let mut out = Vec::new();
    let piece = |a: usize, b: usize, s: &[char]| s[a..b].iter().collect::<String>();
    if head > 0 {
        out.push(Segment { text: piece(0, head, &t), ruby: None });
    }
    out.push(Segment { text: piece(head, t.len() - tail, &t), ruby: Some(piece(head, r.len() - tail, &r)) });
    if tail > 0 {
        out.push(Segment { text: piece(t.len() - tail, t.len(), &t), ruby: None });
    }
    out
}

fn make_token(text: String, start: usize, reading: String, word: bool) -> Token {
    let romaji = match particle_romaji(&text) {
        Some(p) => p.to_owned(),
        None if word => to_romaji(&reading),
        None => text.clone(),
    };
    let segments = if word { segments(&text, &reading) } else { vec![Segment { text: text.clone(), ruby: None }] };
    Token { len: text.chars().count(), text, start, reading, romaji, segments, word }
}

/// Tokenizes one subtitle line.
pub fn tokenize(line: &str) -> Vec<Token> {
    let units: Vec<u16> = line.encode_utf16().collect();
    // utf16 index → char index
    let mut char_at = Vec::with_capacity(units.len() + 1);
    for (i, c) in line.chars().enumerate() {
        for _ in 0..c.len_utf16() {
            char_at.push(i);
        }
    }
    char_at.push(line.chars().count());
    let chars: Vec<char> = line.chars().collect();
    let slice = |a: usize, b: usize| chars[a..b].iter().collect::<String>();

    let mut raw: Vec<Token> = Vec::new();
    unsafe {
        let string = cf_string(&units);
        let locale_id = cf_string(&"ja".encode_utf16().collect::<Vec<_>>());
        let locale = Owned(CFLocaleCreate(ptr::null(), locale_id.0));
        let range = CFRange { location: 0, length: units.len() as CFIndex };
        let tokenizer = Owned(CFStringTokenizerCreate(ptr::null(), string.0, range, UNIT_WORD, locale.0));
        let mut cursor = 0usize;
        while CFStringTokenizerAdvanceToNextToken(tokenizer.0) != 0 {
            let r = CFStringTokenizerGetCurrentTokenRange(tokenizer.0);
            let (a, b) = (char_at[r.location as usize], char_at[(r.location + r.length) as usize]);
            if a > cursor {
                raw.push(make_token(slice(cursor, a), cursor, String::new(), false));
            }
            let text = slice(a, b);
            let word = has_japanese(&text);
            let reading = if !word {
                String::new()
            } else if has_kanji(&text) {
                let latin =
                    Owned(CFStringTokenizerCopyCurrentTokenAttribute(tokenizer.0, ATTRIBUTE_LATIN_TRANSCRIPTION));
                if latin.0.is_null() {
                    String::new()
                } else {
                    latin_to_hiragana(latin.0)
                }
            } else {
                to_hiragana(&text)
            };
            raw.push(make_token(text, a, reading, word));
            cursor = b;
        }
        if cursor < chars.len() {
            raw.push(make_token(slice(cursor, chars.len()), cursor, String::new(), false));
        }
    }

    let mut out: Vec<Token> = Vec::new();
    for token in raw {
        match out.last_mut() {
            Some(prev) if attaches(prev, &token) => {
                let text = format!("{}{}", prev.text, token.text);
                let reading = format!("{}{}", prev.reading, token.reading);
                *prev = make_token(text, prev.start, reading, true);
            }
            _ => out.push(token),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn furigana_only_over_kanji() {
        assert_eq!(
            segments("食べました", "たべました"),
            vec![
                Segment { text: "食".into(), ruby: Some("た".into()) },
                Segment { text: "べました".into(), ruby: None }
            ]
        );
        assert_eq!(segments("お前", "おまえ")[1], Segment { text: "前".into(), ruby: Some("まえ".into()) });
        assert_eq!(segments("ラーメン", "らーめん"), vec![Segment { text: "ラーメン".into(), ruby: None }]);
    }

    #[test]
    fn tokenizes_and_merges() {
        let tokens = tokenize("友達と東京へ行って、ラーメンを食べました。");
        let words: Vec<&str> = tokens.iter().filter(|t| t.word).map(|t| t.text.as_str()).collect();
        assert_eq!(words, ["友達", "と", "東京", "へ", "行って", "ラーメン", "を", "食べました"]);
        let find = |w: &str| tokens.iter().find(|t| t.text == w).unwrap();
        assert_eq!(find("東京").reading, "とうきょう");
        assert_eq!(find("行って").romaji, "itte");
        assert_eq!(find("へ").romaji, "e");
        assert_eq!(find("を").romaji, "o");
        assert_eq!(find("ラーメン").romaji, "raamen");
        assert_eq!(find("食べました").romaji, "tabemashita");
        assert!(!find("、").word);
        let rebuilt: String = tokens.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(rebuilt, "友達と東京へ行って、ラーメンを食べました。");
    }

    #[test]
    fn offsets_are_in_characters() {
        let tokens = tokenize("🎵 好きだ");
        let like = tokens.iter().find(|t| t.text.starts_with('好')).unwrap();
        assert_eq!(like.start, 2);
    }
}
