//! Rust FFI bindings for the LibreTracks C++ Audio Engine v2.
//!
//! Exposes a safe `Engine` wrapper around the raw C ABI.
//! The C++ shared library is loaded at link time (build.rs).

mod channel_probe;
mod commands;
mod error;
mod events;
mod ffi;
mod render;
mod samples;
mod trigger;
mod snapshot;

#[cfg(test)]
mod tests;

pub use channel_probe::*;
pub use commands::*;
pub use error::EngineError;
pub use events::*;
pub use render::*;
pub use samples::*;
pub use trigger::*;
pub use snapshot::*;

use ffi::*;
use serde::Deserialize;

// ---------------------------------------------------------------------------
// Safe wrapper
// ---------------------------------------------------------------------------

/// A handle to the C++ audio engine.
///
/// ## Thread safety
/// `Engine` is `Send` but not `Sync`.  All interaction should go through a
/// single command thread (the Tauri async handler).
pub struct Engine {
    handle: *mut LtEngine,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SourcePeaks {
    pub sample_rate: u32,
    pub duration_frames: i64,
    pub resolution_frames: usize,
    pub min_peaks: Vec<f32>,
    pub max_peaks: Vec<f32>,
    pub min_peaks_right: Vec<f32>,
    pub max_peaks_right: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct SourcePeaksWindow {
    pub sample_rate: u32,
    pub start_frame: i64,
    pub end_frame: i64,
    pub bucket_count: usize,
    pub min_peaks: Vec<f32>,
    pub max_peaks: Vec<f32>,
    pub min_peaks_right: Vec<f32>,
    pub max_peaks_right: Vec<f32>,
}

#[derive(Debug, Deserialize)]
struct SourcePeaksResponse {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    sample_rate: u32,
    #[serde(default)]
    duration_frames: i64,
    #[serde(default)]
    resolution_frames: usize,
    #[serde(default)]
    min_peaks: Vec<f32>,
    #[serde(default)]
    max_peaks: Vec<f32>,
    #[serde(default)]
    min_peaks_right: Vec<f32>,
    #[serde(default)]
    max_peaks_right: Vec<f32>,
}

/// E2E: the most recent final stereo output frames captured by the mixer.
#[derive(Debug, Clone)]
pub struct OutputCapture {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

#[derive(Debug, Deserialize)]
struct OutputCaptureResponse {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    sample_rate: u32,
    #[serde(default)]
    left: Vec<f32>,
    #[serde(default)]
    right: Vec<f32>,
}

// SAFETY: EngineImpl internally synchronises its state.  The Rust wrapper
// does not expose &-sharing across threads.
unsafe impl Send for Engine {}

/// A detached handle for loading an ambient-pad key WITHOUT holding the host's
/// engine lock. The host briefly locks to obtain this (via `Engine::pad_loader`)
/// then releases the lock and runs the (slow) decode through it, so a ~15-min
/// MP3 decode never stalls playback or snapshots. The underlying FFI decodes on
/// the calling thread and swaps the clip in atomically (realtime-safe). Only
/// valid while the engine it came from is alive; the host guarantees that (the
/// engine is never dropped between obtaining the loader and using it).
#[derive(Clone, Copy)]
pub struct PadClipLoader {
    handle: *mut LtEngine,
}

// SAFETY: the FFI target only decodes a file and performs an atomic shared_ptr
// swap into the mixer; it touches no non-thread-safe engine state. It is
// therefore safe to invoke from a worker thread while the engine's own lock is
// not held.
unsafe impl Send for PadClipLoader {}

impl PadClipLoader {
    /// Decode `<pads_dir>/<pad_id>/<key>.<ext>` and swap it into the pad
    /// renderer. Blocks for the decode duration (call off the engine lock, e.g.
    /// on a blocking task). `sample_rate <= 0` uses the current device rate.
    /// Returns whether the renderer now holds a playable clip for that key:
    /// false when the file is missing or could not be decoded. A key already
    /// loaded from the same unchanged file returns at once without decoding.
    pub fn load(&self, pads_dir: &str, pad_id: &str, key: i32, sample_rate: i32) -> bool {
        let pads_dir = match std::ffi::CString::new(pads_dir) {
            Ok(v) => v,
            Err(_) => return false,
        };
        let pad_id = match std::ffi::CString::new(pad_id) {
            Ok(v) => v,
            Err(_) => return false,
        };
        unsafe {
            lt_audio_engine_load_pad_clip(
                self.handle,
                pads_dir.as_ptr(),
                pad_id.as_ptr(),
                key,
                sample_rate,
            ) != 0
        }
    }
}

impl Engine {
    /// Allocate a new engine instance.
    pub fn new() -> Result<Self, EngineError> {
        let handle = unsafe { lt_audio_engine_create() };
        if handle.is_null() {
            return Err(EngineError::CreateFailed);
        }
        Ok(Self { handle })
    }

    pub fn initialize(&self) -> Result<(), EngineError> {
        let rc = unsafe { lt_audio_engine_initialize(self.handle) };
        lt_result_to_rust(rc)
    }

    pub fn shutdown(&self) -> Result<(), EngineError> {
        let rc = unsafe { lt_audio_engine_shutdown(self.handle) };
        lt_result_to_rust(rc)
    }

    /// Hand cached audio memory back when the OS reports pressure (Android's
    /// `onTrimMemory`). Returns bytes freed.
    ///
    /// `keep_per_source` blocks of each source survive, so a performance in
    /// progress keeps its read-ahead window — it may glitch, it will not go
    /// silent. Pass 0 only when nothing is playing.
    pub fn release_cached_audio(&self, keep_per_source: u32) -> u64 {
        unsafe { lt_audio_engine_release_cached_audio(self.handle, keep_per_source) }
    }

    pub fn version(&self) -> String {
        let ptr = unsafe { lt_audio_engine_get_version(self.handle) };
        if ptr.is_null() {
            return "0.0.0".into();
        }
        unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned() }
    }

    pub fn diagnostics(&self) -> String {
        let ptr = unsafe { lt_audio_engine_get_diagnostics(self.handle) };
        if ptr.is_null() {
            return "{}".into();
        }
        unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned() }
    }

    pub fn send_command(&self, cmd: &EngineCommand) -> Result<(), EngineError> {
        let json =
            serde_json::to_string(cmd).map_err(|e| EngineError::Serialization(e.to_string()))?;
        let log_failures = audio_debug_enabled();
        let json_for_log = if log_failures {
            Some(json.clone())
        } else {
            None
        };
        let c_str =
            std::ffi::CString::new(json).map_err(|e| EngineError::Serialization(e.to_string()))?;
        // Snapshot of the device.last_error BEFORE the command so we can
        // distinguish a fresh error caused by this command from a stale
        // one left over from a previous failure (e.g. bootstrap failed to
        // open the output device → last_error stays "Couldn't open the
        // output device!" forever, and every subsequent unrelated failure
        // would surface that wrong message).
        let last_error_before = self
            .get_snapshot()
            .ok()
            .map(|s| s.device.last_error)
            .unwrap_or_default();
        let rc = unsafe { lt_audio_engine_send_command(self.handle, c_str.as_ptr()) };
        match lt_result_to_rust(rc) {
            Ok(()) => Ok(()),
            Err(error) => {
                // Pull the post-command last_error and report it only if
                // it's different from the snapshot we took before — that
                // way we surface the real cause of *this* failure instead
                // of an outdated message.
                let last_error_after = self
                    .get_snapshot()
                    .ok()
                    .map(|s| s.device.last_error)
                    .unwrap_or_default();
                let detail =
                    if last_error_after != last_error_before && !last_error_after.is_empty() {
                        Some(last_error_after.clone())
                    } else {
                        None
                    };
                let command_kind = command_tag(cmd);
                if let Some(ref payload) = json_for_log {
                    let truncated_json = truncate_command_json(payload);
                    eprintln!(
                        "[engine] send_command failed: kind={command_kind} error={error:?} \
                         fresh_detail={detail:?} stale_last_error={last_error_after:?} \
                         payload={truncated_json}"
                    );
                }
                Err(match (error, detail) {
                    (EngineError::InvalidCommand, Some(message)) => {
                        EngineError::Internal(format!("{command_kind}: {message}"))
                    }
                    (EngineError::InvalidCommand, None) => EngineError::Internal(format!(
                        "{command_kind}: engine returned invalid-command with no fresh \
                         detail (stale device.last_error: {last_error_after:?})"
                    )),
                    (other, Some(message)) => {
                        EngineError::Internal(format!("{command_kind}: {other}: {message}"))
                    }
                    (other, None) => other,
                })
            }
        }
    }

    /// Service control-thread housekeeping tasks (pitch repair etc.).
    /// Call once before dispatching a batch of `send_command` calls.
    pub fn service_control_thread(&self) {
        unsafe { lt_audio_engine_service_control_thread(self.handle) };
    }

    /// Obtain a detached [`PadClipLoader`] for decoding a pad key off the host's
    /// engine lock. Grab this under a brief lock, drop the lock, then call
    /// `.load(...)` so the slow MP3 decode never blocks playback/snapshots.
    pub fn pad_loader(&self) -> PadClipLoader {
        PadClipLoader {
            handle: self.handle,
        }
    }

    /// [`SampleLoader`] para las muestras de loops y one shots: se obtiene
    /// bajo un lock breve y se usa sin él, como `pad_loader`.
    pub fn sample_loader(&self) -> SampleLoader {
        SampleLoader {
            handle: self.handle,
        }
    }

    /// Disparo rápido (one shots y controles de loop): sin JSON ni snapshot.
    pub fn trigger(&self, kind: TriggerKind, index: i32, value: i32) -> TriggerOutcome {
        self.trigger_handle().trigger(kind, index, value)
    }

    /// [`EngineTrigger`] para disparar sin el lock del motor (UI, MIDI).
    pub fn trigger_handle(&self) -> EngineTrigger {
        EngineTrigger {
            handle: self.handle,
        }
    }

    /// Drain all pending events from the engine.
    /// Returns `None` when the queue is empty.
    pub fn poll_event(&self) -> Option<EngineEvent> {
        let ptr = unsafe { lt_audio_engine_poll_event(self.handle) };
        if ptr.is_null() {
            return None;
        }
        let s = unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy() };
        serde_json::from_str(&s).ok()
    }

