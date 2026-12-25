//! What a transcribed guide announcement asks for, as marker kinds.
//!
//! The text comes from speech recognition of a guide track: "Verso 3, entra
//! batería", "Coro, dos, tres, cuatro", "Bridge 1", "Entro" (sic). This turns
//! it into the markers it names — here verse 3 plus drums in, chorus, bridge 1
//! and intro — whatever the voice. Spanish and English are always understood;
//! a guide in another language adds that language's words
//! (`libretracks_core::guide_languages`).
//!
//! - Words are compared loosely (one or two letters off, by length), because
//!   recognition of a lone word slips: "Intro" comes back "Entro", "Coro"
//!   "Cordo", "Refrain" "Re-frame". A phrase of several words is also
//!   compared whole, its slips spread over it: "Bajel insensidad" is
//!   "bajar intensidad". Of the phrases that match, the closest wins.
//! - Small filler words between a phrase's words are skipped ("solo de
//!   guitarra", "entra la batería", "toda la banda").
//! - A number right after a section is its variant ("Coro dos", "Bridge 1"),
//!   unless the numbers go on counting: in "Verso, dos, tres, cuatro" the
//!   section word stands for beat 1 of the count-in, and the section has no
//!   number.
//! - Counts alone ("uno, dos, tres, cuatro") and unknown words name nothing;
//!   a count's numbers are read apart (`count_numbers`).

use libretracks_core::guide_languages::{spoken_tokens, GuideLanguage};
use libretracks_core::section_vocab::{
    self, number_word, MAX_COUNT, MAX_VARIANT, PHRASES, SECTION_KINDS,
};

/// A marker the announcement names: `kind` is the `MarkerKind` serde name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncedMarker {
    pub kind: &'static str,
    pub variant: Option<u8>,
}

pub fn parse_marker_label(text: &str) -> Option<AnnouncedMarker> {
    section_vocab::parse_marker_label(text).map(|(kind, variant)| AnnouncedMarker { kind, variant })
}

#[cfg(test)]
mod marker_label_tests {
    use super::{parse_marker_label, AnnouncedMarker};

    #[test]
    fn recognizes_exact_section_and_cue_labels() {
        for (label, kind, variant) in [
            (" INTRO ", "intro", None),
            ("Estrofa 2", "verse", Some(2)),
            ("Verse3", "verse", Some(3)),
            ("Coro dos", "chorus", Some(2)),
            ("PRE-CHORUS 1", "pre_chorus", Some(1)),
            ("Guitar Solo 2", "guitar_solo", Some(2)),
            ("All In", "all_in", None),
            ("drums_in", "drums_in", None),
            ("Subir intensidad", "build", None),
            ("key_change_up", "key_change_up", None),
            ("tempo_down", "tempo_down", None),
            ("Marcar", "count_it", None),
            ("Here we go", "here_we_go", None),
            ("silencio", "silence", None),
            ("Metales", "horns", None),
            ("Horns", "horns", None),
        ] {
            assert_eq!(
                parse_marker_label(label),
                Some(AnnouncedMarker { kind, variant }),
                "{label}"
            );
        }
    }

    #[test]
    fn leaves_unknown_ambiguous_and_invalid_labels_untyped() {
        for label in [
            "",
            "Pass",
            "My intro notes",
            "Verse / Chorus",
            "Verse 0",
            "Verse 256",
            "Build 2",
            "Lighting cue",
        ] {
            assert_eq!(parse_marker_label(label), None, "{label}");
        }
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(ca != cb);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        previous = current;
    }
    previous[b.len()]
}

/// A heard word against a dictionary word: exact up to 3 letters (tag, rap,
/// in), one slip from 4, two from 7.
fn same_word(heard: &str, word: &str) -> bool {
    let allowed = match word.chars().count() {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    };
    edit_distance(heard, word) <= allowed
}

/// The number a word says, in the guide's language or in Spanish or English.
fn number_in(token: &str, language: Option<&GuideLanguage>) -> Option<u32> {
    match language {
        Some(language) => language.number(token),
        None => number_word(token),
    }
}

