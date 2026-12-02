//! Turns conjugated Japanese words back into dictionary forms, the way
//! Yomitan/rikaichan do: suffix rules applied repeatedly, each rule saying
//! which word class it accepts and produces. Candidates are checked against
//! the dictionary afterwards, so wrong guesses are cheap.

use std::sync::OnceLock;

pub const V1: u16 = 1 << 0;
pub const V5: u16 = 1 << 1;
pub const VS: u16 = 1 << 2;
pub const VK: u16 = 1 << 3;
pub const ADJ_I: u16 = 1 << 4;
pub const MASU: u16 = 1 << 5;
pub const TE: u16 = 1 << 6;
pub const VS_NOUN: u16 = 1 << 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub term: String,
    /// Word classes the candidate may belong to; 0 means "the text as written".
    pub types: u16,
    /// Rules applied, outermost first ("past" before "negative" for 食べなかった).
    pub reasons: Vec<&'static str>,
}

struct Rule {
    from: String,
    to: String,
    types_in: u16,
    types_out: u16,
    reason: &'static str,
}

/// Maps a JMdict part-of-speech code to the classes rules produce.
pub fn pos_class(pos: &str) -> u16 {
    match pos {
        "v1" | "v1-s" => V1,
        "vs-i" | "vs-s" => VS,
        "vs" => VS_NOUN,
        "vk" => VK,
        "adj-i" | "adj-ix" => ADJ_I,
        p if p.starts_with("v5") => V5,
        _ => 0,
    }
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(build_rules)
}