    /// Drain all available events into a `Vec`.
    pub fn drain_events(&self) -> Vec<EngineEvent> {
        let mut events = Vec::new();
        while let Some(ev) = self.poll_event() {
            events.push(ev);
        }
        events
    }

    pub fn get_snapshot(&self) -> Result<EngineSnapshot, EngineError> {
        let ptr = unsafe { lt_audio_engine_get_snapshot(self.handle) };
        if ptr.is_null() {
            return Err(EngineError::SnapshotFailed);
        }
        let s = unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy() };
        serde_json::from_str(&s).map_err(|e| EngineError::Serialization(e.to_string()))
    }

    /// `get_snapshot` without the per-source state: `source_states` comes back
    /// empty and `source_cache.disk_bytes_used` 0. Its cost does not grow with
    /// the session, so it is the one to call many times a second (meters).
    pub fn get_meter_snapshot(&self) -> Result<EngineSnapshot, EngineError> {
        let ptr = unsafe { lt_audio_engine_get_meter_snapshot(self.handle) };
        if ptr.is_null() {
            return Err(EngineError::SnapshotFailed);
        }
        let s = unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy() };
        serde_json::from_str(&s).map_err(|e| EngineError::Serialization(e.to_string()))
    }

    /// Last rendered block's (instant, frame) and the output latency, read
    /// through a plain C struct: no JSON, no locks (redundancy step 02).
    /// None until the engine has rendered a block.
    pub fn audio_clock(&self) -> Option<AudioClockReading> {
        let mut raw = ffi::LtAudioClock::default();
        let result = unsafe { ffi::lt_audio_engine_get_audio_clock(self.handle, &mut raw) };
        if result != ffi::LT_OK || raw.valid == 0 {
            return None;
        }
        Some(AudioClockReading::from_raw(&raw))
    }

    /// RTA del editor de EQ: bandas en dB (log, 20 Hz - 20 kHz) de la pista
    /// elegida con `EngineCommand::SetTrackAnalyzer`. Vacío si no hay.
    /// Hace la FFT en el hilo que llama: nunca desde el de audio.
    pub fn read_track_spectrum(&self) -> Vec<f32> {
        const CAPACITY: usize = 128;
        let mut bands = vec![0.0f32; CAPACITY];
        let written = unsafe {
            ffi::lt_audio_engine_read_track_spectrum(self.handle, bands.as_mut_ptr(), CAPACITY as i32)
        };
        bands.truncate(written.clamp(0, CAPACITY as i32) as usize);
        bands
    }

    pub fn list_devices(&self) -> Result<Vec<DeviceInfo>, EngineError> {
        self.list_devices_ext(false)
    }

    /// Enumerate devices, optionally forcing a full rescan of every backend —
    /// including the one driving the live stream — which reopens the active
    /// device afterwards (brief audio dropout while playing). Used by the
    /// Settings "Refresh audio devices" button; `list_devices()` keeps the
    /// cheap, dropout-free path.
    pub fn list_devices_ext(&self, force_rescan: bool) -> Result<Vec<DeviceInfo>, EngineError> {
        let ptr =
            unsafe { lt_audio_engine_list_devices(self.handle, if force_rescan { 1 } else { 0 }) };
        if ptr.is_null() {
            return Ok(vec![]);
        }
        let s = unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy() };
        serde_json::from_str(&s).map_err(|e| EngineError::Serialization(e.to_string()))
    }

    pub fn source_peaks(
        &self,
        source_id: &str,
        resolution_frames: usize,
    ) -> Result<SourcePeaks, EngineError> {
        let source_id = std::ffi::CString::new(source_id)
            .map_err(|e| EngineError::Serialization(e.to_string()))?;
        let ptr = unsafe {
            lt_audio_engine_get_source_peaks(
                self.handle,
                source_id.as_ptr(),
                resolution_frames.min(i32::MAX as usize) as i32,
            )
        };
        if ptr.is_null() {
            return Err(EngineError::Internal("source peaks returned null".into()));
        }
        let s = unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy() };
        let response: SourcePeaksResponse =
            serde_json::from_str(&s).map_err(|e| EngineError::Serialization(e.to_string()))?;
        if !response.ok {
            return Err(EngineError::Internal(
                response
                    .error
                    .unwrap_or_else(|| "source peaks unavailable".into()),
            ));
        }
        Ok(SourcePeaks {
            sample_rate: response.sample_rate,
            duration_frames: response.duration_frames,
            resolution_frames: response.resolution_frames,
            min_peaks: response.min_peaks,
            max_peaks: response.max_peaks,
            min_peaks_right: response.min_peaks_right,
            max_peaks_right: response.max_peaks_right,
        })
    }

    pub fn source_peaks_window(
        &self,
        source_id: &str,
        start_frame: i64,
        end_frame: i64,
        bucket_count: usize,
    ) -> Result<SourcePeaksWindow, EngineError> {
        if end_frame <= start_frame || bucket_count == 0 {
            return Err(EngineError::Internal("invalid source peak window".into()));
        }
        let source_id = std::ffi::CString::new(source_id)
            .map_err(|e| EngineError::Serialization(e.to_string()))?;
        let view = unsafe {
            lt_audio_engine_get_source_peaks_window(
                self.handle,
                source_id.as_ptr(),
                start_frame,
                end_frame,
                bucket_count.min(i32::MAX as usize) as i32,
            )
        };
        source_peaks_window_from_view(view)
    }

    /// E2E: snapshot the most recent final stereo output for spectral analysis.
    pub fn capture_output_samples(&self) -> Result<OutputCapture, EngineError> {
        let ptr = unsafe { lt_audio_engine_capture_output_samples(self.handle) };
        if ptr.is_null() {
            return Err(EngineError::Internal("output capture returned null".into()));
        }
        let s = unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy() };
        let response: OutputCaptureResponse =
            serde_json::from_str(&s).map_err(|e| EngineError::Serialization(e.to_string()))?;
        if !response.ok {
            return Err(EngineError::Internal(
                response
                    .error
                    .unwrap_or_else(|| "output capture unavailable".into()),
            ));
        }
        Ok(OutputCapture {
            sample_rate: response.sample_rate,
            left: response.left,
            right: response.right,
        })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { lt_audio_engine_destroy(self.handle) };
    }
}