/// "벌스원" as "벌스", "원": Korean is often written with the number stuck to
/// the section.
fn apart_from_numbers(words: Vec<String>, language: Option<&GuideLanguage>) -> Vec<String> {
    let is_hangul = |c: char| ('\u{ac00}'..='\u{d7a3}').contains(&c);
    let Some(language) = language else { return words };
    words
        .into_iter()
        .flat_map(|word| {
            let split = word.char_indices().skip(1).map(|(at, _)| at).find(|&at| {
                word.chars().all(is_hangul)
                    && language.number(&word[at..]).is_some()
                    && language.phrases.iter().any(|(phrase, _)| phrase.len() == 1 && phrase[0] == word[..at])
            });
            match split {
                Some(at) => vec![word[..at].to_string(), word[at..].to_string()],
                None => vec![word],
            }
        })
        .collect()
}

/// Fillers that may sit between a phrase's words. A Chinese or Japanese
/// character is a token of its own and never one.
fn is_filler(token: &str, language: Option<&GuideLanguage>) -> bool {
    token.chars().count() <= 3
        && !token.chars().any(|c| c >= '\u{2e80}')
        && number_in(token, language).is_none()
}

/// Letters a whole phrase may be off: one in five ("bajar intensidad", 15
/// letters, takes 3; "bajar" and "subir" are 4 apart).
fn phrase_slips(letters: usize) -> usize {
    letters / 5
}

/// The phrase at `start`, if it matches: the index after it, and how many
/// letters off it was heard (0 for a word-by-word match).
fn match_phrase<W: AsRef<str>>(
    words: &[String],
    start: usize,
    phrase: &[W],
    language: Option<&GuideLanguage>,
) -> Option<(usize, usize)> {
    let phrase: Vec<&str> = phrase.iter().map(AsRef::as_ref).collect();
    let is_filler = |token: &str| is_filler(token, language);
    let word_by_word = || {
        let mut position = start;
        for (index, expected) in phrase.iter().enumerate() {
            // Up to two fillers may sit between two words of a phrase
            // ("entrée de la batterie").
            for _ in 0..if index > 0 { 2 } else { 0 } {
                if position < words.len()
                    && !same_word(&words[position], expected)
                    && is_filler(&words[position])
                {
                    position += 1;
                }
            }
            if position >= words.len() || !same_word(&words[position], expected) {
                return None;
            }
            position += 1;
        }
        Some(position)
    };
    if let Some(end) = word_by_word() {
        let heard: String = words[start..end]
            .iter()
            .filter(|word| !is_filler(word) || phrase.contains(&word.as_str()))
            .map(String::as_str)
            .collect();
        return Some((end, edit_distance(&heard, &phrase.concat())));
    }
    if phrase.len() < 2 {
        return None;
    }
    // The phrase's words, with one filler allowed between two of them
    // ("Bajel la intensidad").
    let mut heard_words: Vec<&str> = Vec::with_capacity(phrase.len());
    let mut position = start;
    while heard_words.len() < phrase.len() {
        let word = words.get(position)?;
        if !heard_words.is_empty()
            && is_filler(word)
            && words.get(position + 1).is_some_and(|next| !is_filler(next))
        {
            position += 1;
            continue;
        }
        if number_in(word, language).is_some() {
            return None;
        }
        heard_words.push(word);
        position += 1;
    }
    let end = position;
    let heard = heard_words.concat();
    let expected = phrase.concat();
    let off = edit_distance(&heard, &expected);
    (off <= phrase_slips(expected.chars().count())).then_some((end, off))
}

/// The announcement is only a count ("uno, dos, tres, cuatro", "5, 6").
pub fn is_count(text: &str, language: Option<&GuideLanguage>) -> bool {
    let words = spoken_tokens(text);
    !words.is_empty() && words.iter().all(|word| number_in(word, language).is_some())
}

/// The numbers a count says, in order: "Uno, dos, uno, dos, tres, cuatro" is
/// 1, 2, 1, 2, 3, 4. Numbers past the recorded counts (1..7) are left out.
pub fn count_numbers(text: &str, language: Option<&GuideLanguage>) -> Vec<u8> {
    spoken_tokens(text)
        .iter()
        .filter_map(|word| number_in(word, language))
        .filter(|number| (1..=MAX_COUNT).contains(number))
        .map(|number| number as u8)
        .collect()
}

/// Whether `kind` is a section (the rest are cues).
pub fn is_section_kind(kind: &str) -> bool {
    SECTION_KINDS.contains(&kind)
}

