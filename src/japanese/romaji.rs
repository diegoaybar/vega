//! Kana helpers: katakana → hiragana and kana → romaji (Hepburn, long vowels
//! spelled out, e.g. とうきょう → toukyou, ラーメン → raamen).

pub fn is_kanji(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' | '々' | '〆' | 'ヶ')
}

pub fn is_hiragana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{309F}')
}

pub fn is_katakana(c: char) -> bool {
    matches!(c, '\u{30A1}'..='\u{30FA}' | 'ー' | '\u{30FD}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}')
}

pub fn is_kana(c: char) -> bool {
    is_hiragana(c) || is_katakana(c)
}

pub fn is_japanese(c: char) -> bool {
    is_kana(c) || is_kanji(c)
}

pub fn has_kanji(s: &str) -> bool {
    s.chars().any(is_kanji)
}

pub fn has_japanese(s: &str) -> bool {
    s.chars().any(is_japanese)
}

pub fn to_hiragana(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

#[rustfmt::skip]
fn syllable(s: &str) -> Option<&'static str> {
    Some(match s {
        "あ" => "a", "い" => "i", "う" => "u", "え" => "e", "お" => "o",
        "か" => "ka", "き" => "ki", "く" => "ku", "け" => "ke", "こ" => "ko",
        "さ" => "sa", "し" => "shi", "す" => "su", "せ" => "se", "そ" => "so",
        "た" => "ta", "ち" => "chi", "つ" => "tsu", "て" => "te", "と" => "to",
        "な" => "na", "に" => "ni", "ぬ" => "nu", "ね" => "ne", "の" => "no",
        "は" => "ha", "ひ" => "hi", "ふ" => "fu", "へ" => "he", "ほ" => "ho",
        "ま" => "ma", "み" => "mi", "む" => "mu", "め" => "me", "も" => "mo",
        "や" => "ya", "ゆ" => "yu", "よ" => "yo",
        "ら" => "ra", "り" => "ri", "る" => "ru", "れ" => "re", "ろ" => "ro",
        "わ" => "wa", "ゐ" => "i", "ゑ" => "e", "を" => "wo", "ん" => "n",
        "が" => "ga", "ぎ" => "gi", "ぐ" => "gu", "げ" => "ge", "ご" => "go",
        "ざ" => "za", "じ" => "ji", "ず" => "zu", "ぜ" => "ze", "ぞ" => "zo",
        "だ" => "da", "ぢ" => "ji", "づ" => "zu", "で" => "de", "ど" => "do",
        "ば" => "ba", "び" => "bi", "ぶ" => "bu", "べ" => "be", "ぼ" => "bo",
        "ぱ" => "pa", "ぴ" => "pi", "ぷ" => "pu", "ぺ" => "pe", "ぽ" => "po",
        "ゔ" => "vu",
        "ぁ" => "a", "ぃ" => "i", "ぅ" => "u", "ぇ" => "e", "ぉ" => "o",
        "ゃ" => "ya", "ゅ" => "yu", "ょ" => "yo", "ゎ" => "wa",
        "きゃ" => "kya", "きゅ" => "kyu", "きょ" => "kyo",
        "しゃ" => "sha", "しゅ" => "shu", "しょ" => "sho", "しぇ" => "she",
        "ちゃ" => "cha", "ちゅ" => "chu", "ちょ" => "cho", "ちぇ" => "che",
        "にゃ" => "nya", "にゅ" => "nyu", "にょ" => "nyo",
        "ひゃ" => "hya", "ひゅ" => "hyu", "ひょ" => "hyo",
        "みゃ" => "mya", "みゅ" => "myu", "みょ" => "myo",
        "りゃ" => "rya", "りゅ" => "ryu", "りょ" => "ryo",
        "ぎゃ" => "gya", "ぎゅ" => "gyu", "ぎょ" => "gyo",
        "じゃ" => "ja", "じゅ" => "ju", "じょ" => "jo", "じぇ" => "je",
        "ぢゃ" => "ja", "ぢゅ" => "ju", "ぢょ" => "jo",
        "びゃ" => "bya", "びゅ" => "byu", "びょ" => "byo",
        "ぴゃ" => "pya", "ぴゅ" => "pyu", "ぴょ" => "pyo",
        "ふぁ" => "fa", "ふぃ" => "fi", "ふぇ" => "fe", "ふぉ" => "fo",
        "てぃ" => "ti", "でぃ" => "di", "とぅ" => "tu", "どぅ" => "du",
        "うぃ" => "wi", "うぇ" => "we", "うぉ" => "wo",
        "ゔぁ" => "va", "ゔぃ" => "vi", "ゔぇ" => "ve", "ゔぉ" => "vo",
        "つぁ" => "tsa", "つぃ" => "tsi", "つぇ" => "tse", "つぉ" => "tso",
        _ => return None,
    })
}

/// Romanizes kana; anything else (kanji, punctuation, Latin) passes through.
pub fn to_romaji(kana: &str) -> String {
    let chars: Vec<char> = to_hiragana(kana).chars().collect();
    let mut out = String::new();
    let mut geminate = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == 'っ' {
            geminate = true;
            i += 1;
            continue;
        }
        if c == 'ー' {
            if let Some(v) = out.chars().last().filter(|v| "aeiou".contains(*v)) {
                out.push(v);
            }
            i += 1;
            continue;
        }
        let pair: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let (roma, len) = match syllable(&pair).filter(|_| pair.chars().count() == 2) {
            Some(r) => (r, 2),
            None => match syllable(&c.to_string()) {
                Some(r) => (r, 1),
                None => {
                    if geminate {
                        out.push('t');
                        geminate = false;
                    }
                    out.push(c);
                    i += 1;
                    continue;
                }
            },
        };
        if geminate {
            let first = if roma.starts_with("ch") { 't' } else { roma.chars().next().unwrap_or('t') };
            if !"aeiou".contains(first) {
                out.push(first);
            }
            geminate = false;
        }
        if roma == "n" {
            // ん before a vowel or y is written n' so it reads unambiguously.
            let next = chars.get(i + 1).and_then(|n| syllable(&n.to_string())).unwrap_or("");
            out.push('n');
            if next.starts_with(['a', 'i', 'u', 'e', 'o', 'y']) {
                out.push('\'');
            }
        } else {
            out.push_str(roma);
        }
        i += len;
    }
    if geminate {
        out.push('t');
    }
    out
}

/// Romaji for a word that stands alone as a particle (は → wa, へ → e, を → o).
pub fn particle_romaji(word: &str) -> Option<&'static str> {
    match word {
        "は" => Some("wa"),
        "へ" => Some("e"),
        "を" => Some("o"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanizes() {
        assert_eq!(to_romaji("とうきょう"), "toukyou");
        assert_eq!(to_romaji("いっしょ"), "issho");
        assert_eq!(to_romaji("まっちゃ"), "matcha");
        assert_eq!(to_romaji("ラーメン"), "raamen");
        assert_eq!(to_romaji("しんぶん"), "shinbun");
        assert_eq!(to_romaji("きんえん"), "kin'en");
        assert_eq!(to_romaji("こんや"), "kon'ya");
        assert_eq!(to_romaji("ファイト"), "faito");
        assert_eq!(to_romaji("ちょっと"), "chotto");
        assert_eq!(to_romaji("あっ"), "at");
    }

    #[test]
    fn classifies() {
        assert!(has_kanji("食べる"));
        assert!(!has_kanji("たべる"));
        assert_eq!(to_hiragana("カタカナ"), "かたかな");
        assert!(has_japanese("Hello 世界"));
        assert!(!has_japanese("Hello"));
    }
}