// ---------------------------------------------------------------------------
// Decoding-cache maintenance (engine-independent)
//
// These operate on the on-disk decoded-PCM cache directory, which the C++ side
// resolves from $LIBRETRACKS_CACHE_DIR. They do NOT need a live `Engine`, so a
// host can report or clear the cache from a plain command without holding the
// engine lock.
// ---------------------------------------------------------------------------

/// The effective on-disk decoded-PCM cache directory (honours
/// `LIBRETRACKS_CACHE_DIR`). Empty string if the engine could not resolve it.
pub fn decoding_cache_dir() -> String {
    let ptr = unsafe { lt_audio_engine_source_cache_dir() };
    if ptr.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned() }
}

pub fn file_peaks(file_path: &str, resolution_frames: usize) -> Result<SourcePeaks, EngineError> {
    let file_path =
        std::ffi::CString::new(file_path).map_err(|e| EngineError::Serialization(e.to_string()))?;
    let ptr = unsafe {
        lt_audio_engine_analyze_file_peaks(
            file_path.as_ptr(),
            resolution_frames.min(i32::MAX as usize) as i32,
        )
    };
    source_peaks_from_json(ptr)
}

/// Background worker roles the engine's thread policy knows about. The numbers
/// are the C ABI contract of `lt_audio_engine_recommend_worker_threads`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerRole {
    Decode = 0,
    Fill = 1,
    /// Peak analysis for the UI's waveforms.
    Waveform = 2,
}

