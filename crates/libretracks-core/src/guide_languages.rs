//! What a guide track says in languages other than Spanish and English: the
//! words for each marker and the numbers of a count, by language.
//!
//! `section_vocab::PHRASES` stays the vocabulary of written labels and of
//! Spanish and English guides; the tables here are added to it only when the
//! guide is in that language, so the same word can mean different things
//! ("Refrain" is the chorus in French and German, a refrain in English).
//!
//! The built-in tables are `guide_languages.json`. A downloaded language
//! brings its own in the same shape (`set_downloaded`), so the analysis learns
//! a language without an app release.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, RwLock};

use serde::Deserialize;

use crate::section_vocab::{number_word, tokens, PHRASES};

/// `counts`: how 1, 2, 3… are said, alternatives apart with `|`.
/// `words`: marker kind → what the voice says.
#[derive(Debug, Clone, Default, Deserialize)]
struct Table {
    #[serde(default)]
    counts: Vec<String>,
    #[serde(default)]
    words: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct GuideLanguage {
    /// Whisper's code: a bare language ("pt", "uk").
    pub code: String,
    pub phrases: Vec<(Vec<String>, &'static str)>,
    numbers: Vec<(String, u32)>,
    /// What the guide may say, for the recogniser's context.
    pub prompt: String,
}

impl GuideLanguage {
    pub fn number(&self, token: &str) -> Option<u32> {
        self.numbers
            .iter()
            .find_map(|(word, value)| (word == token).then_some(*value))
            .or_else(|| number_word(token))
    }
}

/// Kinds named in the recogniser's prompt: the sections and the usual cues. A
/// longer list makes it hear them where they are not.
const PROMPT_KINDS: &[&str] = &[
    "intro", "verse", "pre_chorus", "chorus", "bridge", "instrumental", "interlude", "solo",
    "outro", "ending", "tag", "all_in", "drums_in", "build", "ease_down", "softly",
];

fn kind_token(name: &str) -> Option<&'static str> {
    PHRASES.iter().find_map(|(_, kind)| (*kind == name).then_some(*kind))
}

fn build(code: &str, table: &Table) -> GuideLanguage {
    let mut phrases = Vec::new();
    for (kind, words) in &table.words {
        let Some(kind) = kind_token(kind) else { continue };
        for word in words {
            let phrase = spoken_tokens(word);
            if !phrase.is_empty() {
                phrases.push((phrase, kind));
            }
        }
    }
    let mut numbers = Vec::new();
    let mut said = Vec::new();
    for (index, forms) in table.counts.iter().enumerate() {
        for (order, form) in forms.split('|').enumerate() {
            if order == 0 {
                said.push(form.trim());
            }
            let word = spoken_tokens(form);
            debug_assert_eq!(word.len(), 1, "{code}: a number is one word: {form}");
            numbers.extend(word.into_iter().map(|word| (word, index as u32 + 1)));
        }
    }
    let mut prompt: Vec<String> = PROMPT_KINDS
        .iter()
        .filter_map(|kind| Some(capitalised(table.words.get(*kind)?.first()?)))
        .collect();
    prompt.push(capitalised(&said.iter().take(4).copied().collect::<Vec<_>>().join(", ")));
    GuideLanguage {
        code: code.to_string(),
        phrases,
        numbers,
        prompt: prompt.join(", ") + ".",
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn built_in() -> &'static BTreeMap<String, Table> {
    static TABLES: OnceLock<BTreeMap<String, Table>> = OnceLock::new();
    TABLES.get_or_init(|| {
        serde_json::from_str(include_str!("guide_languages.json")).expect("guide_languages.json")
    })
}

type Languages = Vec<Arc<GuideLanguage>>;

fn registry() -> &'static RwLock<Languages> {
    static LANGUAGES: OnceLock<RwLock<Languages>> = OnceLock::new();
    LANGUAGES.get_or_init(|| RwLock::new(merged(&BTreeMap::new())))
}

/// The built-in tables with `downloaded` words added after theirs.
fn merged(downloaded: &BTreeMap<String, Table>) -> Languages {
    let mut tables = built_in().clone();
    for (code, extra) in downloaded {
        // Spanish and English are `PHRASES`; "pt-BR" is Whisper's "pt".
        let base = code.split('-').next().unwrap_or(code).to_ascii_lowercase();
        if base == "es" || base == "en" {
            continue;
        }
        let table = tables.entry(base).or_default();
        if table.counts.is_empty() {
            table.counts = extra.counts.clone();
        }
        let mut known: Vec<Vec<String>> =
            table.words.values().flatten().map(|word| spoken_tokens(word)).collect();
        for (kind, words) in &extra.words {
            for word in words {
                // What the table already says, of this marker or another, wins.
                let spoken = spoken_tokens(word);
                if !known.contains(&spoken) {
                    known.push(spoken);
                    table.words.entry(kind.clone()).or_default().push(word.clone());
                }
            }
        }
    }
    tables.iter().map(|(code, table)| Arc::new(build(code, table))).collect()
}

static DOWNLOADED: RwLock<String> = RwLock::new(String::new());

/// The JSON last given to [`set_downloaded`], to hand it to the process that
/// runs the recogniser. Empty when there is none.
pub fn downloaded() -> String {
    DOWNLOADED.read().map(|json| json.clone()).unwrap_or_default()
}

/// Sets the vocabulary of the downloaded languages, as JSON
/// `{ "<code>": { "counts": […], "words": { … } } }`. Bad JSON is ignored.
pub fn set_downloaded(json: &str) {
    let Ok(tables) = serde_json::from_str::<BTreeMap<String, Table>>(json) else {
        return;
    };
    if let Ok(mut languages) = registry().write() {
        *languages = merged(&tables);
    }
    if let Ok(mut current) = DOWNLOADED.write() {
        *current = if tables.is_empty() { String::new() } else { json.to_string() };
    }
}

/// Every language a guide is understood in besides Spanish and English.
pub fn all() -> Languages {
    registry().read().map(|languages| languages.clone()).unwrap_or_default()
}

pub fn find(code: &str) -> Option<Arc<GuideLanguage>> {
    all().into_iter().find(|language| language.code == code)
}

/// The scripts written without spaces between words. A Chinese character is
/// a word of its own; a run of hiragana or of katakana is one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Spaced,
    Han,
    Hiragana,
    Katakana,
}