fn build_rules() -> Vec<Rule> {
    let mut r = Vec::new();
    let mut add = |from: &str, to: &str, types_in: u16, types_out: u16, reason: &'static str| {
        r.push(Rule { from: from.to_owned(), to: to.to_owned(), types_in, types_out, reason });
    };

    // Godan rows: dictionary ending, i/a/e/o stems, te and ta forms.
    const GODAN: [(&str, &str, &str, &str, &str, &str, &str); 9] = [
        ("う", "い", "わ", "え", "お", "って", "った"),
        ("く", "き", "か", "け", "こ", "いて", "いた"),
        ("ぐ", "ぎ", "が", "げ", "ご", "いで", "いだ"),
        ("す", "し", "さ", "せ", "そ", "して", "した"),
        ("つ", "ち", "た", "て", "と", "って", "った"),
        ("ぬ", "に", "な", "ね", "の", "んで", "んだ"),
        ("ぶ", "び", "ば", "べ", "ぼ", "んで", "んだ"),
        ("む", "み", "ま", "め", "も", "んで", "んだ"),
        ("る", "り", "ら", "れ", "ろ", "って", "った"),
    ];
    for (d, i, a, e, o, te, ta) in GODAN {
        add(&format!("{i}ます"), d, MASU, V5, "polite");
        add(&format!("{a}ない"), d, ADJ_I, V5, "negative");
        add(&format!("{a}ず"), d, 0, V5, "negative");
        add(ta, d, 0, V5, "past");
        add(te, d, TE, V5, "te-form");
        add(&format!("{ta}ら"), d, 0, V5, "conditional");
        add(&format!("{ta}り"), d, 0, V5, "-tari");
        add(&format!("{e}ば"), d, 0, V5, "provisional");
        add(e, d, 0, V5, "imperative");
        add(&format!("{e}る"), d, V1, V5, "potential");
        add(&format!("{a}れる"), d, V1, V5, "passive");
        add(&format!("{a}せる"), d, V1, V5, "causative");
        add(&format!("{o}う"), d, 0, V5, "volitional");
        add(&format!("{i}たい"), d, ADJ_I, V5, "want to");
        add(&format!("{i}ながら"), d, 0, V5, "while");
        add(&format!("{i}なさい"), d, 0, V5, "polite command");
        add(&format!("{i}そう"), d, 0, V5, "looks like");
        add(&format!("{i}すぎる"), d, V1, V5, "too much");
    }
    for (kanji, kana) in [("行", "い")] {
        for stem in [kanji, kana] {
            add(&format!("{stem}って"), &format!("{stem}く"), TE, V5, "te-form");
            add(&format!("{stem}った"), &format!("{stem}く"), 0, V5, "past");
            add(&format!("{stem}ったら"), &format!("{stem}く"), 0, V5, "conditional");
        }
    }

    // Ichidan.
    for (from, types_in, reason) in [
        ("ます", MASU, "polite"),
        ("ない", ADJ_I, "negative"),
        ("ず", 0, "negative"),
        ("た", 0, "past"),
        ("て", TE, "te-form"),
        ("たら", 0, "conditional"),
        ("たり", 0, "-tari"),
        ("れば", 0, "provisional"),
        ("ろ", 0, "imperative"),
        ("よ", 0, "imperative"),
        ("られる", V1, "potential or passive"),
        ("れる", V1, "potential"),
        ("させる", V1, "causative"),
        ("よう", 0, "volitional"),
        ("たい", ADJ_I, "want to"),
        ("ながら", 0, "while"),
        ("なさい", 0, "polite command"),
        ("そう", 0, "looks like"),
        ("すぎる", V1, "too much"),
    ] {
        add(from, "る", types_in, V1, reason);
    }

    // する and suru-nouns.
    for (from, types_in, reason) in [
        ("します", MASU, "polite"),
        ("しない", ADJ_I, "negative"),
        ("せず", 0, "negative"),
        ("した", 0, "past"),
        ("して", TE, "te-form"),
        ("したら", 0, "conditional"),
        ("したり", 0, "-tari"),
        ("すれば", 0, "provisional"),
        ("しろ", 0, "imperative"),
        ("せよ", 0, "imperative"),
        ("される", V1, "passive"),
        ("させる", V1, "causative"),
        ("できる", V1, "potential"),
        ("しよう", 0, "volitional"),
        ("したい", ADJ_I, "want to"),
        ("しながら", 0, "while"),
        ("しなさい", 0, "polite command"),
    ] {
        add(from, "する", types_in, VS, reason);
    }
    add("する", "", VS, VS_NOUN, "suru verb");

    // 来る, in kanji and kana.
    for (base, ku, ko, ki) in [("来る", "来", "来", "来"), ("くる", "く", "こ", "き")] {
        for (stem, suffix, types_in, reason) in [
            (ki, "ます", MASU, "polite"),
            (ko, "ない", ADJ_I, "negative"),
            (ki, "た", 0, "past"),
            (ki, "て", TE, "te-form"),
            (ki, "たら", 0, "conditional"),
            (ku, "れば", 0, "provisional"),
            (ko, "い", 0, "imperative"),
            (ko, "られる", V1, "potential or passive"),
            (ko, "させる", V1, "causative"),
            (ko, "よう", 0, "volitional"),
            (ki, "たい", ADJ_I, "want to"),
        ] {
            add(&format!("{stem}{suffix}"), base, types_in, VK, reason);
        }
    }

    // い-adjectives (and the adjective-like ない / たい forms).
    for (from, types_in, reason) in [
        ("かった", 0, "past"),
        ("くない", ADJ_I, "negative"),
        ("くて", 0, "te-form"),
        ("ければ", 0, "provisional"),
        ("かったら", 0, "conditional"),
        ("く", 0, "adverb"),
        ("さ", 0, "noun"),
        ("そう", 0, "looks like"),
        ("すぎる", V1, "too much"),
        ("きゃ", 0, "provisional (colloquial)"),
        ("くなる", V5, "become"),
    ] {
        add(from, "い", types_in, ADJ_I, reason);
    }
    add("ないで", "ない", 0, ADJ_I, "without doing");

    // ます forms.
    for (from, reason) in [
        ("ません", "negative"),
        ("ました", "past"),
        ("ませんでした", "negative past"),
        ("ましょう", "volitional"),
        ("まして", "te-form"),
    ] {
        add(from, "ます", 0, MASU, reason);
    }

    // Auxiliaries built on the te-form.
    for (t, d) in [("て", "で")] {
        for (suffix, types_in, reason) in [
            ("いる", V1, "-te iru"),
            ("る", V1, "-te iru"),
            ("しまう", V5, "-te shimau"),
            ("おく", V5, "-te oku"),
            ("ある", V5, "-te aru"),
            ("みる", V1, "try"),
        ] {
            add(&format!("{t}{suffix}"), t, types_in, TE, reason);
            add(&format!("{d}{suffix}"), d, types_in, TE, reason);
        }
    }
    add("ちゃう", "て", V5, TE, "-te shimau");
    add("じゃう", "で", V5, TE, "-te shimau");
    add("とく", "て", V5, TE, "-te oku");
    add("どく", "で", V5, TE, "-te oku");
    r
}