/// How many background workers this machine should run for `role`, from the
/// engine's own thread policy (scaled by core count and RAM). Hosts that keep
/// their own pool use this instead of restating the rule, so the two can't
/// drift. Always at least 1, including when the engine isn't linked.
pub fn recommended_worker_threads(role: WorkerRole) -> usize {
    let count = unsafe { lt_audio_engine_recommend_worker_threads(role as i32) };
    count.max(1) as usize
}

/// Peaks for the part of a file analysed so far, handed to the progress
/// callback of [`file_peaks_progressive`]. Owned copies: the analyser's buffers
/// are only valid inside the callback, so they are cloned before it returns.
#[derive(Debug, Clone)]
pub struct SourcePeaksProgress {
    pub sample_rate: u32,
    /// Frames covered by `min_peaks`/`max_peaks` so far.
    pub analyzed_frames: i64,
    /// Frames the file is expected to have in total (0 when unknown).
    pub total_frames: i64,
    pub resolution_frames: usize,
    pub min_peaks: Vec<f32>,
    pub max_peaks: Vec<f32>,
    pub min_peaks_right: Vec<f32>,
    pub max_peaks_right: Vec<f32>,
}

/// Trampoline handed to C. `ctx` is a `*mut &mut dyn FnMut(SourcePeaksProgress)`.
///
/// # Safety
/// Called by the C++ analyser with pointers into its own live buffers; they are
/// copied into owned `Vec`s before the closure runs, so nothing escapes.
unsafe extern "C" fn peak_progress_trampoline(
    ctx: *mut std::ffi::c_void,
    sample_rate: i32,
    analyzed_frames: i64,
    total_frames: i64,
    resolution_frames: i32,
    min_peaks: *const f32,
    max_peaks: *const f32,
    min_peaks_right: *const f32,
    max_peaks_right: *const f32,
    bucket_count: i32,
) {
    if ctx.is_null() || bucket_count <= 0 {
        return;
    }
    let count = bucket_count as usize;
    let copy = |ptr: *const f32| -> Vec<f32> {
        if ptr.is_null() {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(ptr, count) }.to_vec()
        }
    };
    let progress = SourcePeaksProgress {
        sample_rate: sample_rate.max(0) as u32,
        analyzed_frames,
        total_frames,
        resolution_frames: resolution_frames.max(1) as usize,
        min_peaks: copy(min_peaks),
        max_peaks: copy(max_peaks),
        min_peaks_right: copy(min_peaks_right),
        max_peaks_right: copy(max_peaks_right),
    };
    // The callback runs on the analysing thread. A panic here would unwind
    // across the C++ frame (UB), so it is contained.
    let callback = unsafe { &mut *(ctx as *mut &mut dyn FnMut(SourcePeaksProgress)) };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(progress)));
}

