//! whisper.cpp (via `whisper-rs`) reading a guide track's announcements
//! ("Verso 3, entra batería") whatever the voice. The model, the prompts and
//! the decoding parameters live here so the app and the compatible worker
//! (`lt-speech-worker`, built without AVX for older CPUs) are the same code.

use libretracks_analysis::Transcriber;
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

pub struct WhisperTranscriber {
    state: WhisperState,
    // Kept alive for the state.
    _context: WhisperContext,
    language: &'static str,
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
            language: "es",
            threads,
            cancelled,
        })
    }
}

fn params(threads: i32, language: &'static str) -> FullParams<'static, 'static> {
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

impl WhisperTranscriber {
    /// In-process recognition never fails "on the side" like the worker:
    /// if it crashes, so does the app.
    #[allow(dead_code)]
    pub fn failed(&self) -> bool {
        false
    }
}

impl Transcriber for WhisperTranscriber {
    fn detect_language(&mut self, speech: &[f32]) {
        if speech.is_empty() || (self.cancelled)() {
            return;
        }
        let mut params = params(self.threads, "auto");
        params.set_detect_language(true);
        if self.state.full(params, speech).is_err() {
            return;
        }
        let detected =
            whisper_rs::get_lang_str(self.state.full_lang_id_from_state()).unwrap_or("es");
        // Only Spanish and English have a vocabulary. A lone Spanish word
        // is often taken for Portuguese, Italian or Galician.
        self.language = match detected {
            "en" => "en",
            _ => "es",
        };
    }

    fn transcribe(&mut self, speech: &[f32]) -> Option<String> {
        if speech.is_empty() || (self.cancelled)() {
            return None;
        }
        let language = self.language;
        let mut params = params(self.threads, language);
        if speech.len() as f64 <= ANNOUNCEMENT_CTX_MAX_SECONDS * WHISPER_RATE {
            params.set_audio_ctx(ANNOUNCEMENT_AUDIO_CTX);
        }
        params.set_initial_prompt(if language == "en" {
            PROMPT_EN
        } else {
            PROMPT_ES
        });
        self.state.full(params, speech).ok()?;
        let text: String = self
            .state
            .as_iter()
            .map(|segment| segment.to_string())
            .collect();
        let text = text.trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}