/// The announcement ends counting in ("Toda la banda, tres, cuatro").
fn ends_counting(text: &str, language: Option<&GuideLanguage>) -> bool {
    let words = spoken_tokens(text);
    let numbers: Vec<u32> = words
        .iter()
        .rev()
        .map_while(|word| number_in(word, language))
        .collect();
    numbers.len() >= 2 && numbers.windows(2).all(|w| w[0] == w[1] + 1)
}

/// An announcement read with the count that follows it within a breath, if
/// any: "Coro, uno." + "Dos, tres, cuatro." is a chorus counted in, not
/// chorus 1. `counted_in`: a count follows the words, so they start a
/// section (a cue said with a count-in, "Toda la banda" + "tres, cuatro",
/// goes in the section lane).
pub fn read_announcement(
    text: &str,
    following_count: Option<&str>,
    language: Option<&GuideLanguage>,
) -> (Vec<AnnouncedMarker>, bool) {
    match following_count {
        Some(count) => (parse_announcement_in(&format!("{text} {count}"), language), true),
        None => (parse_announcement_in(text, language), ends_counting(text, language)),
    }
}

/// [`parse_announcement_in`] for a guide in Spanish or English.
pub fn parse_announcement(text: &str) -> Vec<AnnouncedMarker> {
    parse_announcement_in(text, None)
}