/// Same as [`file_peaks`], but calls `on_progress` roughly every 150 ms with
/// the peaks completed so far. Lets a host paint a waveform while it is being
/// analysed instead of showing a placeholder until the whole file is read.
pub fn file_peaks_progressive(
    file_path: &str,
    resolution_frames: usize,
    on_progress: &mut dyn FnMut(SourcePeaksProgress),
) -> Result<SourcePeaks, EngineError> {
    let file_path =
        std::ffi::CString::new(file_path).map_err(|e| EngineError::Serialization(e.to_string()))?;
    let mut callback: &mut dyn FnMut(SourcePeaksProgress) = on_progress;
    let ctx = &mut callback as *mut &mut dyn FnMut(SourcePeaksProgress);
    let ptr = unsafe {
        lt_audio_engine_analyze_file_peaks_progressive(
            file_path.as_ptr(),
            resolution_frames.min(i32::MAX as usize) as i32,
            Some(peak_progress_trampoline),
            ctx.cast(),
        )
    };
    source_peaks_from_json(ptr)
}

/// Total bytes occupied by the on-disk decoded-PCM cache (.rf64 files).
pub fn decoding_cache_size_bytes() -> u64 {
    unsafe { lt_audio_engine_source_cache_size_bytes() }
}

/// Delete all on-disk decoded-PCM cache files. Returns bytes freed.
pub fn purge_decoding_cache() -> u64 {
    unsafe { lt_audio_engine_purge_source_cache() }
}