/// Every plausible dictionary form of `word`, including `word` itself.
pub fn deinflect(word: &str) -> Vec<Candidate> {
    let mut out = vec![Candidate { term: word.to_owned(), types: 0, reasons: Vec::new() }];
    let mut i = 0;
    while i < out.len() && out.len() < 256 {
        let current = out[i].clone();
        for rule in rules() {
            if current.types != 0 && current.types & rule.types_in == 0 {
                continue;
            }
            let Some(stem) = current.term.strip_suffix(rule.from.as_str()) else { continue };
            let term = format!("{stem}{}", rule.to);
            if term.is_empty() || out.iter().any(|c| c.term == term && c.types == rule.types_out) {
                continue;
            }
            let mut reasons = current.reasons.clone();
            reasons.push(rule.reason);
            out.push(Candidate { term, types: rule.types_out, reasons });
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(word: &str, base: &str, class: u16) -> Vec<&'static str> {
        let all = deinflect(word);
        let hit = all.iter().find(|c| c.term == base && c.types & class != 0).unwrap_or_else(|| {
            panic!("{word} did not reach {base}: {:?}", all.iter().map(|c| &c.term).collect::<Vec<_>>())
        });
        hit.reasons.clone()
    }

    #[test]
    fn verbs() {
        assert_eq!(finds("食べました", "食べる", V1), ["past", "polite"]);
        assert_eq!(finds("食べなかった", "食べる", V1), ["past", "negative"]);
        assert_eq!(finds("書いて", "書く", V5), ["te-form"]);
        assert_eq!(finds("読んでいる", "読む", V5), ["-te iru", "te-form"]);
        assert_eq!(finds("死んでる", "死ぬ", V5), ["-te iru", "te-form"]);
        assert_eq!(finds("行った", "行く", V5), ["past"]);
        assert_eq!(finds("食べさせられない", "食べる", V1), ["negative", "potential or passive", "causative"]);
        assert_eq!(finds("言っちゃった", "言う", V5), ["past", "-te shimau", "te-form"]);
        assert_eq!(finds("来ない", "来る", VK), ["negative"]);
        assert_eq!(finds("きます", "くる", VK), ["polite"]);
        assert_eq!(finds("勉強しました", "勉強", VS_NOUN), ["past", "polite", "suru verb"]);
        assert_eq!(finds("飲みたくない", "飲む", V5), ["negative", "want to"]);
    }

    #[test]
    fn adjectives() {
        assert_eq!(finds("高かった", "高い", ADJ_I), ["past"]);
        assert_eq!(finds("美味しくない", "美味しい", ADJ_I), ["negative"]);
    }

    #[test]
    fn original_is_first() {
        assert_eq!(deinflect("猫")[0], Candidate { term: "猫".into(), types: 0, reasons: vec![] });
    }

    #[test]
    fn pos_classes() {
        assert_eq!(pos_class("v5k-s"), V5);
        assert_eq!(pos_class("vs"), VS_NOUN);
        assert_eq!(pos_class("n"), 0);
    }
}
