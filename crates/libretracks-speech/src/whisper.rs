//! whisper.cpp (via `whisper-rs`) reading a guide track's announcements
//! ("Verso 3, entra batería") whatever the voice. The model, the prompts and
//! the decoding parameters live here so the app and the compatible worker
//! (`lt-speech-worker`, built without AVX for older CPUs) are the same code.

use std::sync::Arc;

use libretracks_analysis::guide_text::{count_numbers, parse_announcement_in};
use libretracks_analysis::Transcriber;
use libretracks_core::guide_languages::{self, GuideLanguage};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

/// What a guide may say, given to the recogniser as context: lone words
/// are guessed far better when the vocabulary is known ("Coro", not
/// "Godo").
const PROMPT_ES: &str = concat!(
    "Intro, Verso 1, Verso 2, Pre coro, Coro, Puente, Instrumental, Interludio, Solo, ",
    "Final, Tag, Vamp, Exhortación, Toda la banda, Entra batería, Subir intensidad, ",
    "Bajar intensidad, Suave, Uno, dos, tres, cuatro."
);
const PROMPT_EN: &str = concat!(
    "Intro, Verse 1, Verse 2, Pre chorus, Chorus, Bridge, Instrumental, Interlude, Solo, ",
    "Outro, Ending, Tag, Vamp, Turnaround, Breakdown, All in, Drums in, Build, Softly, ",
    "One, two, three, four."
);

/// A language the guide may be in. Spanish and English have their prompt here
/// and their words in `section_vocab`; the rest come from `guide_languages`.
#[derive(Clone)]
enum Language {
    Spanish,
    English,
    Other(Arc<GuideLanguage>),
}

impl Language {
    fn code(&self) -> &str {
        match self {
            Self::Spanish => "es",
            Self::English => "en",
            Self::Other(language) => &language.code,
        }
    }

    fn prompt(&self) -> &str {
        match self {
            Self::Spanish => PROMPT_ES,
            Self::English => PROMPT_EN,
            Self::Other(language) => &language.prompt,
        }
    }

    fn table(&self) -> Option<&GuideLanguage> {
        match self {
            Self::Other(language) => Some(language),
            _ => None,
        }
    }
}

pub struct WhisperTranscriber {
    state: WhisperState,
    // Kept alive for the state.
    _context: WhisperContext,
    language: Language,
    threads: i32,
    cancelled: Box<dyn Fn() -> bool + Send>,
}

impl WhisperTranscriber {
    pub fn load(
        model: &std::path::Path,
        cancelled: Box<dyn Fn() -> bool + Send>,
    ) -> Option<Self> {
        if crate::missing_cpu_features().is_some() {
            return None;
        }
        let context = WhisperContext::new_with_params(
            model.to_str()?,
            WhisperContextParameters::default(),
        )
        .ok()?;
        let state = context.create_state().ok()?;
        // A quarter of the cores, 2 to 4: measured on a 20-core machine,
        // 4 threads use ~25 % less CPU in all than 8 (whisper scales
        // sublinearly) and leave room for playback, for ~3 s more a song.
        // A phone has 6 to 8 cores and nothing else to do meanwhile: half.
        let share = if cfg!(any(target_os = "android", target_os = "ios")) {
            2
        } else {
            4
        };
        let threads = std::thread::available_parallelism()
            .map(|n| (n.get() / share).clamp(2, 4))
            .unwrap_or(2) as i32;
        Some(Self {
            state,
            _context: context,
            language: Language::Spanish,
            threads,
            cancelled,
        })
    }
}

fn params(threads: i32, language: &str) -> FullParams<'_, 'static> {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(Some(language));
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_print_special(false);
    params.set_single_segment(true);
    params.set_no_context(true);
    params.set_n_threads(threads);
    // No timestamps and no retries at a higher temperature: an
    // announcement is a few words, and the retries only cost time (same
    // transcripts on the validation guides, with or without them).
    params.set_no_timestamps(true);
    params.set_temperature_inc(0.0);
    // A few words: a runaway repetition ("Bridge, Bridge, …") stops here
    // instead of costing seconds.
    params.set_max_tokens(MAX_TOKENS);
    params
}

/// Encoder window for an announcement, in 20 ms frames: 15 s instead of
/// whisper's 30 s halves the time per announcement (Digno es el Señor
/// 19.9 → 9.3 s, same labels on the three validation guides). 10 s
/// started to fail ("Deguitara", "Bridge, Bridge, …"). Always the same
/// size: a size that changes per call rebuilds whisper's graph each time
/// and was slower than the full window.
const ANNOUNCEMENT_AUDIO_CTX: i32 = 750;
/// Longer speech than this keeps the full window.
const ANNOUNCEMENT_CTX_MAX_SECONDS: f64 = 14.0;
const MAX_TOKENS: i32 = 48;
/// Whisper's input rate (the analysis hands it 16 kHz mono).
const WHISPER_RATE: f64 = 16_000.0;