/// Delete all on-disk decoded-PCM cache files, reporting how many could not be
/// removed. Returns `(bytes_freed, files_failed)`.
///
/// A nonzero failure count means the files are still open. That is the normal
/// state while a session is loaded — the engine streams audio straight out of
/// these files — and on Windows an open file cannot be unlinked. Callers should
/// tell the user to close the session rather than report a successful purge.
pub fn purge_decoding_cache_detailed() -> (u64, u32) {
    let mut failed: u32 = 0;
    let freed = unsafe { lt_audio_engine_purge_source_cache_ex(&mut failed as *mut u32) };
    (freed, failed)
}

/// Something the engine survived without failing any call: a pad that would not
/// decode, a cache file that would not open, a device that died.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EngineProblem {
    pub message: String,
    /// `file.cpp:line` in the engine.
    pub site: String,
}

/// The oldest problem not taken yet. Process-wide: needs no [`Engine`] and
/// never waits for one, so it is safe to call from anywhere.
pub fn take_problem() -> Option<EngineProblem> {
    let ptr = unsafe { lt_audio_engine_take_problem() };
    if ptr.is_null() {
        return None;
    }
    let text = unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy() };
    serde_json::from_str(&text).ok()
}

// ---------------------------------------------------------------------------
// Internal helper
// ---------------------------------------------------------------------------
fn lt_result_to_rust(rc: LtResult) -> Result<(), EngineError> {
    match rc {
        LT_OK => Ok(()),
        LT_ERR_INVALID_HANDLE => Err(EngineError::InvalidHandle),
        LT_ERR_ALREADY_INIT => Err(EngineError::AlreadyInitialized),
        LT_ERR_NOT_INIT => Err(EngineError::NotInitialized),
        LT_ERR_INVALID_COMMAND => Err(EngineError::InvalidCommand),
        LT_ERR_DEVICE => Err(EngineError::Device("device error".into())),
        _ => Err(EngineError::Internal("unknown error code".into())),
    }
}

fn source_peaks_from_json(ptr: *const std::ffi::c_char) -> Result<SourcePeaks, EngineError> {
    if ptr.is_null() {
        return Err(EngineError::Internal("source peaks returned null".into()));
    }
    let s = unsafe { std::ffi::CStr::from_ptr(ptr).to_string_lossy() };
    let response: SourcePeaksResponse =
        serde_json::from_str(&s).map_err(|e| EngineError::Serialization(e.to_string()))?;
    if !response.ok {
        return Err(EngineError::Internal(
            response
                .error
                .unwrap_or_else(|| "source peaks unavailable".into()),
        ));
    }
    Ok(SourcePeaks {
        sample_rate: response.sample_rate,
        duration_frames: response.duration_frames,
        resolution_frames: response.resolution_frames,
        min_peaks: response.min_peaks,
        max_peaks: response.max_peaks,
        min_peaks_right: response.min_peaks_right,
        max_peaks_right: response.max_peaks_right,
    })
}