fn script(c: char) -> Script {
    match c {
        '\u{3040}'..='\u{309f}' => Script::Hiragana,
        '\u{30a0}'..='\u{30ff}' => Script::Katakana,
        '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' => Script::Han,
        _ => Script::Spaced,
    }
}

/// `section_vocab::tokens` for any language: other alphabets in lowercase,
/// the accents of more languages off, a number apart from the word it is
/// stuck to ("코러스2") and Chinese and Japanese cut into words (`Script`).
pub fn spoken_tokens(text: &str) -> Vec<String> {
    let mut spaced = String::with_capacity(text.len() * 2);
    let mut previous = ' ';
    for c in text.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'ă' | 'ą' | 'å' => 'a',
            'ć' | 'č' => 'c',
            'ę' | 'ě' => 'e',
            'ł' => 'l',
            'ń' | 'ň' => 'n',
            'ś' | 'ș' | 'ş' | 'š' => 's',
            'ț' | 'ţ' => 't',
            'ź' | 'ż' | 'ž' => 'z',
            'ё' => 'е',
            // An apostrophe is part of the word in Ukrainian ("п'ять").
            '\'' | '’' | 'ʼ' => continue,
            // Combining marks ("й" as two characters).
            '\u{300}'..='\u{36f}' => continue,
            c => c,
        };
        let number_edge = (c.is_ascii_digit() && previous.is_alphabetic() && !previous.is_ascii())
            || (previous.is_ascii_digit() && c.is_alphabetic() && !c.is_ascii());
        if script(c) != script(previous) || script(c) == Script::Han || number_edge {
            spaced.push(' ');
        }
        match c {
            'œ' => spaced.push_str("oe"),
            'ß' => spaced.push_str("ss"),
            c => spaced.push(c),
        }
        previous = c;
    }
    tokens(&spaced)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_table_is_usable() {
        for (code, table) in built_in() {
            assert_eq!(table.counts.len(), 8, "{code} counts");
            for kind in table.words.keys() {
                assert!(kind_token(kind).is_some(), "{code}: unknown kind {kind}");
            }
            for kind in ["verse", "chorus", "bridge", "ending"] {
                assert!(table.words.contains_key(kind), "{code} has no {kind}");
            }
        }
        for language in all() {
            // The same words must not name two things, nor a number a marker.
            let mut seen: BTreeMap<&[String], &str> = BTreeMap::new();
            for (phrase, kind) in &language.phrases {
                let before = seen.insert(phrase, kind);
                assert!(before.is_none_or(|b| b == *kind), "{}: {phrase:?}", language.code);
                assert!(phrase.len() > 1 || language.number(&phrase[0]).is_none(), "{phrase:?}");
            }
        }
    }

    #[test]
    fn text_is_split_as_each_script_needs() {
        assert_eq!(spoken_tokens("Приспів, П’ять!"), ["приспів", "пять"]);
        assert_eq!(spoken_tokens("副歌2，三"), ["副", "歌", "2", "三"]);
        assert_eq!(spoken_tokens("Aメロ、静かに"), ["a", "メロ", "静", "かに"]);
        assert_eq!(spoken_tokens("코러스2"), ["코러스", "2"]);
        assert_eq!(spoken_tokens("Pré-Refrão Zwrotkę Șapte"), ["prerefrao", "zwrotke", "sapte"]);
        assert_eq!(spoken_tokens("Verse3"), ["verse3"]);
    }

    #[test]
    fn a_downloaded_vocabulary_adds_a_language_and_words_to_a_known_one() {
        // `merged` and not `set_downloaded`: the registry is shared by tests.
        let extra = serde_json::from_str(
            r#"{"fi":{"counts":["yksi","kaksi"],"words":{"chorus":["kertosäe"],"nope":["x"]}},
                "uk":{"words":{"chorus":["рефренчик"],"drop":["Куплет"]}},"es":{"words":{"chorus":["x"]}}}"#,
        )
        .unwrap();
        let languages = merged(&extra);
        let find = |code: &str| languages.iter().find(|l| l.code == code).cloned();
        let finnish = find("fi").unwrap();
        assert_eq!(finnish.phrases, [(vec!["kertosae".to_string()], "chorus")]);
        assert_eq!(finnish.number("kaksi"), Some(2));
        let ukrainian = find("uk").unwrap();
        assert!(ukrainian.phrases.iter().any(|(p, _)| p == &["рефренчик"]));
        assert!(!ukrainian.phrases.iter().any(|(_, kind)| *kind == "drop"));
        assert_eq!(ukrainian.number("чотири"), Some(4));
        assert!(find("es").is_none());
    }
}