/// The multilingual models end their vocabulary with these many tokens that
/// are not words (languages, tasks, timestamps).
const SPECIAL_TOKENS: i32 = 51865 - 50257;
/// Spanish or English with at least this chance is worth comparing.
const DOUBT_CHANCE: f32 = 0.05;
/// Above this chance the detected language is taken without comparing.
const SURE_CHANCE: f32 = 0.9;

impl WhisperTranscriber {
    /// In-process recognition never fails "on the side" like the worker:
    /// if it crashes, so does the app.
    #[allow(dead_code)]
    pub fn failed(&self) -> bool {
        false
    }

    /// The languages with a vocabulary, likeliest first, with their chance
    /// among themselves.
    fn likely_languages(&mut self, speech: &[f32]) -> Option<Vec<(Language, f32)>> {
        let threads = self.threads as usize;
        self.state.pcm_to_mel(speech, threads).ok()?;
        let (_, chances) = self.state.lang_detect(0, threads).ok()?;
        let mut languages: Vec<(Language, f32)> = [Language::Spanish, Language::English]
            .into_iter()
            .chain(guide_languages::all().into_iter().map(Language::Other))
            .filter_map(|language| {
                let id = whisper_rs::get_lang_id(language.code())?;
                let chance = *chances.get(usize::try_from(id).ok()?)?;
                Some((language, chance))
            })
            .collect();
        let total: f32 = languages.iter().map(|(_, chance)| chance).sum();
        if total <= 0.0 {
            return None;
        }
        for (_, chance) in &mut languages {
            *chance /= total;
        }
        languages.sort_by(|a, b| b.1.total_cmp(&a.1));
        Some(languages)
    }

    /// The vocabulary explains something of the announcement.
    fn is_known(text: &str, language: &Language) -> bool {
        !parse_announcement_in(text, language.table()).is_empty()
            || !count_numbers(text, language.table()).is_empty()
    }

    /// How sure whisper is of the words it last heard: the mean logarithm of
    /// their probability.
    fn confidence(&self) -> f32 {
        let first_special = self.state.n_vocab() - SPECIAL_TOKENS;
        let (mut total, mut words) = (0.0, 0);
        for segment in self.state.as_iter() {
            for token in (0..segment.n_tokens()).filter_map(|at| segment.get_token(at)) {
                if token.token_id() < first_special {
                    total += token.token_probability().max(1e-6).ln();
                    words += 1;
                }
            }
        }
        if words == 0 {
            return f32::NEG_INFINITY;
        }
        total / words as f32
    }

    /// `short` listens with the short context, several times faster.
    fn hear(&mut self, speech: &[f32], language: &Language, short: bool) -> Option<String> {
        let mut params = params(self.threads, language.code());
        if short && speech.len() as f64 <= ANNOUNCEMENT_CTX_MAX_SECONDS * WHISPER_RATE {
            params.set_audio_ctx(ANNOUNCEMENT_AUDIO_CTX);
        }
        params.set_initial_prompt(language.prompt());
        self.state.full(params, speech).ok()?;
        let text: String = self.state.as_iter().map(|segment| segment.to_string()).collect();
        let text = text.trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

impl Transcriber for WhisperTranscriber {
    /// The likeliest language with a vocabulary. Whisper is sure of nearly
    /// all, but it may take Spanish for Portuguese ("Verso, dos, tres"): then
    /// each gets a listen, and Portuguese must sound clearer than Spanish.
    /// Measured on 20 real guides and 15 languages of synthetic ones.
    fn detect_language(&mut self, speech: &[f32]) -> Option<String> {
        if speech.is_empty() || (self.cancelled)() {
            return None;
        }
        let languages = self.likely_languages(speech)?;
        let (mut best, chance) = languages[0].clone();
        let common = languages.into_iter().find(|(language, chance)| {
            language.table().is_none() && *chance >= DOUBT_CHANCE
        });
        if let (Some(_), true, Some((common, _))) = (best.table(), chance < SURE_CHANCE, common) {
            self.hear(speech, &best, true);
            let confidence = self.confidence();
            self.hear(speech, &common, true);
            if self.confidence() >= confidence {
                best = common;
            }
        }
        self.language = best;
        self.language.table().map(|language| language.code.clone())
    }

    fn transcribe(&mut self, speech: &[f32]) -> Option<String> {
        if speech.is_empty() || (self.cancelled)() {
            return None;
        }
        let language = self.language.clone();
        let text = self.hear(speech, &language, true);
        let known = |text: &Option<String>| {
            text.as_ref().is_some_and(|text| Self::is_known(text, &language))
        };
        if known(&text) || (self.cancelled)() {
            return text;
        }
        // Not a word it knows: the short context garbles some lone words
        // ("Refrain" in French or German), so listen again with all of it.
        let again = self.hear(speech, &language, false);
        if known(&again) { again } else { text }
    }
}