fn source_peaks_window_from_view(
    view: LtSourcePeaksWindowView,
) -> Result<SourcePeaksWindow, EngineError> {
    if view.ok == 0
        || view.data.is_null()
        || view.sample_rate <= 0
        || view.bucket_count <= 0
        || view.channel_count < 1
        || view.channel_count > 2
    {
        return Err(EngineError::Internal(
            "source peak window unavailable".into(),
        ));
    }
    let buckets = view.bucket_count as usize;
    let planes = (view.channel_count as usize) * 2;
    let expected = buckets
        .checked_mul(planes)
        .and_then(|count| count.checked_mul(std::mem::size_of::<f32>()))
        .ok_or_else(|| EngineError::Serialization("source peak window is too large".into()))?;
    if view.data_len as usize != expected {
        return Err(EngineError::Serialization(format!(
            "source peak window size mismatch: expected {expected}, got {}",
            view.data_len
        )));
    }

    // The C++ view is thread-local and borrowed. Copy it before returning or
    // making another native call, decoding explicit little-endian f32 values.
    let bytes = unsafe { std::slice::from_raw_parts(view.data, expected) };
    let mut decoded = Vec::with_capacity(buckets * planes);
    for raw in bytes.chunks_exact(4) {
        decoded.push(f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]));
    }
    let plane = |index: usize| decoded[index * buckets..(index + 1) * buckets].to_vec();
    Ok(SourcePeaksWindow {
        sample_rate: view.sample_rate as u32,
        start_frame: view.start_frame,
        end_frame: view.end_frame,
        bucket_count: buckets,
        min_peaks: plane(0),
        max_peaks: plane(1),
        min_peaks_right: if planes == 4 { plane(2) } else { vec![] },
        max_peaks_right: if planes == 4 { plane(3) } else { vec![] },
    })
}

#[cfg(test)]
mod source_peak_window_tests {
    use super::*;

    #[test]
    fn decodes_borrowed_stereo_planes_and_copies_them() {
        let values = [-0.5_f32, -0.25, 0.5, 0.75, -0.8, -0.6, 0.8, 0.9];
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let view = LtSourcePeaksWindowView {
            data: bytes.as_ptr(),
            data_len: bytes.len() as u64,
            sample_rate: 48_000,
            channel_count: 2,
            start_frame: 100,
            end_frame: 140,
            bucket_count: 2,
            ok: 1,
        };

        let decoded = source_peaks_window_from_view(view).expect("valid binary view");
        assert_eq!(decoded.min_peaks, vec![-0.5, -0.25]);
        assert_eq!(decoded.max_peaks, vec![0.5, 0.75]);
        assert_eq!(decoded.min_peaks_right, vec![-0.8, -0.6]);
        assert_eq!(decoded.max_peaks_right, vec![0.8, 0.9]);
        assert_eq!((decoded.start_frame, decoded.end_frame), (100, 140));
    }

    #[test]
    fn rejects_malformed_binary_length() {
        let bytes = [0_u8; 4];
        let result = source_peaks_window_from_view(LtSourcePeaksWindowView {
            data: bytes.as_ptr(),
            data_len: bytes.len() as u64,
            sample_rate: 48_000,
            channel_count: 1,
            start_frame: 0,
            end_frame: 10,
            bucket_count: 2,
            ok: 1,
        });
        assert!(matches!(result, Err(EngineError::Serialization(_))));
    }
}

/// Short, human-readable tag for an EngineCommand variant, used in error
/// messages and logs so "Invalid or unknown command" actually tells us
/// *which* command failed. We read it from the serialized JSON to avoid
/// having to update a giant match every time someone adds a variant.
fn command_tag(cmd: &EngineCommand) -> String {
    let serialized = match serde_json::to_value(cmd) {
        Ok(value) => value,
        Err(_) => return "EngineCommand(?)".to_string(),
    };
    serialized
        .get("type")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| "EngineCommand(?)".to_string())
}

/// Avoid dumping a multi-megabyte LoadSession payload into the log.
/// Keeps the first chunk so the kind/tag is visible plus enough context
/// to spot obvious garbage.
fn truncate_command_json(json: &str) -> String {
    const MAX: usize = 512;
    if json.len() <= MAX {
        return json.to_string();
    }
    let mut truncated = json[..MAX].to_string();
    truncated.push_str(&format!("…[truncated, total {} bytes]", json.len()));
    truncated
}

/// Cached check for `LIBRETRACKS_AUDIO_DEBUG`. Used to gate the
/// per-command failure dump in `send_command` so production runs stay
/// quiet but support can flip the env var to get the full trail without
/// recompiling. Cached because it's read on every failed command.
fn audio_debug_enabled() -> bool {
    use std::sync::OnceLock;
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| {
        std::env::var("LIBRETRACKS_AUDIO_DEBUG")
            .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
            .unwrap_or(false)
    })
}
