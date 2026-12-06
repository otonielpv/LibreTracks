//! Speech recognition for "Analizar canción": reads a guide track's
//! announcements ("Verso 3, entra batería") whatever the voice.
//!
//! whisper.cpp (via `whisper-rs`) with the multilingual `base` model,
//! quantised (57 MB), downloaded once on demand from the whisper.cpp model
//! repository and checked against its SHA-256. Desktop only for now: on
//! Android and iOS whisper.cpp is not built yet, and the guide analysis falls
//! back to the app's voice clips. See docs/plans/completed/song-analysis/04.

use serde::Serialize;
use tauri::{AppHandle, Manager};

pub const SPEECH_MODEL_PROGRESS_EVENT: &str = "speech-model-progress";

const MODEL_FILE: &str = "ggml-base-q5_1.bin";
const MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base-q5_1.bin";
const MODEL_SHA256: &str = "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898";
const MODEL_BYTES: u64 = 59_707_625;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelStatus {
    /// Speech recognition is built for this platform.
    pub supported: bool,
    /// The model is on disk.
    pub downloaded: bool,
    pub size_bytes: u64,
    /// Why it is not supported here: `"cpu"` = this processor lacks an
    /// instruction set the recogniser needs.
    pub unsupported_reason: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelProgressPayload {
    fraction: f64,
}

fn model_path(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path()
        .app_local_data_dir()
        .ok()
        .map(|dir| dir.join("models").join(MODEL_FILE))
}

/// The model file, once downloaded.
pub(crate) fn ready_model(app: &AppHandle) -> Option<std::path::PathBuf> {
    model_path(app).filter(|path| path.is_file())
}

#[tauri::command(async)]
pub fn speech_model_status(app: AppHandle) -> SpeechModelStatus {
    SpeechModelStatus {
        supported: missing_cpu_features().is_none(),
        unsupported_reason: missing_cpu_features().map(|_| SpeechUnavailable::Cpu.as_str()),
        downloaded: ready_model(&app).is_some(),
        size_bytes: MODEL_BYTES,
    }
}

#[tauri::command]
pub async fn download_speech_model(app: AppHandle) -> Result<SpeechModelStatus, String> {
    use futures_util::StreamExt;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    use tauri::Emitter;

    let path = model_path(&app).ok_or_else(|| "No app data folder".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let partial = path.with_extension("part");
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60 * 30))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(MODEL_URL)
        .send()
        .await
        .map_err(|e| format!("download request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("download returned HTTP {}", response.status()));
    }
    let total = response
        .content_length()
        .filter(|&l| l > 0)
        .unwrap_or(MODEL_BYTES);
    libretracks_project::ensure_free_space(&partial, total, 64 * 1024 * 1024)
        .map_err(|error| error.to_string())?;
    let mut file = std::fs::File::create(&partial).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_percent = u64::MAX;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        // A dropped connection or a full disk leaves no `.part` behind.
        let written = chunk
            .map_err(|e| format!("download stream error: {e}"))
            .and_then(|chunk| file.write_all(&chunk).map(|()| chunk).map_err(|e| e.to_string()));
        let chunk = match written {
            Ok(chunk) => chunk,
            Err(error) => {
                drop(file);
                let _ = std::fs::remove_file(&partial);
                return Err(error);
            }
        };
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        let percent = downloaded.min(total) * 100 / total;
        if percent != last_percent {
            last_percent = percent;
            let _ = app.emit(
                SPEECH_MODEL_PROGRESS_EVENT,
                ModelProgressPayload {
                    fraction: percent as f64 / 100.0,
                },
            );
        }
    }
    drop(file);
    let digest = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if digest != MODEL_SHA256 {
        let _ = std::fs::remove_file(&partial);
        return Err("The downloaded model is damaged (checksum mismatch)".to_string());
    }
    std::fs::rename(&partial, &path).map_err(|e| e.to_string())?;
    Ok(speech_model_status(app))
}

pub(crate) use libretracks_speech::WhisperTranscriber;

/// Why speech recognition did not read the guide, for the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpeechUnavailable {
    /// The CPU lacks an instruction set whisper.cpp was built for.
    Cpu,
    /// The recogniser died, hung or would not load; the guide was read with
    /// the voice clips.
    Crashed,
}

impl SpeechUnavailable {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Cpu => "cpu",
            Self::Crashed => "crashed",
        }
    }
}

/// The recogniser "Analizar canción" uses for a guide. On desktop whisper.cpp
/// runs in a child process (see `speech_worker`), so a crash in it cannot
/// close the app. Phones cannot start a copy of the app: there it runs
/// in-process, behind the same CPU check.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) type GuideRecogniser = super::speech_worker::WorkerTranscriber;
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) type GuideRecogniser = WhisperTranscriber;

pub(crate) fn start_recogniser(
    model: &std::path::Path,
    cancelled: Box<dyn Fn() -> bool + Send>,
) -> Result<GuideRecogniser, SpeechUnavailable> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        super::speech_worker::WorkerTranscriber::start(model, cancelled)
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        if missing_cpu_features().is_some() {
            return Err(SpeechUnavailable::Cpu);
        }
        WhisperTranscriber::load(model, cancelled).ok_or(SpeechUnavailable::Crashed)
    }
}

/// Why this computer cannot run speech recognition at all, or `None`.
///
/// whisper.cpp inside the app is built for AVX, AVX2, FMA and F16C (fast on
/// any CPU since ~2013). Older CPUs (Pentium/Celeron, pre-Haswell Intel,
/// pre-2015 AMD) would crash on its first instruction (0xc000001d): on
/// desktop they run the compatible worker shipped next to the app instead
/// (`lt-speech-worker`, plain SSE2). Only without that worker is there no
/// speech recognition.
pub(crate) fn missing_cpu_features() -> Option<String> {
    let missing = libretracks_speech::missing_cpu_features_for_fast_build()?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if super::speech_worker::compat_worker_path().is_some() {
        return None;
    }
    Some(missing)
}