/// The markers a transcribed announcement names, in order, without repeats.
pub fn parse_announcement_in(
    text: &str,
    language: Option<&GuideLanguage>,
) -> Vec<AnnouncedMarker> {
    let words = apart_from_numbers(spoken_tokens(text), language);
    let mut found: Vec<AnnouncedMarker> = Vec::new();
    let mut position = 0;
    while position < words.len() {
        // Longest phrase first ("solo guitarra" before "solo", "final
        // grande" before "final"), then the one heard closest.
        // The guide's own language goes first, so it wins a tie: "Refrain"
        // is the chorus in French.
        let own = language.into_iter().flat_map(|language| {
            language.phrases.iter().filter_map(|(phrase, kind)| {
                match_phrase(&words, position, phrase, Some(language))
                    .map(|(end, off)| (end, off, phrase.len(), *kind))
            })
        });
        let matched = own
            .chain(PHRASES.iter().filter_map(|(phrase, kind)| {
                match_phrase(&words, position, phrase, language)
                    .map(|(end, off)| (end, off, phrase.len(), *kind))
            }))
            .min_by_key(|&(_, off, length, _)| (std::cmp::Reverse(length), off))
            .map(|(end, _, _, kind)| (end, kind));
        let Some((end, kind)) = matched else {
            position += 1;
            continue;
        };
        position = end;
        let mut variant = None;
        if SECTION_KINDS.contains(&kind) {
            let numbers: Vec<u32> = words[position..]
                .iter()
                .map_while(|word| number_in(word, language))
                .collect();
            let counting = numbers.len() >= 2 && numbers.windows(2).all(|w| w[1] == w[0] + 1);
            if let Some(&first) = numbers.first() {
                if !counting && (1..=MAX_VARIANT).contains(&first) {
                    variant = Some(first as u8);
                }
            }
            position += numbers.len();
        }
        let marker = AnnouncedMarker { kind, variant };
        if found.last() != Some(&marker) {
            found.push(marker);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> Vec<(&'static str, Option<u8>)> {
        parse_announcement(text)
            .into_iter()
            .map(|marker| (marker.kind, marker.variant))
            .collect()
    }

    // Every case below is a real transcription of a guide track (whisper.cpp
    // base, 2026-10-17), slips included.

    #[test]
    fn two_markers_in_one_announcement() {
        assert_eq!(
            parsed("Verso 3, Entra batería."),
            vec![("verse", Some(3)), ("drums_in", None)]
        );
    }

    #[test]
    fn a_count_after_the_section_is_not_its_number() {
        assert_eq!(parsed("Verso 2, tres, cuatro."), vec![("verse", None)]);
        assert_eq!(
            parsed("Pre coro, dos, tres, cuatro."),
            vec![("pre_chorus", None)]
        );
        assert_eq!(parsed("Verse 2, Three, Four."), vec![("verse", None)]);
        assert_eq!(
            parsed("Intra, Uno, dos, tres, cuatro."),
            vec![("intro", None)]
        );
    }

    #[test]
    fn a_lone_number_is_the_variant() {
        assert_eq!(parsed("Coro Uno."), vec![("chorus", Some(1))]);
        assert_eq!(parsed("Coro dos."), vec![("chorus", Some(2))]);
        assert_eq!(parsed("Bridge 1."), vec![("bridge", Some(1))]);
        assert_eq!(parsed("Verso 1."), vec![("verse", Some(1))]);
    }

    #[test]
    fn misheard_words_still_match() {
        assert_eq!(parsed("Entro."), vec![("intro", None)]);
        assert_eq!(parsed("Cordo!"), vec![("chorus", None)]);
        assert_eq!(parsed("Re-frame."), vec![("refrain", None)]);
        assert_eq!(parsed("Solo ve guitarra."), vec![("guitar_solo", None)]);
        // Real ("Rey de Reyes"): both words slip, too far each on its own.
        assert_eq!(parsed("Bajel insensidad."), vec![("ease_down", None)]);
        assert_eq!(parsed("Bajel la intensidad."), vec![("ease_down", None)]);
        assert_eq!(parsed("Subir insensidad."), vec![("build", None)]);
        assert_eq!(
            parsed("Salida, dos, tres, cuatro, tin, dos, tres, cuatro."),
            vec![("outro", None)]
        );
    }

    #[test]
    fn cues_in_spanish_and_english() {
        assert_eq!(
            parsed("Subir intensidad, Subir intensidad,"),
            vec![("build", None)]
        );
        assert_eq!(parsed("Bajar intensidad."), vec![("ease_down", None)]);
        assert_eq!(parsed("Toda la banda."), vec![("all_in", None)]);
        assert_eq!(parsed("Pulsos."), vec![("hits", None)]);
        assert_eq!(parsed("Suave."), vec![("softly", None)]);
        assert_eq!(parsed("Drums in."), vec![("drums_in", None)]);
        assert_eq!(parsed("All in."), vec![("all_in", None)]);
        assert_eq!(parsed("Slowly build."), vec![("slowly_build", None)]);
        assert_eq!(parsed("Hits!"), vec![("hits", None)]);
    }

    #[test]
    fn sections_in_spanish_and_english() {
        assert_eq!(parsed("Solo de guitarra."), vec![("guitar_solo", None)]);
        assert_eq!(parsed("Instrumental."), vec![("instrumental", None)]);
        assert_eq!(parsed("Interludio."), vec![("interlude", None)]);
        assert_eq!(parsed("Puente."), vec![("bridge", None)]);
        assert_eq!(parsed("Final."), vec![("ending", None)]);
        assert_eq!(parsed("Vamp!"), vec![("vamp", None)]);
        assert_eq!(parsed("Tag!"), vec![("tag", None)]);
        assert_eq!(parsed("Breakdown."), vec![("breakdown", None)]);
        assert_eq!(parsed("Chorus."), vec![("chorus", None)]);
        assert_eq!(parsed("Interlude."), vec![("interlude", None)]);
        assert_eq!(parsed("End."), vec![("ending", None)]);
        assert_eq!(parsed("Outro."), vec![("outro", None)]);
    }

    #[test]
    fn a_count_split_from_its_word_is_still_a_count() {
        // Real: "Coro, Uno." and, 0.4 s later, "¡Dos, tres, cuatro!".
        let (markers, counted_in) = read_announcement("Coro, Uno.", Some("¡Dos, tres, cuatro!"), None);
        assert_eq!(
            markers,
            vec![AnnouncedMarker {
                kind: "chorus",
                variant: None
            }]
        );
        assert!(counted_in);
        // Alone, the number is the variant.
        assert_eq!(
            read_announcement("Coro, Uno.", None, None).0,
            vec![AnnouncedMarker {
                kind: "chorus",
                variant: Some(1)
            }]
        );
    }

    #[test]
    fn a_cue_with_a_count_in_is_counted_in() {
        assert!(read_announcement("Toda la banda.", Some("Tres, cuatro."), None).1);
        assert!(read_announcement("Toda la banda, tres, cuatro.", None, None).1);
        assert!(!read_announcement("Toda la banda.", None, None).1);
        assert!(!read_announcement("Coro 2.", None, None).1);
    }

    #[test]
    fn a_bare_count_is_recognised_as_one() {
        assert!(is_count("5, 6, Uno, dos, tres, cuatro, cinco, seis.", None));
        assert!(is_count("Uno.", None));
        assert!(!is_count("Coro, dos, tres, cuatro.", None));
        assert!(!is_count("", None));
    }

    #[test]
    fn a_count_reads_as_its_numbers() {
        // Real: the start of a Spanish and an English guide.
        assert_eq!(
            count_numbers("Uno, dos, uno, dos, tres, cuatro.", None),
            vec![1, 2, 1, 2, 3, 4]
        );
        assert_eq!(count_numbers("1, 2, 1, 2, 3, 4.", None), vec![1, 2, 1, 2, 3, 4]);
        assert_eq!(count_numbers("One, two, three, four.", None), vec![1, 2, 3, 4]);
        assert_eq!(count_numbers("Siete, ocho.", None), vec![7]);
    }

    #[test]
    fn counts_and_unknown_words_name_nothing() {
        assert!(parsed("Uno.").is_empty());
        assert!(parsed("5, 6, Uno, dos, tres, cuatro, cinco, seis.").is_empty());
        assert!(parsed("Repite, dos, tres, cuatro.").is_empty());
        assert!(parsed("¡Vir frayne!").is_empty());
        assert!(parsed("").is_empty());
    }

    fn parsed_in(code: &str, text: &str) -> Vec<(&'static str, Option<u8>)> {
        let language = libretracks_core::guide_languages::find(code).expect(code);
        parse_announcement_in(text, Some(&language))
            .into_iter()
            .map(|marker| (marker.kind, marker.variant))
            .collect()
    }

    #[test]
    fn other_languages_are_read_with_their_own_words() {
        for (code, text, expected) in [
            ("pt", "Refrão, dois, três, quatro.", vec![("chorus", None)]),
            ("pt", "Pré-refrão.", vec![("pre_chorus", None)]),
            ("pt", "Estrofe dois.", vec![("verse", Some(2))]),
            ("fr", "Refrain !", vec![("chorus", None)]),
            ("fr", "Couplet 2, entrée de la batterie.", vec![("verse", Some(2)), ("drums_in", None)]),
            ("de", "Strophe zwei.", vec![("verse", Some(2))]),
            ("it", "Ritornello, due, tre, quattro.", vec![("chorus", None)]),
            ("uk", "Приспів, два, три, чотири.", vec![("chorus", None)]),
            ("uk", "Куплет 2.", vec![("verse", Some(2))]),
            ("uk", "Заспів, два, три, чотири.", vec![("post_chorus", None)]),
            // As the Ukrainian voice guide says it.
            ("uk", "Повтор! Усі разом!", vec![("vamp", None), ("all_in", None)]),
            ("uk", "Повільно наростаємо.", vec![("slowly_build", None)]),
            ("uk", "Басове соло.", vec![("bass_solo", None)]),
            ("ru", "Припев! Вступают барабаны.", vec![("chorus", None), ("drums_in", None)]),
            ("ko", "후렴 2", vec![("chorus", Some(2))]),
            ("ko", "벌스원", vec![("verse", Some(1))]),
            ("ko", "프리 코러스", vec![("pre_chorus", None)]),
            ("zh", "副歌二三四", vec![("chorus", None)]),
            ("zh", "主歌2,鼓进", vec![("verse", Some(2)), ("drums_in", None)]),
            ("ja", "サビ、二、三、四", vec![("chorus", None)]),
            // English words are understood in any guide.
            ("uk", "Bridge 2", vec![("bridge", Some(2))]),
        ] {
            assert_eq!(parsed_in(code, text), expected, "{code}: {text}");
        }
        // Without its language, the French refrain is a refrain.
        assert_eq!(parsed("Refrain!"), vec![("refrain", None)]);
    }

    #[test]
    fn other_languages_count_too() {
        for (code, text) in [
            ("uk", "Раз, два, три, чотири."),
            ("zh", "一二三四"),
            ("ko", "하나 둘 셋 넷"),
            ("ja", "ワン、ツー、スリー、フォー"),
            ("de", "eins, zwei, drei, vier"),
        ] {
            let language = libretracks_core::guide_languages::find(code).unwrap();
            assert!(is_count(text, Some(&language)), "{code}");
            assert_eq!(count_numbers(text, Some(&language)), vec![1, 2, 3, 4], "{code}");
        }
    }
}
