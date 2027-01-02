use std::{
    collections::{hash_map::DefaultHasher, HashMap, HashSet},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use libretracks_core::{FadeCurve, 
    audible_clip_duration_seconds, effective_bpm_at, warp_timeline_seconds_at, MarkerCategory, Song,
    TempoMarker, TrackKind,
};
use libretracks_remote::RemoteServerHandle;
use lt_audio_engine_v2::{
    ClipUpdate, DeviceInfo, Engine, EngineCommand, EngineError, EngineSnapshot, JumpTarget,
    PlaybackState,
    JumpTargetKind, JumpTrigger, MarkerUpdate, RegionUpdate, SourceRef, TempoMarkerUpdate,
    WarpSegmentUpdate, PitchChangeUpdate,
    TimeSignatureMarkerUpdate, TrackClipUpdate, TrackUpsert,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::audio::idle_suspend::{IdleSuspendPolicy, SuspendAction};
use crate::audio::pitch_prerender;
use crate::audio::wake_prompt::WakePromptPolicy;
use crate::models::{PitchPrepareSummary, SourceReadinessSummary};

use crate::{infra::error::DesktopError, infra::settings::AppSettings};

const ENGINE_SAMPLE_RATE: f64 = 48_000.0;
const ENGINE_V2_FALLBACK_OUTPUT_CHANNELS: usize = 2;
pub(crate) const ENGINE_WAVEFORM_RESOLUTION_FRAMES: usize = 256;

/// Linear gain ceiling for the click, matching the +20 dB top of its fader
/// (`AUX_FADER_SCALE` in packages/shared/src/faderScale.ts) and the engine's
/// own `kMaxAuxGain`.
const MAX_METRONOME_GAIN: f64 = 10.0;

/// The saved setting IS the linear gain the engine should apply — same contract
/// as the voice guide and the pads, which pass their volume straight through.
///
/// This used to be `volume.clamp(0.0, 1.0) * 2.5`: a leftover from when the
/// click fader was a 0..1 slider that needed a fixed boost to be audible. Once
/// the fader became a dB scale reaching +20 dB (linear gain 10), that clamp
/// silently flattened everything above 1.0 — so 0 dB and +20 dB sounded
/// identical no matter how high the engine's own ceiling was raised. Values
/// saved under the old model are migrated once on load (see
/// `AppSettings::migrate_legacy_metronome_volume`).
fn metronome_engine_volume(settings_volume: f64) -> f32 {
    settings_volume.clamp(0.0, MAX_METRONOME_GAIN) as f32
}

/// The whole live pad state, as the engine takes it.
fn pad_config_command(settings: &AppSettings) -> EngineCommand {
    EngineCommand::SetPadConfig {
        enabled: settings.pad_enabled,
        volume: settings.pad_volume as f32,
        route: settings.pad_output.clone(),
        key: settings.pad_key,
        pad_id: settings.pad_id.clone(),
        fade_in_seconds: settings.pad_fade_in_seconds as f32,
        fade_out_seconds: settings.pad_fade_out_seconds as f32,
        crossfade_seconds: settings.pad_crossfade_seconds as f32,
        stop_with_transport: settings.pad_stop_with_transport,
    }
}

/// How long the pads overlap when an automation cue changes the key or pack.
/// A cue's own fade-out has always been its swap time too, so a cue that sets
/// one keeps it; the others use the pad's general crossfade.
pub(crate) fn pad_cue_crossfade_seconds(cue_fade_out: f64, settings: &AppSettings) -> f64 {
    let seconds = if cue_fade_out > 0.0 { cue_fade_out } else { settings.pad_crossfade_seconds };
    seconds.clamp(0.0, 30.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioBackendKind {
    Asio,
    Wasapi,
    CoreAudio,
    Alsa,
    Jack,
    DirectSound,
    Mme,
    /// Android (Oboe → AAudio/OpenSL ES). The Settings UI hides the backend
    /// selector there, but the device descriptors still carry it, and mapping
    /// it to `Unknown` both mislabelled every Android device and logged a
    /// bogus "unknown JUCE typename" line on every device-list refresh.
    Oboe,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSampleFormat {
    F32,
    I16,
    U16,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioBufferSizeRequest {
    Default,
    Fixed(u32),
}

impl Default for AudioBufferSizeRequest {
    fn default() -> Self {
        Self::Default
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputChannelRequest {
    pub channels: Vec<usize>,
}

impl Default for OutputChannelRequest {
    fn default() -> Self {
        Self {
            channels: vec![0, 1],
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceDescriptor {
    pub backend: AudioBackendKind,
    pub backend_id: String,
    pub stable_id: String,
    pub name: String,
    pub display_name: String,
    pub is_default: bool,
    pub max_output_channels: usize,
    pub default_sample_rate: Option<u32>,
    pub supported_sample_rates: Vec<u32>,
    pub supported_buffer_sizes: Vec<u32>,
    pub supported_sample_formats: Vec<AudioSampleFormat>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioOutputDevicesResponse {
    pub devices: Vec<String>,
    pub default_device: Option<String>,
    pub channel_counts: HashMap<String, usize>,
    pub backends: Vec<AudioBackendKind>,
    pub device_descriptors: Vec<AudioDeviceDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioMeterLevel {
    pub track_id: String,
    pub left_peak: f32,
    pub right_peak: f32,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioOutputMeterLevel {
    pub left_peak: f32,
    pub right_peak: f32,
}

/// E2E-only: the most recent final stereo output frames for spectral analysis.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioOutputCapture {
    pub sample_rate: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

/// Emitted as `audio:device_status` whenever the output device's health
/// changes: `fallbackActive: true` means the device died (or never opened)
/// and the engine is running on its internal silent clock while the watchdog
/// retries; `false` means hardware audio is (back) up. The transport bar
/// shows/hides the "no audio output" badge from this event.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceStatusEvent {
    pub fallback_active: bool,
    pub device_name: String,
    pub last_error: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionMeterLevel {
    pub region_id: String,
    pub peak: f32,
    pub left_peak: f32,
    pub right_peak: f32,
}

/// What the meter thread reads from one engine snapshot.
struct MeterFrame {
    tracks: Vec<AudioMeterLevel>,
    regions: Vec<RegionMeterLevel>,
    /// Loops y one shots (`audio:rhythm`).
    rhythm: crate::rhythm::meters::RhythmMeterPayload,
    rhythm_active: bool,
    /// The transport is running: poll at the fast rate.
    playing: bool,
    /// The output stream is suspended while idle: poll at the slowest rate.
    suspended: bool,
}

#[derive(Default)]
struct MeterTick {
    /// `None` when the state lock was busy or the snapshot failed.
    frame: Option<MeterFrame>,
    device_status: Option<AudioDeviceStatusEvent>,
    /// Back in the foreground after a long idle suspension: ask the user to
    /// resume (see `idle_suspend::WAKE_PROMPT_AFTER`).
    idle_wake: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackStartReason {
    InitialPlay,
    ResumePlay,
    Seek,
    ImmediateJump,
    TransportResync,
}

#[derive(Debug)]
pub(crate) struct AudioCommand;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDebugSnapshot {
    pub enabled: bool,
    pub log_commands: bool,
    pub command_count: u64,
    pub last_command: Option<AudioCommandTrace>,
    pub last_restart: Option<AudioOperationSummary>,
    pub last_sync: Option<AudioOperationSummary>,
    pub last_stop: Option<AudioStopSummary>,
    pub runtime_state: AudioRuntimeStateSummary,
    pub playhead: AudioPlayheadEstimate,
    pub backend_counters: AudioBackendCountersSummary,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioCommandTrace {
    pub kind: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioOperationSummary {
    pub reason: Option<String>,
    pub elapsed_ms: f64,
    pub scheduled_clips: usize,
    pub active_sinks: usize,
    pub opened_files: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioStopSummary {
    pub elapsed_ms: f64,
    pub stopped_sinks: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioRuntimeStateSummary {
    pub active_sinks: usize,
    pub files_opened_last_restart: usize,
    pub last_scheduled_clips: usize,
    pub cached_audio_buffers: usize,
    pub fully_cached_audio_buffers: usize,
    pub cached_audio_preload_bytes: usize,
    pub master_gain: f32,
    pub far_seek_cache_status: Option<String>,
    pub far_seek_exact_ready: bool,
    pub far_seek_used_fallback: bool,
    pub far_seek_prepare_requested: bool,
    pub far_seek_swap_to_exact_ms: Option<f64>,
    pub last_seek_path: Option<String>,
    pub last_seek_exact_pitch_hit: bool,
    pub last_seek_fallback_used: bool,
    pub last_seek_source_waited: bool,
    pub source_swap_ms_after_seek: Option<f64>,
    pub starved_frames: u64,
    pub streaming_reader_used_in_zero_latency_mode: bool,
    pub ram_cache_used_mb: usize,
    pub disk_cache_used_mb: usize,
    pub prepare_queue_len: usize,
    pub prepare_active_tasks: usize,
    pub prepare_cancelled_tasks: usize,
    pub source_swap_count: u64,
    pub playback_path: Option<String>,
    pub source_kind: Option<String>,
    pub silence_fallback_count: u64,
    pub last_silence_fallback_position: Option<f64>,
    pub last_silence_fallback_file: Option<String>,
}

impl Default for AudioRuntimeStateSummary {
    fn default() -> Self {
        Self {
            active_sinks: 0,
            files_opened_last_restart: 0,
            last_scheduled_clips: 0,
            cached_audio_buffers: 0,
            fully_cached_audio_buffers: 0,
            cached_audio_preload_bytes: 0,
            master_gain: 1.0,
            far_seek_cache_status: None,
            far_seek_exact_ready: false,
            far_seek_used_fallback: false,
            far_seek_prepare_requested: false,
            far_seek_swap_to_exact_ms: None,
            last_seek_path: None,
            last_seek_exact_pitch_hit: false,
            last_seek_fallback_used: false,
            last_seek_source_waited: false,
            source_swap_ms_after_seek: None,
            starved_frames: 0,
            streaming_reader_used_in_zero_latency_mode: false,
            ram_cache_used_mb: 0,
            disk_cache_used_mb: 0,
            prepare_queue_len: 0,
            prepare_active_tasks: 0,
            prepare_cancelled_tasks: 0,
            source_swap_count: 0,
            playback_path: Some("cpp-v2".into()),
            source_kind: Some("EngineV2".into()),
            silence_fallback_count: 0,
            last_silence_fallback_position: None,
            last_silence_fallback_file: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioBackendCountersSummary {
    pub backend: Option<String>,
    pub device: Option<String>,
    pub sample_rate: u32,
    pub actual_buffer_size: usize,
    pub ring_capacity_frames: usize,
    pub prefill_frames: usize,
    pub prefill_completed: bool,
    pub prefill_available_frames: usize,
    pub callback_count: u64,
    pub callback_min_frames: usize,
    pub callback_max_frames: usize,
    pub valid_rendered_frames: u64,
    pub underrun_frames: u64,
    pub xrun_count: u64,
    pub needs_resync: bool,
    pub stale_drop_count: u64,
    pub resync_count: u64,
    pub realtime_pitch_clip_count: usize,
    pub min_queued_pitch_output_frames: usize,
    pub clip_diagnostics: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPlayheadEstimate {
    pub running: bool,
    pub anchor_position_seconds: Option<f64>,
    pub estimated_position_seconds: Option<f64>,
    pub song_duration_seconds: Option<f64>,
    pub anchor_age_ms: Option<f64>,
    pub last_start_reason: Option<String>,
}

struct ControllerState {
    engine: Option<Engine>,
    settings: AppSettings,
    command_count: u64,
    last_command: Option<AudioCommandTrace>,
    last_restart: Option<AudioOperationSummary>,
    last_sync: Option<AudioOperationSummary>,
    last_stop: Option<AudioStopSummary>,
    running: bool,
    anchor_position_seconds: Option<f64>,
    anchor_started_at: Option<Instant>,
    song_duration_seconds: Option<f64>,
    last_start_reason: Option<String>,
    song_dir: Option<PathBuf>,
    loaded_session_signature: Option<String>,
    /// Resolved audio paths (engine source ids) of the CURRENTLY loaded song.
    /// The engine's SourceManager deliberately persists sources across
    /// LoadSession (so re-opening a session skips the re-decode), which means
    /// `snapshot.source_states` accumulates every source ever registered this
    /// run — the "Preparing audio…" indicator must count only the current
    /// song's sources or the total grows with each session opened (2→4→13).
    current_song_source_ids: HashSet<String>,
    /// Cambio de tono preparado: lo último que recibió el motor por clip, la
    /// reserva que sigue sonando mientras se prepara el audio nuevo.
    prerender_sent: crate::audio::pitch_prerender::SentClips,
    /// Clips con audio preparado tal como se enviaron la última vez (ver
    /// `prerender_signature`): sirve para saber si hay que reenviar la sesión.
    prerender_signature: String,
    /// Installed-pads base directory learned from the normal/manual load path.
    /// Automation reuses it so pack/key changes follow the exact same decoder.
    pads_dir: Option<String>,
    /// The recordings the engine's voice bank was decoded from (see
    /// `voice_bank_key`); `None` until one loads.
    voice_bank: Option<u64>,
    /// When the device watchdog last finished a RecoverOutputDevice attempt.
    /// Rate-limits retries while the engine is on the fallback clock. Measured
    /// from attempt COMPLETION (opens can take seconds on DirectSound), so a
    /// slow failing open never turns into a busy retry loop on the state lock.
    last_device_recovery_attempt: Option<Instant>,
}

impl ControllerState {
    fn new() -> Self {
        Self {
            engine: None,
            settings: AppSettings::default(),
            command_count: 0,
            last_command: None,
            last_restart: None,
            last_sync: None,
            last_stop: None,
            running: false,
            anchor_position_seconds: None,
            anchor_started_at: None,
            song_duration_seconds: None,
            last_start_reason: None,
            song_dir: None,
            loaded_session_signature: None,
            current_song_source_ids: HashSet::new(),
            prerender_sent: Default::default(),
            prerender_signature: String::new(),
            pads_dir: None,
            voice_bank: None,
            last_device_recovery_attempt: None,
        }
    }
}

#[path = "engine_rhythm.rs"]
mod rhythm_bridge;
pub use rhythm_bridge::rhythm_loop_config;

pub struct AudioController {
    state: Mutex<ControllerState>,
    /// Loops de batería y one shots (plan drum-loops): biblioteca, slots del
    /// banco y loops de las canciones. Ver `engine_rhythm.rs` (orden de locks).
    rhythm: Mutex<crate::rhythm::RhythmRuntime>,
    rhythm_sync: Mutex<()>,
    rhythm_trigger: Mutex<Option<lt_audio_engine_v2::EngineTrigger>>,
    rhythm_dropped_triggers: AtomicU64,
    sender: mpsc::Sender<AudioCommand>,
    remote_handle: Mutex<Option<RemoteServerHandle>>,
    /// Kept so realtime paths that mutate the cached settings behind the UI's
    /// back (automation cues) can emit `settings:updated` and keep the
    /// frontend's controls in sync with what the engine is actually doing.
    app_handle: Mutex<Option<AppHandle>>,
    meter_thread_started: AtomicBool,
    meter_thread_stop: Arc<AtomicBool>,
    meter_thread: Mutex<Option<JoinHandle<()>>>,
    /// Set when the app came back from a long idle suspension, until the UI
    /// takes it. Polled as well as evented: the WebView may not be listening
    /// yet in the instant the activity comes back.
    idle_wake_pending: AtomicBool,
    /// The window is minimised or hidden, as the WebView reports it. Unused
    /// on Android, where the activity tells Rust directly.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    app_hidden: AtomicBool,
    /// Pista del RTA (plan track-eq-2, paso 07): la última que se pidió.
    analyzer_track: Mutex<Option<String>>,
    /// Total Category A realtime bridge commands (SetTrackGain/Pan/Mute/Solo/Route/Transpose).
    live_mix_realtime_command_count: AtomicU64,
    live_mix_ensure_live_track_count: AtomicU64,
    metronome_realtime_toggle_count: AtomicU64,
    metronome_realtime_volume_count: AtomicU64,
    /// Total commits that updated mixer state (volume/pan/muted/solo/audioTo) in the model
    /// and sent one targeted realtime command. Should match pointer-up events.
    commit_mix_command_count: AtomicU64,
    /// Total commits that updated pitch runtime (transpose_enabled, region_transpose).
    commit_pitch_command_count: AtomicU64,
    /// Total tempo/time-signature session updates sent without reloading sources.
    transport_timing_update_count: AtomicU64,
    /// Total commits that updated model only (name, visual metadata) with no audio command.
    commit_model_only_count: AtomicU64,
    /// Counts `LoadSession` commands sent for structural changes.
    session_rebuild_count: AtomicU64,
    /// Human-readable reason string for the most recent `replace_song_buffers` call.
    last_session_rebuild_reason: Mutex<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RealtimeControlDiagnostics {
    /// Category A: realtime bridge commands (no model mutation, no undo, no session reload).
    pub live_mix_realtime_command_count: u64,
    pub live_mix_ensure_live_track_count: u64,
    pub metronome_realtime_toggle_count: u64,
    pub metronome_realtime_volume_count: u64,
    /// Commit: model updated + one targeted mixer command. Fires on pointer-up.
    pub commit_mix_command_count: u64,
    /// Commit: model updated + one targeted pitch command (transpose_enabled, region_transpose).
    pub commit_pitch_command_count: u64,
    /// Transport timing: model updated + one targeted session timing command.
    pub transport_timing_update_count: u64,
    /// Commit: model updated only — no audio command (name, visual metadata).
    pub commit_model_only_count: u64,
    /// Structural: `LoadSession` sent. Must not increment for any Category A or commit-only op.
    pub session_rebuild_count: u64,
    /// Reason for the most recent structural `replace_song_buffers` call.
    pub last_session_rebuild_reason: String,
}

/// The live controller, for callers that arrive without an `AppHandle`.
///
/// Android's `onTrimMemory` is delivered by the JVM straight to a JNI function
/// with no Tauri context, and routing it through the WebView is not an option:
/// under real memory pressure the WebView process is itself a kill candidate.
#[cfg(target_os = "android")]
static GLOBAL_CONTROLLER: std::sync::OnceLock<std::sync::Weak<AudioController>> =
    std::sync::OnceLock::new();

/// Publish the controller for JNI callbacks. Called once during setup.
/// Held weakly so this never keeps the controller alive past shutdown.
#[cfg(target_os = "android")]
pub fn register_global_controller(controller: &std::sync::Arc<AudioController>) {
    let _ = GLOBAL_CONTROLLER.set(std::sync::Arc::downgrade(controller));
}

/// Whether the transport is currently running, for callers without an
/// `AppHandle`. `None` when the controller is unreachable or busy.
#[cfg(target_os = "android")]
pub fn transport_is_running_global() -> Option<bool> {
    let controller = GLOBAL_CONTROLLER.get().and_then(std::sync::Weak::upgrade)?;
    let state = controller.state.try_lock().ok()?;
    Some(state.running)
}

/// Release cached audio in response to system memory pressure. Returns bytes
/// freed, or 0 if the engine is busy or absent.
///
/// Uses `try_lock`: this runs on Android's UI thread, and blocking it behind a
/// session load would be a worse failure than not freeing memory this time —
/// the system sends more warnings.
#[cfg(target_os = "android")]
pub fn release_cached_audio_global(keep_per_source: u32) -> u64 {
    let Some(controller) = GLOBAL_CONTROLLER.get().and_then(std::sync::Weak::upgrade) else {
        return 0;
    };
    let Ok(state) = controller.state.try_lock() else {
        return 0;
    };
    state
        .engine
        .as_ref()
        .map(|engine| engine.release_cached_audio(keep_per_source))
        .unwrap_or(0)
}

impl AudioController {
    pub fn new() -> Self {
        let (sender, _receiver) = mpsc::channel();
        Self {
            state: Mutex::new(ControllerState::new()),
            rhythm: Mutex::new(crate::rhythm::RhythmRuntime::default()),
            rhythm_sync: Mutex::new(()),
            rhythm_trigger: Mutex::new(None),
            rhythm_dropped_triggers: AtomicU64::new(0),
            sender,
            remote_handle: Mutex::new(None),
            app_handle: Mutex::new(None),
            meter_thread_started: AtomicBool::new(false),
            meter_thread_stop: Arc::new(AtomicBool::new(false)),
            meter_thread: Mutex::new(None),
            idle_wake_pending: AtomicBool::new(false),
            app_hidden: AtomicBool::new(false),
            analyzer_track: Mutex::new(None),
            live_mix_realtime_command_count: AtomicU64::new(0),
            live_mix_ensure_live_track_count: AtomicU64::new(0),
            metronome_realtime_toggle_count: AtomicU64::new(0),
            metronome_realtime_volume_count: AtomicU64::new(0),
            commit_mix_command_count: AtomicU64::new(0),
            commit_pitch_command_count: AtomicU64::new(0),
            transport_timing_update_count: AtomicU64::new(0),
            commit_model_only_count: AtomicU64::new(0),
            session_rebuild_count: AtomicU64::new(0),
            last_session_rebuild_reason: Mutex::new(String::new()),
        }
    }

    pub fn attach_app_handle(&self, app_handle: AppHandle) {
        let pads_dir = app_handle
            .path()
            .app_local_data_dir()
            .or_else(|_| app_handle.path().app_data_dir())
            .ok()
            .map(|base| base.join("pads").to_string_lossy().to_string());
        if let Ok(mut state) = self.state.lock() {
            state.pads_dir = pads_dir;
        }
        if let Ok(base) = app_handle
            .path()
            .app_local_data_dir()
            .or_else(|_| app_handle.path().app_data_dir())
        {
            // El kit incluido va en el binario y se escribe aquí al arrancar
            // (rhythm/builtin.rs): Android no empaqueta recursos de Tauri.
            self.configure_rhythm(base.join("loops"), base.join("loops").join("builtin"));
        }
        if let Ok(mut slot) = self.app_handle.lock() {
            *slot = Some(app_handle.clone());
        }
        if self
            .meter_thread_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let stop = Arc::clone(&self.meter_thread_stop);
        let controller_addr = self as *const AudioController as usize;
        let handle = thread::spawn(move || {
            // One engine snapshot per tick feeds the track meters, the region
            // meters and (every WATCHDOG_INTERVAL) the device watchdog. The
            // snapshot crosses the FFI as JSON, so it is not free: this loop
            // used to take three of them and emit both meter events on every
            // tick, which on a low-end phone kept ~a whole core busy with the
            // transport stopped (docs/internal/PLAY_CLOSED_TESTING_LOG.md, 22).
            //
            // Events go out only when the levels change; the UI animates the
            // falloff on its own. With nothing playing and every meter at
            // zero the loop drops to IDLE_INTERVAL, and it is back at the
            // active rate one tick after audio starts.
            const ACTIVE_INTERVAL: Duration = Duration::from_millis(33);
            const IDLE_INTERVAL: Duration = Duration::from_millis(200);
            const WATCHDOG_INTERVAL: Duration = Duration::from_millis(500);
            const REMOTE_REFRESH_INTERVAL: Duration = Duration::from_millis(500);

            // With the stream suspended nothing can change until a command
            // arrives, and the engine restarts the stream on its own for Play.
            const SUSPENDED_INTERVAL: Duration = Duration::from_millis(1000);

            let mut watchdog_fallback_state: Option<bool> = None;
            let mut idle_policy = IdleSuspendPolicy::default();
            let mut wake_policy = WakePromptPolicy::default();
            let mut last_watchdog_at = Instant::now();
            let mut last_track_levels: Option<Vec<AudioMeterLevel>> = None;
            let mut last_region_levels: Option<Vec<RegionMeterLevel>> = None;
            let mut last_rhythm: Option<crate::rhythm::meters::RhythmMeterPayload> = None;
            let mut eq_spectrum = crate::audio::eq_spectrum::EqSpectrumEmitter::default();
            let mut last_remote_publish_at: Option<Instant> = None;
            while !stop.load(Ordering::Relaxed) {
                let controller = unsafe { &*(controller_addr as *const AudioController) };
                let watchdog_due = last_watchdog_at.elapsed() >= WATCHDOG_INTERVAL;
                if watchdog_due {
                    last_watchdog_at = Instant::now();
                }
                #[cfg(target_os = "android")]
                let backgrounded = crate::platform::android_visibility::app_in_background();
                #[cfg(not(target_os = "android"))]
                let backgrounded = false;
                // Android hears it from the activity over JNI; elsewhere the
                // WebView reports its own visibility (set_app_hidden).
                #[cfg(target_os = "android")]
                let away = backgrounded;
                #[cfg(not(target_os = "android"))]
                let away = controller.app_hidden.load(Ordering::Relaxed);
                let tick = controller.meter_tick(
                    watchdog_due.then_some(&mut watchdog_fallback_state),
                    &mut idle_policy,
                    backgrounded,
                    &mut wake_policy,
                    away,
                );
                let mut interval = IDLE_INTERVAL;
                if let Some(frame) = tick.frame {
                    let tracks_changed = last_track_levels.as_ref() != Some(&frame.tracks);
                    let regions_changed = last_region_levels.as_ref() != Some(&frame.regions);
                    // Fast while playing or while the levels still move. NOT
                    // "while any level is above zero": with the transport
                    // stopped the engine stops rendering tracks and their
                    // peaks freeze at the last value, so one play would have
                    // kept this loop at 30 Hz forever.
                    if frame.suspended {
                        interval = SUSPENDED_INTERVAL;
                    } else if frame.playing || tracks_changed || regions_changed || frame.rhythm_active {
                        interval = ACTIVE_INTERVAL;
                    }
                    if crate::rhythm::meters::should_emit(last_rhythm.as_ref(), &frame.rhythm) {
                        let _ = app_handle.emit(crate::rhythm::meters::RHYTHM_EVENT, &frame.rhythm);
                        crate::midi::feedback::update_rhythm(&app_handle, frame.rhythm.clone());
                        last_rhythm = Some(frame.rhythm.clone());
                    }
                    if tracks_changed && !frame.tracks.is_empty() {
                        let _ = app_handle.emit("audio:meters", &frame.tracks);
                    }
                    // The remote throttles its own sends and would drop the
                    // last frame of a decay, freezing its meters above zero,
                    // so it also gets a slow refresh while nothing changes.
                    if !frame.tracks.is_empty()
                        && (tracks_changed
                            || last_remote_publish_at
                                .map_or(true, |at| at.elapsed() >= REMOTE_REFRESH_INTERVAL))
                    {
                        if let Ok(remote_handle) = controller.remote_handle.lock() {
                            if let Some(remote_handle) = remote_handle.as_ref() {
                                remote_handle.publish_meters(&frame.tracks);
                                last_remote_publish_at = Some(Instant::now());
                            }
                        }
                    }
                    if regions_changed && !frame.regions.is_empty() {
                        let _ = app_handle.emit("audio:region_meters", &frame.regions);
                    }
                    last_track_levels = Some(frame.tracks);
                    last_region_levels = Some(frame.regions);
                }
                // RTA para invitados y remote (plan track-eq-2, paso 07): con el
                // analizador puesto, sus bandas a ritmo de medidores.
                let analyzer = controller.analyzer_track();
                if let Some(event) =
                    eq_spectrum.next(analyzer.as_deref(), || controller.read_track_spectrum())
                {
                    let _ = app_handle.emit(crate::audio::eq_spectrum::EQ_SPECTRUM_EVENT, &event);
                    if let Ok(remote_handle) = controller.remote_handle.lock() {
                        if let Some(remote_handle) = remote_handle.as_ref() {
                            remote_handle.publish_eq_spectrum(&event);
                        }
                    }
                }
                if eq_spectrum.is_active() {
                    interval = interval.min(ACTIVE_INTERVAL);
                }
                if let Some(event) = tick.device_status {
                    let _ = app_handle.emit("audio:device_status", &event);
                }
                if tick.idle_wake {
                    controller.idle_wake_pending.store(true, Ordering::Relaxed);
                    let _ = app_handle.emit("audio:idle_wake", ());
                }
                thread::sleep(interval);
            }
        });
        if let Ok(mut thread_slot) = self.meter_thread.lock() {
            *thread_slot = Some(handle);
        }
    }

    pub fn detach_remote_handle(&self) {
        if let Ok(mut slot) = self.remote_handle.lock() {
            *slot = None;
        }
    }

    pub fn attach_remote_handle(&self, remote_handle: RemoteServerHandle) {
        if let Ok(mut slot) = self.remote_handle.lock() {
            *slot = Some(remote_handle);
        }
    }

    pub(crate) fn command_sender(&self) -> mpsc::Sender<AudioCommand> {
        self.sender.clone()
    }

    pub fn play(
        &self,
        song_dir: PathBuf,
        song: Song,
        position_seconds: f64,
        reason: PlaybackStartReason,
    ) -> Result<(), DesktopError> {
        // Phase 1 — load the session under the lock. This kicks off the C++
        // engine's background decode of every source; we do NOT wait for it.
        self.with_engine_state("play", Some(reason), |engine, state| {
            // song_dir must be set before ensure_song_loaded: it resolves clip
            // paths relative to it (song_with_resolved_audio_paths).
            state.song_dir = Some(song_dir);
            ensure_song_loaded(engine, state, &song)
        })?;

        // No wait for sources: playback starts immediately. The mixer renders
        // silence for any track whose source is still decoding (the track
        // renderer skips clips when `!src->is_loaded()`), and the source
        // manager publishes each source atomically the moment it finishes, so
        // an unready clip starts producing sound mid-playback on the next render
        // block — no restart needed. This keeps already-ready sources from being
        // held hostage by one slow new source (e.g. an MP3 on a slow disk).

        // Phase 2 — start playback and update bookkeeping under the lock.
        self.with_engine_state("play", Some(reason), |engine, state| {
            if !state.running {
                engine.send_command(&EngineCommand::SeekAbsolute {
                    frame: seconds_to_frame_for_engine(engine, position_seconds),
                })?;
                engine.send_command(&EngineCommand::Play)?;
            }
            state.running = true;
            state.anchor_position_seconds = Some(position_seconds);
            state.anchor_started_at = Some(Instant::now());
            state.song_duration_seconds = Some(song.duration_seconds);
            state.last_start_reason = Some(playback_reason_label(reason).into());
            state.last_restart = Some(AudioOperationSummary {
                reason: Some(playback_reason_label(reason).into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })
    }

    pub fn wait_until_sources_ready(&self, timeout: Duration) -> Result<(), DesktopError> {
        // Lock-releasing wait: never holds self.state for the whole timeout, so
        // the 120s import wait can't starve engine_snapshot() / the UI.
        self.wait_sources_ready_unlocked(timeout, true)
    }

    pub fn prepare_playback_at(
        &self,
        song: Song,
        position_seconds: f64,
    ) -> Result<(), DesktopError> {
        // Phase 1 — load under the lock.
        self.with_engine_state("prepare_playback_at", None, |engine, state| {
            ensure_song_loaded(engine, state, &song)
        })?;

        // Phase 2 — wait without holding the lock continuously.
        self.wait_sources_ready_unlocked(playback_prepare_wait_timeout(), true)?;

        // Phase 3 — seek + bookkeeping under the lock.
        self.with_engine_state("prepare_playback_at", None, |engine, state| {
            engine.send_command(&EngineCommand::SeekAbsolute {
                frame: seconds_to_frame_for_engine(engine, position_seconds),
            })?;
            state.anchor_position_seconds = Some(position_seconds.max(0.0));
            state.anchor_started_at = None;
            state.song_duration_seconds = Some(song.duration_seconds);
            Ok(())
        })
    }

    /// Poll the engine until all sources report ready (or `timeout` elapses),
    /// RELEASING `self.state` between polls.
    ///
    /// The engine is `Send` but not `Sync`, so it must only be touched while the
    /// lock is held — we re-acquire the lock for each `get_snapshot()` and drop
    /// it again before sleeping. This keeps engine access serialized while
    /// letting other threads (project load/save's `engine_snapshot()`, the meter
    /// thread, the snapshot poll) interleave during the 20ms sleeps. Holding the
    /// lock for the whole wait — as the old in-closure wait did — froze the UI
    /// and made those callers fail with "engine_snapshot: state locked" whenever
    /// a source (e.g. an MP3 on a slow disk) took a while to build its cache.
    ///
    /// `service` mirrors `with_engine_state`'s control-thread gating: `play`
    /// passes `false` (it's on the no-service list), the others pass `true`.
    /// Timeout is treated as success (best-effort), matching the prior behavior.
    fn wait_sources_ready_unlocked(
        &self,
        timeout: Duration,
        service: bool,
    ) -> Result<(), DesktopError> {
        let started_at = Instant::now();
        loop {
            let ready = {
                let mut state = self.state.lock().map_err(|_| {
                    DesktopError::AudioCommand("audio v2 state lock poisoned".into())
                })?;
                // No engine means nothing has been loaded yet -> nothing to wait
                // for. Don't lazily create it here; the wait is a poll, not an
                // initializer (load happens under with_engine_state).
                let Some(engine) = state.engine.take() else {
                    return Ok(());
                };
                if service {
                    engine.service_control_thread();
                }
                let snapshot_result = engine.get_snapshot();
                // Always restore the engine before the guard drops, even on error.
                state.engine = Some(engine);
                match snapshot_result {
                    Ok(snapshot) => sources_ready(&snapshot),
                    Err(error) => {
                        return Err(DesktopError::AudioCommand(error.to_string()))
                    }
                }
                // `state` guard drops here -> lock released before the sleep.
            };
            if ready || started_at.elapsed() >= timeout {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn seek(
        &self,
        song: Song,
        position_seconds: f64,
        reason: PlaybackStartReason,
    ) -> Result<(), DesktopError> {
        self.with_engine_state("seek", Some(reason), |engine, state| {
            ensure_song_loaded(engine, state, &song)?;
            engine.send_command(&EngineCommand::SeekAbsolute {
                frame: seconds_to_frame_for_engine(engine, position_seconds),
            })?;
            state.anchor_position_seconds = Some(position_seconds);
            state.anchor_started_at = if state.running {
                Some(Instant::now())
            } else {
                None
            };
            state.song_duration_seconds = Some(song.duration_seconds);
            state.last_start_reason = Some(playback_reason_label(reason).into());
            Ok(())
        })
    }

    pub fn schedule_region_end_jump(
        &self,
        jump_id: &str,
        target_region_id: &str,
        suppress_seek_fade: bool,
    ) -> Result<(), DesktopError> {
        self.with_engine_state("schedule_region_end_jump", None, |engine, _state| {
            if jump_debug_logging_enabled() {
                eprintln!(
                    "[LT_JUMP_DEBUG][rust-command] schedule_region_end jump_id={jump_id} target_region={target_region_id} suppress_seek_fade={suppress_seek_fade}"
                );
            }
            engine.send_command(&EngineCommand::CancelAllScheduledJumps)?;
            engine.send_command(&EngineCommand::ScheduleJump {
                jump_id: jump_id.to_string(),
                target: JumpTarget {
                    kind: JumpTargetKind::Region,
                    id: Some(target_region_id.to_string()),
                    frame: None,
                },
                trigger: JumpTrigger::AtRegionEnd,
                trigger_frame: None,
                suppress_seek_fade,
            })?;
            Ok(())
        })
    }

    pub fn schedule_jump_at_frame(
        &self,
        jump_id: &str,
        mut target: JumpTarget,
        trigger_seconds: f64,
        target_seconds: Option<f64>,
        suppress_seek_fade: bool,
    ) -> Result<(), DesktopError> {
        self.with_engine_state("schedule_jump_at_frame", None, |engine, _state| {
            let frame_rate = engine_frame_rate(engine);
            let trigger_frame = seconds_to_frames(frame_rate, trigger_seconds);
            if target.frame.is_none() {
                target.frame =
                    target_seconds.map(|seconds| seconds_to_frames(frame_rate, seconds));
            }
            if jump_debug_logging_enabled() {
                eprintln!(
                    "[LT_JUMP_DEBUG][rust-command] schedule_at_frame jump_id={jump_id} target_kind={:?} target_id={:?} target_frame={:?} trigger_seconds={:.9} trigger_frame={trigger_frame} suppress_seek_fade={suppress_seek_fade}",
                    target.kind,
                    target.id,
                    target.frame,
                    trigger_seconds
                );
            }
            engine.send_command(&EngineCommand::CancelAllScheduledJumps)?;
            engine.send_command(&EngineCommand::ScheduleJump {
                jump_id: jump_id.to_string(),
                target,
                trigger: JumpTrigger::AtFrame,
                trigger_frame: Some(trigger_frame),
                suppress_seek_fade,
            })?;
            Ok(())
        })
    }

    pub fn cancel_scheduled_jumps(&self) -> Result<(), DesktopError> {
        self.with_engine_state("cancel_scheduled_jumps", None, |engine, _state| {
            engine.send_command(&EngineCommand::CancelAllScheduledJumps)?;
            Ok(())
        })
    }

    pub fn on_timeline_hover_or_drag(
        &self,
        song_dir: PathBuf,
        song: Song,
        _position_seconds: f64,
    ) -> Result<(), DesktopError> {
        self.with_engine_state("sync_song", None, |_engine, state| {
            state.song_dir = Some(song_dir);
            state.song_duration_seconds = Some(song.duration_seconds);
            state.last_sync = Some(AudioOperationSummary {
                reason: Some("remember_song_dir".into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })
    }

    pub fn sync_song(&self, song: Song) -> Result<(), DesktopError> {
        self.with_engine_state("sync_song", None, |engine, state| {
            ensure_song_loaded(engine, state, &song)?;
            state.song_duration_seconds = Some(song.duration_seconds);
            state.last_sync = Some(AudioOperationSummary {
                reason: Some("load_session".into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })?;
        self.sync_song_loops(&song);
        Ok(())
    }

    /// Los loops de las canciones (SetRegionLoops) tras cargar o cambiar la
    /// sesión. Un fallo aquí no tumba la operación de la sesión.
    fn sync_song_loops(&self, song: &Song) {
        if let Err(error) = self.sync_rhythm_for_song(song) {
            eprintln!("[libretracks-rhythm] song loops not synced: {error}");
        }
    }

    pub fn update_live_region_transpose(
        &self,
        region_id: &str,
        semitones: i32,
        // INVARIANT: `semitones` is the raw region offset from the Rust model, not effective
        // semitones. Rust never computes effective_semitones or needs_pitch.
        // C++ resolve_pitch_render_decision() is the sole authority on pitch decisions.
    ) -> Result<(), DesktopError> {
        self.with_engine_state("set_region_transpose", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetRegionTranspose {
                region_id: region_id.into(),
                semitones,
            })?;
            Ok(())
        })
    }

    pub fn update_live_region_warp(
        &self,
        region_id: &str,
        warp_enabled: bool,
        warp_source_bpm: Option<f64>,
    ) -> Result<(), DesktopError> {
        self.with_engine_state("set_region_warp", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetRegionWarp {
                region_id: region_id.into(),
                warp_enabled,
                // 0.0 is the "no warp" sentinel C++ interprets defensively.
                warp_source_bpm: warp_source_bpm.unwrap_or(0.0),
            })?;
            Ok(())
        })
    }

    pub fn update_live_region_master_gain(
        &self,
        region_id: &str,
        master_gain: f32,
    ) -> Result<(), DesktopError> {
        self.ramp_live_region_master_gain(region_id, master_gain, 0.0)
    }

    /// The song's volume, walked by the engine over `ramp_seconds` from where
    /// it sounds now (0 = at once, with the engine's short declick).
    pub fn ramp_live_region_master_gain(
        &self,
        region_id: &str,
        master_gain: f32,
        ramp_seconds: f64,
    ) -> Result<(), DesktopError> {
        crate::redundancy::mix::emit(libretracks_link::redundancy::MixControl::SongMaster {
            region_id: region_id.to_string(),
            gain: f64::from(master_gain),
        });
        self.with_engine_state("set_region_master_gain", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetRegionMasterGain {
                region_id: region_id.into(),
                master_gain,
                ramp_seconds: ramp_seconds.max(0.0),
            })?;
            Ok(())
        })
    }

    /// Volume of some clips as their fader moves. Audio only: the model gets it
    /// from `DesktopSession::update_clip_gain` when the fader is let go.
    pub fn update_live_clip_gain(&self, clip_ids: &[String], gain: f32) -> Result<(), DesktopError> {
        self.with_engine_state("set_clips_gain", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetClipsGain {
                clip_ids: clip_ids.to_vec(),
                gain,
            })?;
            Ok(())
        })
    }

    pub fn update_live_song_regions(&self, song: &Song) -> Result<(), DesktopError> {
        self.with_engine_state("set_song_regions", None, |engine, state| {
            let frame_rate = engine_frame_rate(engine);
            let runtime_song = song_with_warped_timeline(song);
            let regions = song
                .regions
                .iter()
                .zip(runtime_song.regions.iter())
                .map(|region| RegionUpdate {
                    id: region.0.id.clone(),
                    name: region.0.name.clone(),
                    start_frame: seconds_to_frames(frame_rate, region.1.start_seconds),
                    end_frame: seconds_to_frames(frame_rate, region.1.end_seconds),
                    transpose_semitones: region.0.transpose_semitones,
                    warp_enabled: region.0.warp_enabled,
                    warp_source_bpm: region.0.warp_source_bpm.unwrap_or(0.0),
                    warp_segments: engine_warp_segments(song, region.0, frame_rate),
                    pitch_changes: engine_pitch_changes(song, region.0, frame_rate),
                    master_gain: region.0.master.gain as f32,
                    fade_in_frames: region_fade_frames(
                        frame_rate,
                        region.0,
                        region.1,
                        region.0.master.fade_in_seconds,
                    ),
                    fade_out_frames: region_fade_frames(
                        frame_rate,
                        region.0,
                        region.1,
                        region.0.master.fade_out_seconds,
                    ),
                    voice_guide_count_style: region_voice_guide_count_style(region.0),
                    flows_into_next: libretracks_core::medley::flows_into_next(song, region.0),
                    crossfade_in_frames: region_crossfade_in_frames(frame_rate, &runtime_song, region.0),
                    crossfade_curve: region_crossfade_shape_fields(frame_rate, &runtime_song, region.0).0,
                    crossfade_crossing: region_crossfade_shape_fields(frame_rate, &runtime_song, region.0).1,
                })
                .collect();
            engine.send_command(&EngineCommand::SetSongRegions {
                song_id: song.id.clone(),
                regions,
            })?;
            send_song_master_eqs(engine, song)?;
            state.last_sync = Some(AudioOperationSummary {
                reason: Some("set_song_regions".into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })?;
        self.sync_song_loops(song);
        Ok(())
    }

    pub fn update_live_section_markers(&self, song: &Song) -> Result<(), DesktopError> {
        self.with_engine_state("set_song_markers", None, |engine, state| {
            let frame_rate = engine_frame_rate(engine);
            let runtime_song = song_with_warped_timeline(song);
            let markers = song
                .section_markers
                .iter()
                .zip(runtime_song.section_markers.iter())
                .map(|marker| MarkerUpdate {
                    id: marker.0.id.clone(),
                    name: marker.0.name.clone(),
                    frame: seconds_to_frames(frame_rate, marker.1.start_seconds),
                    kind: marker.0.kind.as_token().to_string(),
                    variant: marker.0.variant.unwrap_or(0) as i32,
                    category_override: marker.0.category_override.map(marker_category_token),
                    custom_cue: engine_custom_cue(marker.0),
                    owner_region_id: marker.0.owner_region_id.clone(),
                })
                .collect();
            engine.send_command(&EngineCommand::SetSongMarkers {
                song_id: song.id.clone(),
                markers,
            })?;
            state.last_sync = Some(AudioOperationSummary {
                reason: Some("set_song_markers".into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })
    }

    pub fn update_live_timeline_window(
        &self,
        song: &Song,
        live: bool,
    ) -> Result<(), DesktopError> {
        self.transport_timing_update_count
            .fetch_add(1, Ordering::Relaxed);
        self.with_engine_state("set_song_timeline_window", None, |engine, state| {
            let frame_rate = engine_frame_rate(engine);
            let resolved_song = song_with_resolved_audio_paths(state.song_dir.as_deref(), song);
            let mut runtime_song = song_with_warped_timeline(&resolved_song);
            let (prerendered, missing_prerenders) = pitch_prerender::substitute(
                &resolved_song,
                &mut runtime_song,
                frame_rate as u32,
                &mut state.prerender_sent,
            );
            state.prerender_signature = prerender_signature(&runtime_song, &prerendered);
            // SetSongTimelineWindow no registra fuentes: el audio preparado
            // se registra antes (idempotente; ya suele estar listo).
            let prerendered_sources: Vec<SourceRef> = runtime_song
                .clips
                .iter()
                .filter(|clip| prerendered.contains(&clip.id))
                .map(|clip| SourceRef {
                    id: clip.file_path.clone(),
                    file_path: clip.file_path.clone(),
                })
                .collect();
            if !prerendered_sources.is_empty() {
                engine.send_command(&EngineCommand::PrepareSources {
                    sources: prerendered_sources,
                })?;
            }
            queue_prerenders(&resolved_song, missing_prerenders);
            let clips = runtime_song
                .clips
                .iter()
                .map(|clip| ClipUpdate {
                    id: clip.id.clone(),
                    track_id: clip.track_id.clone(),
                    source_id: clip.file_path.clone(),
                    timeline_start_frame: seconds_to_frames(frame_rate, clip.timeline_start_seconds),
                    source_start_frame: seconds_to_frames(frame_rate, clip.source_start_seconds),
                    length_frames: seconds_to_frames(frame_rate, clip.duration_seconds),
                    gain: clip.gain as f32,
                    fade_in_frames: seconds_to_frames(frame_rate, clip.fade_in_seconds.unwrap_or(0.0)),
                    fade_out_frames: seconds_to_frames(frame_rate, clip.fade_out_seconds.unwrap_or(0.0)),
                    fade_in_curve_x: FadeCurve::x_or_linear(clip.fade_in_curve) as f32,
                    fade_in_curve_y: FadeCurve::y_or_linear(clip.fade_in_curve) as f32,
                    fade_out_curve_x: FadeCurve::x_or_linear(clip.fade_out_curve) as f32,
                    fade_out_curve_y: FadeCurve::y_or_linear(clip.fade_out_curve) as f32,
                    semitones: 0,
                    prerendered: prerendered.contains(&clip.id),
                    owner_region_id: clip.owner_region_id.clone(),
                })
                .collect();
            let regions = song
                .regions
                .iter()
                .zip(runtime_song.regions.iter())
                .map(|region| RegionUpdate {
                    id: region.0.id.clone(),
                    name: region.0.name.clone(),
                    start_frame: seconds_to_frames(frame_rate, region.1.start_seconds),
                    end_frame: seconds_to_frames(frame_rate, region.1.end_seconds),
                    transpose_semitones: region.0.transpose_semitones,
                    warp_enabled: region.0.warp_enabled,
                    warp_source_bpm: region.0.warp_source_bpm.unwrap_or(0.0),
                    warp_segments: engine_warp_segments(song, region.0, frame_rate),
                    pitch_changes: engine_pitch_changes(song, region.0, frame_rate),
                    master_gain: region.0.master.gain as f32,
                    fade_in_frames: region_fade_frames(
                        frame_rate,
                        region.0,
                        region.1,
                        region.0.master.fade_in_seconds,
                    ),
                    fade_out_frames: region_fade_frames(
                        frame_rate,
                        region.0,
                        region.1,
                        region.0.master.fade_out_seconds,
                    ),
                    voice_guide_count_style: region_voice_guide_count_style(region.0),
                    flows_into_next: libretracks_core::medley::flows_into_next(song, region.0),
                    crossfade_in_frames: region_crossfade_in_frames(frame_rate, &runtime_song, region.0),
                    crossfade_curve: region_crossfade_shape_fields(frame_rate, &runtime_song, region.0).0,
                    crossfade_crossing: region_crossfade_shape_fields(frame_rate, &runtime_song, region.0).1,
                })
                .collect();
            let markers = song
                .section_markers
                .iter()
                .zip(runtime_song.section_markers.iter())
                .map(|marker| MarkerUpdate {
                    id: marker.0.id.clone(),
                    name: marker.0.name.clone(),
                    frame: seconds_to_frames(frame_rate, marker.1.start_seconds),
                    kind: marker.0.kind.as_token().to_string(),
                    variant: marker.0.variant.unwrap_or(0) as i32,
                    category_override: marker.0.category_override.map(marker_category_token),
                    custom_cue: engine_custom_cue(marker.0),
                    owner_region_id: marker.0.owner_region_id.clone(),
                })
                .collect();
            let (beats_per_bar, beat_unit) = parse_engine_time_signature(&song.time_signature)?;
            let tempo_markers = runtime_song
                .tempo_markers
                .iter()
                .map(|marker| TempoMarkerUpdate {
                    id: marker.id.clone(),
                    frame: seconds_to_frames(frame_rate, marker.start_seconds),
                    bpm: marker.bpm,
                    ramp: marker.ramp,
                })
                .collect();
            let time_signature_markers = song
                .time_signature_markers
                .iter()
                .zip(runtime_song.time_signature_markers.iter())
                .map(|marker| {
                    let (beats_per_bar, beat_unit) =
                        parse_engine_time_signature(&marker.0.signature)?;
                    Ok(TimeSignatureMarkerUpdate {
                        id: marker.0.id.clone(),
                        frame: seconds_to_frames(frame_rate, marker.1.start_seconds),
                        beats_per_bar,
                        beat_unit,
                    })
                })
                .collect::<Result<Vec<_>, DesktopError>>()?;
            engine.send_command(&EngineCommand::SetSongTimelineWindow {
                song_id: song.id.clone(),
                clips,
                regions,
                markers,
                bpm: song.bpm,
                beats_per_bar,
                beat_unit,
                tempo_markers,
                time_signature_markers,
                live,
            })?;
            if state.loaded_session_signature.is_some() {
                let resolved = song_with_resolved_audio_paths(state.song_dir.as_deref(), song);
                state.loaded_session_signature = Some(session_signature(&resolved));
            }
            state.last_sync = Some(AudioOperationSummary {
                reason: Some("set_song_timeline_window".into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })
    }

    /// Incremental structural update (add/remove/move tracks & clips, import
    /// audio) WITHOUT a full LoadSession. Sends `CmdUpsertSongTracks` so the
    /// engine mutates the live session in place and registers only NEW sources,
    /// preserving already-decoded ones — so it can run mid-playback without
    /// stalling the audio thread. See
    /// docs/HANDOFF_import_while_playing_glitches.md.
    pub fn upsert_song_tracks(&self, song: &Song) -> Result<(), DesktopError> {
        self.transport_timing_update_count
            .fetch_add(1, Ordering::Relaxed);
        self.with_engine_state("upsert_song_tracks", None, |engine, state| {
            let frame_rate = engine_frame_rate(engine);
            let resolved_song = song_with_resolved_audio_paths(state.song_dir.as_deref(), song);
            let mut runtime_song = song_with_warped_timeline(&resolved_song);
            let (prerendered, missing_prerenders) = pitch_prerender::substitute(
                &resolved_song,
                &mut runtime_song,
                frame_rate as u32,
                &mut state.prerender_sent,
            );
            state.prerender_signature = prerender_signature(&runtime_song, &prerendered);
            queue_prerenders(&resolved_song, missing_prerenders);

            // Group the warped clips by their owning track so each TrackUpsert
            // carries its own clips (the engine command nests clips per track).
            let mut clips_by_track: std::collections::HashMap<String, Vec<TrackClipUpdate>> =
                std::collections::HashMap::new();
            // Distinct source files referenced by the clips, for registration.
            let mut sources: Vec<SourceRef> = Vec::new();
            let mut seen_sources: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for clip in &runtime_song.clips {
                if seen_sources.insert(clip.file_path.clone()) {
                    sources.push(SourceRef {
                        id: clip.file_path.clone(),
                        file_path: clip.file_path.clone(),
                    });
                }
                clips_by_track
                    .entry(clip.track_id.clone())
                    .or_default()
                    .push(TrackClipUpdate {
                        id: clip.id.clone(),
                        source_id: clip.file_path.clone(),
                        timeline_start_frame: seconds_to_frames(frame_rate, clip.timeline_start_seconds),
                        source_start_frame: seconds_to_frames(frame_rate, clip.source_start_seconds),
                        length_frames: seconds_to_frames(frame_rate, clip.duration_seconds),
                        gain: clip.gain as f32,
                        fade_in_frames: seconds_to_frames(frame_rate, clip.fade_in_seconds.unwrap_or(0.0)),
                        fade_out_frames: seconds_to_frames(frame_rate, clip.fade_out_seconds.unwrap_or(0.0)),
                        fade_in_curve_x: FadeCurve::x_or_linear(clip.fade_in_curve) as f32,
                        fade_in_curve_y: FadeCurve::y_or_linear(clip.fade_in_curve) as f32,
                        fade_out_curve_x: FadeCurve::x_or_linear(clip.fade_out_curve) as f32,
                        fade_out_curve_y: FadeCurve::y_or_linear(clip.fade_out_curve) as f32,
                        semitones: 0,
                        prerendered: prerendered.contains(&clip.id),
                        owner_region_id: clip.owner_region_id.clone(),
                    });
            }

            let tracks = upsert_engine_tracks(&resolved_song)
                .map(|track| TrackUpsert {
                    id: track.id.clone(),
                    name: track.name.clone(),
                    gain: track.volume as f32,
                    pan: track.pan as f32,
                    audio_to: track.audio_to.clone(),
                    channel_mode: track.channel_mode.as_str().to_string(),
                    mute: track.muted,
                    solo: track.solo,
                    // transpose_enabled=false maps to NeverTranspose; default
                    // (true) leaves the engine's FollowsSongOrRegion behaviour.
                    transpose_behavior: if track.transpose_enabled {
                        String::new()
                    } else {
                        "never_transpose".to_string()
                    },
                    // Guía de la secuencia: el motor la calla mientras la voz
                    // guía anuncia un salto (modo «solo en saltos»).
                    role: engine_track_role(track),
                    kind: match track.kind {
                        TrackKind::Folder => "folder".to_string(),
                        // Midi/Video never get here (filtered above).
                        TrackKind::Audio | TrackKind::Midi | TrackKind::Video => {
                            "audio".to_string()
                        }
                    },
                    parent_track_id: track.parent_track_id.clone().unwrap_or_default(),
                    eq: track_eq_for_engine(track),
                    clips: clips_by_track.remove(&track.id).unwrap_or_default(),
                })
                .collect();

            // Regions / markers / timing — same mapping as
            // update_live_timeline_window, so the upsert is a complete
            // structural snapshot (structural edits that also touch these don't
            // lose them).
            let regions = song
                .regions
                .iter()
                .zip(runtime_song.regions.iter())
                .map(|region| RegionUpdate {
                    id: region.0.id.clone(),
                    name: region.0.name.clone(),
                    start_frame: seconds_to_frames(frame_rate, region.1.start_seconds),
                    end_frame: seconds_to_frames(frame_rate, region.1.end_seconds),
                    transpose_semitones: region.0.transpose_semitones,
                    warp_enabled: region.0.warp_enabled,
                    warp_source_bpm: region.0.warp_source_bpm.unwrap_or(0.0),
                    warp_segments: engine_warp_segments(song, region.0, frame_rate),
                    pitch_changes: engine_pitch_changes(song, region.0, frame_rate),
                    master_gain: region.0.master.gain as f32,
                    fade_in_frames: region_fade_frames(
                        frame_rate,
                        region.0,
                        region.1,
                        region.0.master.fade_in_seconds,
                    ),
                    fade_out_frames: region_fade_frames(
                        frame_rate,
                        region.0,
                        region.1,
                        region.0.master.fade_out_seconds,
                    ),
                    voice_guide_count_style: region_voice_guide_count_style(region.0),
                    flows_into_next: libretracks_core::medley::flows_into_next(song, region.0),
                    crossfade_in_frames: region_crossfade_in_frames(frame_rate, &runtime_song, region.0),
                    crossfade_curve: region_crossfade_shape_fields(frame_rate, &runtime_song, region.0).0,
                    crossfade_crossing: region_crossfade_shape_fields(frame_rate, &runtime_song, region.0).1,
                })
                .collect();
            let markers = song
                .section_markers
                .iter()
                .zip(runtime_song.section_markers.iter())
                .map(|marker| MarkerUpdate {
                    id: marker.0.id.clone(),
                    name: marker.0.name.clone(),
                    frame: seconds_to_frames(frame_rate, marker.1.start_seconds),
                    kind: marker.0.kind.as_token().to_string(),
                    variant: marker.0.variant.unwrap_or(0) as i32,
                    category_override: marker.0.category_override.map(marker_category_token),
                    custom_cue: engine_custom_cue(marker.0),
                    owner_region_id: marker.0.owner_region_id.clone(),
                })
                .collect();
            let (beats_per_bar, beat_unit) = parse_engine_time_signature(&song.time_signature)?;
            let tempo_markers = runtime_song
                .tempo_markers
                .iter()
                .map(|marker| TempoMarkerUpdate {
                    id: marker.id.clone(),
                    frame: seconds_to_frames(frame_rate, marker.start_seconds),
                    bpm: marker.bpm,
                    ramp: marker.ramp,
                })
                .collect();
            let time_signature_markers = song
                .time_signature_markers
                .iter()
                .zip(runtime_song.time_signature_markers.iter())
                .map(|marker| {
                    let (beats_per_bar, beat_unit) =
                        parse_engine_time_signature(&marker.0.signature)?;
                    Ok(TimeSignatureMarkerUpdate {
                        id: marker.0.id.clone(),
                        frame: seconds_to_frames(frame_rate, marker.1.start_seconds),
                        beats_per_bar,
                        beat_unit,
                    })
                })
                .collect::<Result<Vec<_>, DesktopError>>()?;

            engine.send_command(&EngineCommand::UpsertSongTracks {
                song_id: song.id.clone(),
                tracks,
                sources,
                regions,
                markers,
                bpm: song.bpm,
                beats_per_bar,
                beat_unit,
                tempo_markers,
                time_signature_markers,
            })?;
            send_song_master_eqs(engine, song)?;

            if state.loaded_session_signature.is_some() {
                state.loaded_session_signature = Some(session_signature(&resolved_song));
            }
            // Imports take this path, not a full load: without this the new
            // sources decode unseen and "Preparing audio…" never shows.
            state.current_song_source_ids = current_song_source_ids(&resolved_song);
            state.last_sync = Some(AudioOperationSummary {
                reason: Some("upsert_song_tracks".into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })
    }

    pub fn update_live_song_timing(&self, song: &Song) -> Result<(), DesktopError> {
        self.transport_timing_update_count
            .fetch_add(1, Ordering::Relaxed);
        self.with_engine_state("set_song_timing", None, |engine, state| {
            let frame_rate = engine_frame_rate(engine);
            let runtime_song = song_with_warped_timeline(song);
            let (beats_per_bar, beat_unit) = parse_engine_time_signature(&song.time_signature)?;
            let tempo_markers = runtime_song
                .tempo_markers
                .iter()
                .map(|marker| TempoMarkerUpdate {
                    id: marker.id.clone(),
                    frame: seconds_to_frames(frame_rate, marker.start_seconds),
                    bpm: marker.bpm,
                    ramp: marker.ramp,
                })
                .collect();
            let time_signature_markers = song
                .time_signature_markers
                .iter()
                .zip(runtime_song.time_signature_markers.iter())
                .map(|marker| {
                    let (beats_per_bar, beat_unit) =
                        parse_engine_time_signature(&marker.0.signature)?;
                    Ok(TimeSignatureMarkerUpdate {
                        id: marker.0.id.clone(),
                        frame: seconds_to_frames(frame_rate, marker.1.start_seconds),
                        beats_per_bar,
                        beat_unit,
                    })
                })
                .collect::<Result<Vec<_>, DesktopError>>()?;
            engine.send_command(&EngineCommand::SetSongTiming {
                song_id: song.id.clone(),
                bpm: song.bpm,
                beats_per_bar,
                beat_unit,
                tempo_markers,
                time_signature_markers,
            })?;
            if state.loaded_session_signature.is_some() {
                let resolved = song_with_resolved_audio_paths(state.song_dir.as_deref(), song);
                state.loaded_session_signature = Some(session_signature(&resolved));
            }
            state.last_sync = Some(AudioOperationSummary {
                reason: Some("set_song_timing".into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })
    }

    pub fn update_live_track_mix(
        &self,
        track_id: &str,
        volume: Option<f64>,
        pan: Option<f64>,
        muted: Option<bool>,
        solo: Option<bool>,
        audio_to: Option<&str>,
    ) -> Result<(), DesktopError> {
        self.live_mix_realtime_command_count
            .fetch_add(1, Ordering::Relaxed);
        // Redundancy mirror mix (step 09): the live value, to the backup.
        if volume.is_some() || pan.is_some() || muted.is_some() || solo.is_some() {
            crate::redundancy::mix::emit(libretracks_link::redundancy::MixControl::Track {
                track_id: track_id.to_string(),
                volume,
                pan,
                muted,
                solo,
            });
        }
        self.with_engine_state("update_live_track_mix", None, |engine, _state| {
            if let Some(volume) = volume {
                engine.send_command(&EngineCommand::SetTrackGain {
                    track_id: track_id.into(),
                    gain: volume as f32,
                })?;
            }
            if let Some(pan) = pan {
                engine.send_command(&EngineCommand::SetTrackPan {
                    track_id: track_id.into(),
                    pan: pan as f32,
                })?;
            }
            if let Some(muted) = muted {
                engine.send_command(&EngineCommand::SetTrackMute {
                    track_id: track_id.into(),
                    mute: muted,
                })?;
            }
            if let Some(solo) = solo {
                engine.send_command(&EngineCommand::SetTrackSolo {
                    track_id: track_id.into(),
                    solo,
                })?;
            }
            if let Some(audio_to) = audio_to {
                engine.send_command(&EngineCommand::SetTrackAudioRoute {
                    track_id: track_id.into(),
                    audio_to: audio_to.into(),
                })?;
            }
            Ok(())
        })
    }

    /// EQ de la pista al motor (plan track-eq, D8/D9): el EQ entero, ya
    /// recortado, o `None` para quitarlo. Lo usan el arrastre en vivo (sin
    /// modelo ni historial) y la confirmación al soltar.
    pub fn set_track_eq(
        &self,
        track_id: &str,
        eq: Option<&libretracks_core::TrackEq>,
    ) -> Result<(), DesktopError> {
        self.set_track_eq_with_ramp(track_id, eq, 0.0)
    }

    /// Lo mismo con una rampa (plan track-eq-2, E4): una sola orden y el
    /// motor recorre el cambio en `ramp_seconds` (0 = el suavizado corto).
    pub fn set_track_eq_with_ramp(
        &self,
        track_id: &str,
        eq: Option<&libretracks_core::TrackEq>,
        ramp_seconds: f64,
    ) -> Result<(), DesktopError> {
        let smoothing_ms = (ramp_seconds.is_finite() && ramp_seconds > 0.0)
            .then(|| (ramp_seconds * 1000.0).min(600_000.0));
        let eq_json = eq.and_then(|eq| serde_json::to_value(eq.sanitized()).ok());
        // Espejo de mezcla del respaldo (plan track-eq, paso 08): como el pan,
        // el arrastre y la confirmación pasan por aquí.
        crate::redundancy::mix::emit(libretracks_link::redundancy::MixControl::TrackEq {
            track_id: track_id.to_string(),
            eq: eq.map(|eq| eq.sanitized()),
        });
        self.with_engine_state("set_track_eq", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetTrackEq {
                track_id: track_id.into(),
                eq: eq_json,
                smoothing_ms,
            })?;
            Ok(())
        })
    }

    /// RTA del editor de EQ: qué pista analiza el motor (`None` = apagado; el
    /// mezclador deja de copiar audio).
    pub fn set_track_analyzer(&self, track_id: Option<&str>) -> Result<(), DesktopError> {
        if let Ok(mut slot) = self.analyzer_track.lock() {
            *slot = track_id.filter(|id| !id.is_empty()).map(str::to_string);
        }
        let track_id = track_id.unwrap_or_default().to_string();
        self.with_engine_state("set_track_analyzer", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetTrackAnalyzer { track_id })?;
            Ok(())
        })
    }

    /// La pista que analiza el RTA ahora (`None` = apagado).
    pub(crate) fn analyzer_track(&self) -> Option<String> {
        self.analyzer_track.lock().ok().and_then(|slot| slot.clone())
    }

    /// RTA: bandas en dB de la pista analizada. Como los medidores, nunca
    /// espera al candado del estado: vacío si un comando lo tiene (se salta
    /// este fotograma) o si no hay motor.
    pub fn read_track_spectrum(&self) -> Vec<f32> {
        let Ok(state) = self.state.try_lock() else {
            return Vec::new();
        };
        state
            .engine
            .as_ref()
            .map(|engine| engine.read_track_spectrum())
            .unwrap_or_default()
    }

    /// EQ de máster de una canción al motor (plan track-eq-2, E10): solo
    /// motor, para el arrastre y para la confirmación.
    pub fn set_song_master_eq(
        &self,
        region_id: &str,
        eq: Option<&libretracks_core::TrackEq>,
    ) -> Result<(), DesktopError> {
        let eq_json = eq.and_then(|eq| serde_json::to_value(eq.sanitized()).ok());
        crate::redundancy::mix::emit(libretracks_link::redundancy::MixControl::SongMasterEq {
            region_id: region_id.to_string(),
            eq: eq.map(|eq| eq.sanitized()),
        });
        self.with_engine_state("set_song_master_eq", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetSongMasterEq {
                region_id: region_id.into(),
                eq: eq_json,
            })?;
            Ok(())
        })
    }

    /// Arrastre en vivo del EQ: cuenta como mando en tiempo real, como el pan.
    pub fn update_live_track_eq(
        &self,
        track_id: &str,
        eq: Option<&libretracks_core::TrackEq>,
    ) -> Result<(), DesktopError> {
        self.live_mix_realtime_command_count
            .fetch_add(1, Ordering::Relaxed);
        self.set_track_eq(track_id, eq)
    }

    pub fn set_track_transpose_enabled_realtime(
        &self,
        track_id: &str,
        enabled: bool,
    ) -> Result<(), DesktopError> {
        self.live_mix_realtime_command_count
            .fetch_add(1, Ordering::Relaxed);
        let track_id = track_id.to_owned();
        self.with_engine_state(
            "set_track_transpose_enabled_realtime",
            None,
            |engine, _state| {
                engine.send_command(&EngineCommand::SetTrackTransposeEnabled {
                    track_id: track_id.clone(),
                    enabled,
                })?;
                Ok(())
            },
        )
    }

    /// Record that a mixer commit (volume/pan/muted/solo/audioTo) was completed.
    /// Called by commit paths in state.rs after model update + targeted command.
    pub fn record_commit_mix(&self) {
        self.commit_mix_command_count
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Record that a pitch commit (transpose_enabled, region_transpose) was completed.
    pub fn record_commit_pitch(&self) {
        self.commit_pitch_command_count
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Record that a model-only commit (name, visual metadata) was completed.
    pub fn record_commit_model_only(&self) {
        self.commit_model_only_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_metronome_enabled_realtime(&self, enabled: bool) -> Result<(), DesktopError> {
        self.metronome_realtime_toggle_count
            .fetch_add(1, Ordering::Relaxed);
        crate::redundancy::mix::emit(libretracks_link::redundancy::MixControl::Metronome {
            enabled: Some(enabled),
            volume: None,
        });
        self.with_engine_state("set_metronome_enabled_realtime", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetMetronomeEnabled { enabled })?;
            Ok(())
        })
    }

    pub fn set_metronome_volume_realtime(&self, volume: f64) -> Result<(), DesktopError> {
        self.metronome_realtime_volume_count
            .fetch_add(1, Ordering::Relaxed);
        crate::redundancy::mix::emit(libretracks_link::redundancy::MixControl::Metronome {
            enabled: None,
            volume: Some(volume),
        });
        self.with_engine_state("set_metronome_volume_realtime", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetMetronomeVolume {
                volume: metronome_engine_volume(volume),
            })?;
            Ok(())
        })
    }

    /// Push the full metronome sound config (presets, pitch, subdivision) to the
    /// engine without reopening the audio device, so changing the click sound
    /// never interrupts playback. Mirrors the realtime enabled/volume path.
    pub fn set_metronome_sound_realtime(&self, settings: &AppSettings) -> Result<(), DesktopError> {
        self.with_engine_state("set_metronome_sound_realtime", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetMetronomeConfig {
                enabled: settings.metronome_enabled,
                volume: metronome_engine_volume(settings.metronome_volume),
                route: settings.metronome_output.clone(),
                accent_enabled: settings.metronome_accent_enabled,
                accent_preset: settings.metronome_accent_preset,
                beat_preset: settings.metronome_beat_preset,
                accent_pitch: settings.metronome_accent_pitch,
                beat_pitch: settings.metronome_beat_pitch,
                subdivision: settings.metronome_subdivision,
                subdivision_preset: settings.metronome_subdivision_preset,
                subdivision_pitch: settings.metronome_subdivision_pitch,
                subdivision_gain: settings.metronome_subdivision_gain,
                compound_accents: settings.metronome_compound_accents,
            })?;
            Ok(())
        })
    }

    /// Push the voice-guide config (enabled/volume/lead bars/count-in) to the
    /// engine live, without reopening the device. Mirrors the metronome path.
    pub fn set_voice_guide_config_realtime(
        &self,
        settings: &AppSettings,
    ) -> Result<(), DesktopError> {
        self.with_engine_state("set_voice_guide_config_realtime", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetVoiceGuideConfig {
                enabled: settings.voice_guide_enabled,
                volume: settings.voice_guide_volume as f32,
                route: settings.voice_guide_output.clone(),
                lead_bars: settings.voice_guide_lead_bars,
                count_in_enabled: settings.voice_guide_count_in_enabled,
                count_style: settings.voice_guide_count_style.as_engine_value(),
                jumps_only: settings.voice_guide_jumps_only,
            })?;
            Ok(())
        })
    }

    /// Update only the live voice-guide gain while a fader is moving. This
    /// deliberately does not replace or persist settings; pointer-up commits
    /// the full config once, matching the metronome volume path.
    pub fn set_voice_guide_volume_realtime(&self, volume: f64) -> Result<(), DesktopError> {
        crate::redundancy::mix::emit(libretracks_link::redundancy::MixControl::VoiceGuide {
            enabled: None,
            volume: Some(volume),
        });
        let settings = self.current_settings()?;
        self.with_engine_state("set_voice_guide_volume_realtime", None, |engine, _state| {
            engine.send_command(&EngineCommand::SetVoiceGuideConfig {
                enabled: settings.voice_guide_enabled,
                volume: volume.clamp(0.0, 10.0) as f32,
                route: settings.voice_guide_output.clone(),
                lead_bars: settings.voice_guide_lead_bars,
                count_in_enabled: settings.voice_guide_count_in_enabled,
                count_style: settings.voice_guide_count_style.as_engine_value(),
                jumps_only: settings.voice_guide_jumps_only,
            })?;
            Ok(())
        })
    }

    /// Decode and install the voice-guide clip bank for a language. `voices_dir`
    /// is the bundled resources path (resolved by the command layer from the
    /// Tauri app handle). Decoding happens on the engine command thread.
    ///
    /// Decoding takes a while and grows with the user's announcements, so it
    /// is skipped when the engine already has these same files. Callers just
    /// ask for the bank they need.
    pub fn load_voice_guide_bank(&self, voices_dir: &str, lang: &str) -> Result<(), DesktopError> {
        // Los anuncios personalizados se recorren en cada carga: un WAV nuevo
        // en la carpeta se oye en cuanto se recarga el banco.
        let user_dir = self.app_handle.lock().ok().and_then(|slot| {
            slot.as_ref().and_then(crate::commands::settings::custom_cues_dir)
        });
        let custom_cues = engine_custom_cue_sources(user_dir.as_deref(), Some(voices_dir), lang);
        let key = voice_bank_key(voices_dir, lang, &custom_cues);
        self.with_engine_state("load_voice_guide_bank", None, |engine, state| {
            if state.voice_bank == Some(key) {
                return Ok(());
            }
            state.voice_bank = None;
            engine.send_command(&EngineCommand::LoadVoiceGuideBank {
                voices_dir: voices_dir.to_string(),
                lang: lang.to_string(),
                custom_cues: custom_cues.clone(),
            })?;
            state.voice_bank = Some(key);
            Ok(())
        })
    }

    /// Play one recording through the voice guide's output; `None` stops it.
    pub fn preview_voice_cue(&self, path: Option<&std::path::Path>) -> Result<(), DesktopError> {
        self.with_engine_state("preview_voice_cue", None, |engine, _state| {
            engine.send_command(&EngineCommand::PreviewVoiceCue {
                path: path.map(|path| path.to_string_lossy().into_owned()).unwrap_or_default(),
            })?;
            // The stream may be suspended while idle: wake it, as Play does.
            if path.is_some() {
                engine.send_command(&EngineCommand::SetOutputSuspended { suspended: false })?;
            }
            Ok(())
        })
    }

    /// Apply a click change from an automation cue. `edit` patches a copy of
    /// the current settings; the full config then goes to the engine live, as
    /// the popover does, so a cue never reopens the device mid-song.
    pub fn set_metronome_automation_realtime(
        &self,
        edit: impl FnOnce(&mut AppSettings),
    ) -> Result<(), DesktopError> {
        let previous = self.automation_base_settings()?;
        let mut settings = previous.clone();
        edit(&mut settings);
        if settings == previous {
            return Ok(());
        }
        self.set_metronome_sound_realtime(&settings)?;
        self.commit_automation_settings(settings)
    }

    /// Apply a voice-guide change from an automation cue. Same contract as
    /// [`Self::set_metronome_automation_realtime`]; a new language (or a guide
    /// switched on, whose bank may never have been decoded) loads its clips
    /// before the config is pushed, so the first announcement already speaks it.
    pub fn set_voice_guide_automation_realtime(
        &self,
        edit: impl FnOnce(&mut AppSettings),
    ) -> Result<(), DesktopError> {
        let previous = self.automation_base_settings()?;
        let mut settings = previous.clone();
        edit(&mut settings);
        if settings == previous {
            return Ok(());
        }
        let needs_bank = settings.voice_guide_language != previous.voice_guide_language
            || (settings.voice_guide_enabled && !previous.voice_guide_enabled);
        if needs_bank {
            let bank = self.app_handle.lock().ok().and_then(|slot| {
                let banks = crate::commands::languages::VoiceBanks::for_app(slot.as_ref()?);
                banks.resolve(&settings.voice_guide_language)
            });
            if let Some((voices_dir, lang)) = bank {
                self.load_voice_guide_bank(&voices_dir, &lang)?;
            }
        }
        self.set_voice_guide_config_realtime(&settings)?;
        self.commit_automation_settings(settings)
    }

    /// What a cue edits: the app's settings store, not this controller's copy.
    /// `save_settings` (library places, video choice…) only updates the store,
    /// so this copy can lag behind it; a cue that started from it and then
    /// stored and broadcast the result wiped a library folder added since the
    /// app started. Falls back to this copy without an app (headless tests).
    fn automation_base_settings(&self) -> Result<AppSettings, DesktopError> {
        let stored = self.app_handle.lock().ok().and_then(|slot| {
            slot.as_ref()
                .and_then(|app| app.try_state::<crate::infra::settings::AppSettingsStore>())
                .and_then(|store| store.current().ok())
        });
        match stored {
            Some(settings) => Ok(settings),
            None => self.current_settings(),
        }
    }

    /// Settings a cue changed behind the UI's back: keep the engine's copy and
    /// the app's settings store in step (a MIDI "toggle click" right after must
    /// toggle from the cue's state) and tell every UI. Not written to disk — a
    /// cue shapes the show, the user's saved defaults stay theirs.
    fn commit_automation_settings(&self, settings: AppSettings) -> Result<(), DesktopError> {
        self.replace_settings(settings.clone())?;
        if let Ok(slot) = self.app_handle.lock() {
            if let Some(store) = slot
                .as_ref()
                .and_then(|app| app.try_state::<crate::infra::settings::AppSettingsStore>())
            {
                let _ = store.set(settings.clone());
            }
        }
        self.emit_settings_updated(&settings);
        Ok(())
    }

    /// Push the ambient-pad config (enabled/volume/route/key/pad_id) to the
    /// engine live, without reopening the device. Mirrors the metronome path.
    pub fn set_pad_config_realtime(&self, settings: &AppSettings) -> Result<(), DesktopError> {
        self.with_engine_state("set_pad_config_realtime", None, |engine, _state| {
            engine.send_command(&pad_config_command(settings))?;
            Ok(())
        })
    }

    /// Update only the live pad gain while a fader is moving. The full pad
    /// settings are replaced and persisted once when the gesture commits.
    pub fn set_pad_volume_realtime(&self, volume: f64) -> Result<(), DesktopError> {
        let mut settings = self.current_settings()?;
        settings.pad_volume = volume.clamp(0.0, 10.0);
        self.with_engine_state("set_pad_volume_realtime", None, |engine, _state| {
            engine.send_command(&pad_config_command(&settings))?;
            Ok(())
        })
    }

    /// Apply a complete pad state from an automation cue. Pack/key changes use
    /// the same detached decoder as manual changes; decoding runs on a worker
    /// thread so the transport/session lock is never held while reading a long
    /// pad file. The renderer performs the normal click-free swap on completion.
    #[allow(clippy::too_many_arguments)]
    pub fn set_pad_automation_realtime(
        &self,
        enabled: bool,
        pad_id: &str,
        pad_key: i32,
        volume: f64,
        output: &str,
        fade_in_seconds: f64,
        fade_out_seconds: f64,
    ) -> Result<(), DesktopError> {
        let mut settings = self.automation_base_settings()?;
        let clip_changed = settings.pad_id != pad_id || settings.pad_key != pad_key;
        // Enabling the pad must also decode its clip. set_pad_config_realtime
        // only pushes atomics — it never calls set_clip — so a cue that turns a
        // pad on without changing pad_id/pad_key installs no clip and the pad
        // stays silent ("it is on, you hit play and nothing sounds"), until some
        // later key change happens to decode one. The desktop toggle and the
        // remote already treat a disabled->enabled transition as needing a
        // decode; this path was the one that did not.
        let just_enabled = enabled && !settings.pad_enabled;
        settings.pad_enabled = enabled;
        settings.pad_id = pad_id.to_string();
        settings.pad_key = pad_key.clamp(0, 11);
        settings.pad_volume = volume.clamp(0.0, 10.0);
        settings.pad_output = output.to_string();
        // The cue carries its own soft entrance / exit so a mid-song pad can
        // swell in gently regardless of the pad's default fade settings.
        settings.pad_fade_in_seconds = fade_in_seconds.clamp(0.0, 30.0);
        settings.pad_fade_out_seconds = fade_out_seconds.clamp(0.0, 30.0);
        // Only the engine gets the cue's swap time: the user's general crossfade
        // must not change because a cue went by.
        let mut live = settings.clone();
        live.pad_crossfade_seconds = pad_cue_crossfade_seconds(fade_out_seconds, &settings);
        self.set_pad_config_realtime(&live)?;
        self.replace_settings(settings.clone())?;
        // The cue changed the pad behind the UI's back: without this the pad
        // sounds but the Pads button/popover still show the previous state.
        self.emit_settings_updated(&settings);

        if (clip_changed || just_enabled) && !settings.pad_id.is_empty() {
            let (loader, pads_dir) = {
                let mut state = self.state.lock().map_err(|_| {
                    DesktopError::AudioCommand("audio v2 state lock poisoned".into())
                })?;
                let pads_dir = state.pads_dir.clone();
                if state.engine.is_none() {
                    let engine = Engine::new()
                        .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
                    engine
                        .initialize()
                        .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
                    state.engine = Some(engine);
                }
                let loader = state.engine.as_ref().expect("engine initialized above").pad_loader();
                (loader, pads_dir)
            };
            if let Some(pads_dir) = pads_dir {
                let pad_id = settings.pad_id.clone();
                let key = settings.pad_key;
                std::thread::spawn(move || {
                    if !loader.load(&pads_dir, &pad_id, key, 0) {
                        eprintln!("[pads] cue could not load key {key} of pad '{pad_id}'");
                    }
                });
            }
        }
        Ok(())
    }

    /// Decode a single ambient-pad key from disk and swap it into the renderer.
    /// `pads_dir` is the installed-pads base dir (resolved by the command
    /// layer).
    ///
    /// The (multi-second) MP3 decode of a ~15-min pad runs WITHOUT the engine
    /// state lock held: we take the lock only briefly to obtain a detached
    /// `PadClipLoader`, release it, and then decode. Previously this ran the
    /// decode under `with_engine_state`, holding `self.state` for seconds — and
    /// `engine_snapshot` (polled constantly for meters/playhead) takes the same
    /// lock, so the whole UI and playback froze on every key change. See the
    /// engine-lock-wait freeze notes.
    pub fn load_pad_clip(&self, pads_dir: &str, pad_id: &str, key: i32) -> Result<(), DesktopError> {
        // Brief lock: ensure the engine exists and grab the detached loader.
        let loader = {
            let mut state = self
                .state
                .lock()
                .map_err(|_| DesktopError::AudioCommand("audio v2 state lock poisoned".into()))?;
            state.pads_dir = Some(pads_dir.to_string());
            if state.engine.is_none() {
                let engine =
                    Engine::new().map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
                engine
                    .initialize()
                    .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
                state.engine = Some(engine);
            }
            state
                .engine
                .as_ref()
                .expect("engine initialized above")
                .pad_loader()
            // lock dropped here
        };
        // Slow decode + atomic swap, OFF the lock. sample_rate=0 → engine uses
        // its current device rate.
        if loader.load(pads_dir, pad_id, key, 0) {
            Ok(())
        } else {
            // The pad would be "on" and silent with no hint why (a Mac user's
            // downloaded pads stopped sounding and nothing said so). The prefix
            // is what the UI translates.
            Err(DesktopError::AudioCommand(format!(
                "pad clip failed to load: pad '{pad_id}' key {key} in '{pads_dir}'"
            )))
        }
    }

    pub fn realtime_control_diagnostics(&self) -> RealtimeControlDiagnostics {
        RealtimeControlDiagnostics {
            live_mix_realtime_command_count: self
                .live_mix_realtime_command_count
                .load(Ordering::Relaxed),
            live_mix_ensure_live_track_count: self
                .live_mix_ensure_live_track_count
                .load(Ordering::Relaxed),
            metronome_realtime_toggle_count: self
                .metronome_realtime_toggle_count
                .load(Ordering::Relaxed),
            metronome_realtime_volume_count: self
                .metronome_realtime_volume_count
                .load(Ordering::Relaxed),
            commit_mix_command_count: self.commit_mix_command_count.load(Ordering::Relaxed),
            commit_pitch_command_count: self.commit_pitch_command_count.load(Ordering::Relaxed),
            transport_timing_update_count: self
                .transport_timing_update_count
                .load(Ordering::Relaxed),
            commit_model_only_count: self.commit_model_only_count.load(Ordering::Relaxed),
            session_rebuild_count: self.session_rebuild_count.load(Ordering::Relaxed),
            last_session_rebuild_reason: self
                .last_session_rebuild_reason
                .lock()
                .map(|r| r.clone())
                .unwrap_or_default(),
        }
    }

    pub fn current_settings(&self) -> Result<AppSettings, DesktopError> {
        self.state
            .lock()
            .map(|state| state.settings.clone())
            .map_err(|_| DesktopError::AudioCommand("audio v2 state lock poisoned".into()))
    }

    /// Update the cached settings without touching the audio device. Used by
    /// realtime paths (e.g. metronome sound) that send their own engine command
    /// but must keep `current_settings()` consistent for later device changes.
    pub fn replace_settings(&self, settings: AppSettings) -> Result<(), DesktopError> {
        self.state
            .lock()
            .map(|mut state| {
                pitch_prerender::set_enabled(settings.prerendered_pitch);
                pitch_prerender::set_bridge_live(settings.prerendered_pitch_bridge);
                state.settings = settings
            })
            .map_err(|_| DesktopError::AudioCommand("audio v2 state lock poisoned".into()))
    }

    /// Same, for a path that owns only some of the fields: the rest of the copy
    /// stays as the engine last got it. Replacing it whole with an older copy
    /// hid a later change (pause at song end, say) from the next diff, and the
    /// engine kept it on with the switch off.
    pub fn patch_settings(&self, patch: impl FnOnce(&mut AppSettings)) -> Result<(), DesktopError> {
        self.state
            .lock()
            .map(|mut state| patch(&mut state.settings))
            .map_err(|_| DesktopError::AudioCommand("audio v2 state lock poisoned".into()))
    }

    /// Broadcast a settings change made by a realtime path to every UI that
    /// mirrors it (main window + remote). Best-effort: a missing app handle
    /// (headless tests) or a failed emit must never break the audio path.
    pub fn emit_settings_updated(&self, settings: &AppSettings) {
        if let Ok(slot) = self.app_handle.lock() {
            if let Some(app_handle) = slot.as_ref() {
                let _ = app_handle.emit("settings:updated", settings.clone());
            }
        }
        if let Ok(remote_handle) = self.remote_handle.lock() {
            if let Some(remote_handle) = remote_handle.as_ref() {
                remote_handle.publish_settings(settings);
            }
        }
    }

    pub fn apply_settings(&self, settings: AppSettings) -> Result<(), DesktopError> {
        self.apply_settings_with_stream_rebuild(settings, true)
    }

    pub fn apply_settings_with_stream_rebuild(
        &self,
        mut settings: AppSettings,
        rebuild_stream: bool,
    ) -> Result<(), DesktopError> {
        self.with_engine_state("apply_settings", None, |engine, state| {
            // Only touch the audio DEVICE (open/reconfigure — multi-second on
            // slow DirectSound stacks, and it holds the lock) when the
            // device-affecting settings actually changed. The caller (state.rs)
            // sets rebuild_stream = device_changed || output_channels_changed.
            // Metronome / voice-only changes skip this entirely (they used to
            // needlessly reopen the device and freeze playback). Startup passes
            // rebuild_stream = true.
            let rate_before = engine_sample_rate(engine);
            // Before the device opens, so its first block already plays the
            // Master and the Monitor on the outputs the user gave them.
            engine.send_command(&EngineCommand::SetBusOutputs {
                master: settings.master_output.clone(),
                monitor: settings.monitor_output.clone(),
            })?;
            if rebuild_stream {
            // Device-open errors must NOT abort apply_settings. There are
            // two failure modes we treat differently:
            //   (a) the saved device is GONE (unplugged USB, removed driver,
            //       renamed). It will never come back under this id, so we
            //       clear the saved selection and fall back to default.
            //   (b) the saved device EXISTS but its open call failed (ASIO
            //       hogged by another app, sample-rate negotiation failure,
            //       driver in a bad state). This is transient — keep the
            //       saved selection so the next launch can retry, and fall
            //       back to default for now.
            if let Some(device_id) = settings
                .selected_output_device_id
                .clone()
                .or_else(|| settings.selected_output_device.clone())
            {
                let active_channels: Vec<i32> = settings
                    .enabled_output_channels
                    .iter()
                    .map(|c| *c as i32)
                    .collect();
                // Probe the available devices BEFORE attempting to open
                // the saved one. A failed setAudioDeviceSetup can leave
                // the JUCE manager in a degraded state where subsequent
                // list_devices() calls return an empty list — that's
                // the "audio settings only shows System default" bug
                // reported when the user changes headphones between
                // sessions. Checking first means we skip the doomed
                // open entirely and go straight to system default.
                let mut available = engine.list_devices().unwrap_or_default();
                // Same merge as list_devices(): on Android a saved USB-interface
                // id lives only in the JNI enumeration, so probing the engine
                // list alone declared it "gone", wiped the selection and fell
                // back to the built-in speaker on every launch.
                crate::platform::append_platform_output_devices(&mut available);
                let device_exists = available
                    .iter()
                    .any(|d| d.device_id == device_id || d.device_name == device_id);
                if audio_debug_logging_enabled() {
                    eprintln!(
                        "[libretracks-audio] apply_settings: {} device(s) available; \
                         saved='{device_id}' present={device_exists}",
                        available.len(),
                    );
                }
                let attempt_result = if device_exists {
                    engine.send_command(&EngineCommand::SetOutputDevice {
                        device_id: device_id.clone(),
                        active_channels: active_channels.clone(),
                    })
                } else {
                    if audio_debug_logging_enabled() {
                        eprintln!(
                            "[libretracks-audio] saved output device '{device_id}' is not in \
                             the current device list; skipping its open attempt and clearing \
                             the saved selection so future launches don't keep failing."
                        );
                    }
                    settings.selected_output_device = None;
                    settings.selected_output_device_id = None;
                    settings.selected_output_device_name = None;
                    Err(EngineError::Internal(
                        "saved device not present".to_string(),
                    ))
                };
                if let Err(error) = attempt_result {
                    if device_exists && audio_debug_logging_enabled() {
                        eprintln!(
                            "[libretracks-audio] saved output device '{device_id}' exists \
                             but failed to open ({error}); falling back to system default."
                        );
                    }
                    // Two-tier fallback: first try the system default
                    // (empty device_id). If that also fails, walk the
                    // enumerated device list and open the first one
                    // that the engine accepts. Without this, a user
                    // whose saved default points to a flaky alias
                    // (e.g. DirectSound's "Controlador primario de
                    // sonido", which can refuse to open after audio
                    // hardware changes) ends up with no working
                    // device at all, even though several other
                    // perfectly fine devices are in the list.
                    let mut opened = engine
                        .send_command(&EngineCommand::SetOutputDevice {
                            device_id: String::new(),
                            active_channels: active_channels.clone(),
                        })
                        .is_ok();
                    if !opened {
                        for candidate in available.iter() {
                            // Skip the same id we already failed on.
                            if candidate.device_id == device_id
                                || candidate.device_name == device_id
                            {
                                continue;
                            }
                            // Prefer non-"primary alias" devices —
                            // those are the ones that commonly fail.
                            if candidate
                                .device_name
                                .to_ascii_lowercase()
                                .contains("controlador primario")
                                || candidate
                                    .device_name
                                    .to_ascii_lowercase()
                                    .contains("primary sound driver")
                            {
                                continue;
                            }
                            if engine
                                .send_command(&EngineCommand::SetOutputDevice {
                                    device_id: candidate.device_id.clone(),
                                    active_channels: active_channels.clone(),
                                })
                                .is_ok()
                            {
                                eprintln!(
                                    "[libretracks-audio] fallback opened '{}'.",
                                    candidate.device_id,
                                );
                                opened = true;
                                break;
                            }
                        }
                    }
                    if !opened {
                        // Truly nothing opened. Log unconditionally so
                        // the silent-transport state has a paper trail.
                        eprintln!(
                            "[libretracks-audio] no audio output could be opened after \
                             rejecting '{device_id}'; tried system default and every \
                             enumerated device. Transport will run silently until the \
                             user picks a device that opens cleanly."
                        );
                    }
                }
            } else {
                // No device id saved means the user selected "System default".
                // Previously this branch did nothing, so picking "Default" while
                // a concrete device was open left that device open and the change
                // appeared to be ignored. Explicitly open the OS default device
                // (empty device_id) so the engine switches to whatever Windows
                // currently treats as the default endpoint.
                let active_channels: Vec<i32> = settings
                    .enabled_output_channels
                    .iter()
                    .map(|c| *c as i32)
                    .collect();
                if let Err(error) = engine.send_command(&EngineCommand::SetOutputDevice {
                    device_id: String::new(),
                    active_channels,
                }) {
                    eprintln!(
                        "[libretracks-audio] failed to open system default output \
                         device ({error}); transport may run silently until a device \
                         is picked."
                    );
                }
            }
            // Sample rate / buffer size are also best-effort — bad combos
            // shouldn't kill startup either.
            if let Some(sample_rate) = settings.output_sample_rate {
                if let Err(error) = engine.send_command(&EngineCommand::SetSampleRate {
                    sample_rate: sample_rate as i32,
                }) {
                    if audio_debug_logging_enabled() {
                        eprintln!(
                            "[libretracks-audio] sample rate {sample_rate} \
                             rejected ({error}); using device default."
                        );
                    }
                    settings.output_sample_rate = None;
                }
            }
            if let AudioBufferSizeRequest::Fixed(buffer_size) = settings.output_buffer_size {
                if let Err(error) = engine.send_command(&EngineCommand::SetBufferSize {
                    buffer_size: buffer_size as i32,
                }) {
                    if audio_debug_logging_enabled() {
                        eprintln!(
                            "[libretracks-audio] buffer size {buffer_size} \
                             rejected ({error}); using device default."
                        );
                    }
                    settings.output_buffer_size = AudioBufferSizeRequest::Default;
                }
            }
            // Low-latency mode (Android/Oboe only; a no-op on desktop backends).
            // Sent last so it reopens the stream with the final device + SR in
            // place. Best-effort like the others — a rejected mode must not kill
            // apply_settings.
            if let Err(error) = engine.send_command(&EngineCommand::SetLowLatency {
                enabled: settings.low_latency_output,
            }) {
                if audio_debug_logging_enabled() {
                    eprintln!(
                        "[libretracks-audio] low-latency mode \
                         {} rejected ({error}); keeping previous mode.",
                        settings.low_latency_output,
                    );
                }
            }
            } // end if rebuild_stream
            forget_session_after_rate_change(state, rate_before, engine_sample_rate(engine));

            // Hilos del pool de render. Fuera del `if rebuild_stream`: cambiarlo
            // no necesita reabrir el dispositivo, y el motor lo aplica entre
            // bloques sin cortar el audio. 0 = automatico.
            if let Err(error) = engine.send_command(&EngineCommand::SetRenderThreads {
                threads: if settings.audio_single_thread_render { 1 } else { 0 },
            }) {
                if audio_debug_logging_enabled() {
                    eprintln!(
                        "[libretracks-audio] render thread count rejected ({error});                          keeping previous value."
                    );
                }
            }
            // Metronome config is a pure state setter; if THIS fails it's a
            // genuine engine bug, so we DO propagate.
            engine.send_command(&EngineCommand::SetMetronomeConfig {
                enabled: settings.metronome_enabled,
                volume: metronome_engine_volume(settings.metronome_volume),
                route: settings.metronome_output.clone(),
                accent_enabled: settings.metronome_accent_enabled,
                accent_preset: settings.metronome_accent_preset,
                beat_preset: settings.metronome_beat_preset,
                accent_pitch: settings.metronome_accent_pitch,
                beat_pitch: settings.metronome_beat_pitch,
                subdivision: settings.metronome_subdivision,
                subdivision_preset: settings.metronome_subdivision_preset,
                subdivision_pitch: settings.metronome_subdivision_pitch,
                subdivision_gain: settings.metronome_subdivision_gain,
                compound_accents: settings.metronome_compound_accents,
            })?;
            // Voice-guide config (the clip bank is loaded separately via the
            // command layer, which knows the bundled resources path).
            engine.send_command(&EngineCommand::SetVoiceGuideConfig {
                enabled: settings.voice_guide_enabled,
                volume: settings.voice_guide_volume as f32,
                route: settings.voice_guide_output.clone(),
                lead_bars: settings.voice_guide_lead_bars,
                count_in_enabled: settings.voice_guide_count_in_enabled,
                count_style: settings.voice_guide_count_style.as_engine_value(),
                jumps_only: settings.voice_guide_jumps_only,
            })?;
            // Ambient-pad config (the key clip is decoded separately via the
            // command layer, which knows the installed-pads path).
            engine.send_command(&pad_config_command(&settings))?;
            // Loops de batería y one shots: configuración (los patrones y las
            // muestras los manda sync_rhythm, que conoce la biblioteca).
            engine.send_command(&rhythm_loop_config(&settings))?;
            engine.send_command(&EngineCommand::SetOneShotConfig {
                route: settings.one_shot_output.clone(),
                gain: settings.one_shot_volume as f32,
            })?;
            // Pure mixer flag, like the metronome config: a failure here is an
            // engine bug, so it propagates.
            engine.send_command(&EngineCommand::SetPauseAtSongEnd {
                enabled: settings.pause_at_song_end,
            })?;
            engine.send_command(&EngineCommand::SetSongGapVamp {
                enabled: settings.vamp_between_songs,
            })?;
            engine.send_command(&EngineCommand::SetCrossfadeShort {
                enabled: settings.crossfade_short_enabled(),
            })?;
            // Where the track meters measure: an atomic in the mixer, so it is
            // a pure flag like the two above.
            engine.send_command(&EngineCommand::SetTrackMeterMode {
                mode: settings.track_meter_mode,
            })?;
            pitch_prerender::set_enabled(settings.prerendered_pitch);
            pitch_prerender::set_bridge_live(settings.prerendered_pitch_bridge);
            state.settings = settings;
            Ok(())
        })
    }

    pub fn stop(&self) -> Result<(), DesktopError> {
        self.with_engine_state("stop", None, |engine, state| {
            engine.send_command(&EngineCommand::Stop)?;
            state.running = false;
            state.anchor_started_at = None;
            state.last_stop = Some(AudioStopSummary {
                elapsed_ms: 0.0,
                stopped_sinks: 1,
            });
            Ok(())
        })
    }

    /// Silence a holding vamp between songs without playing (user Pause/Stop).
    pub fn end_song_gap_vamp(&self) -> Result<(), DesktopError> {
        self.with_engine_state("end_song_gap_vamp", None, |engine, _state| {
            engine.send_command(&EngineCommand::EndSongGapVamp)?;
            Ok(())
        })
    }

    /// Send one engine command (redundancy pilot tone, step 08).
    pub fn send_engine_command(&self, command: &EngineCommand, kind: &str) -> Result<(), DesktopError> {
        self.with_engine_state(kind, None, |engine, _state| {
            engine.send_command(command)?;
            Ok(())
        })
    }

    /// The light engine snapshot (no per-source state), without waiting for
    /// the state lock. None when a command holds it.
    pub fn light_snapshot(&self) -> Option<EngineSnapshot> {
        let state = self.state.try_lock().ok()?;
        state.engine.as_ref()?.get_meter_snapshot().ok()
    }

    /// Redundancy: a short relative seek with the engine's 128-frame fade
    /// (`SeekRelative`), to correct a backup's drift. No session reload, no
    /// re-preparation, no anchor reset beyond shifting it by the same delta.
    pub fn nudge(&self, delta_seconds: f64) -> Result<(), DesktopError> {
        self.with_engine_state("nudge", None, |engine, state| {
            let rate = engine_frame_rate(engine);
            let delta_frames = (delta_seconds * rate).round() as i64;
            if delta_frames == 0 {
                return Ok(());
            }
            engine.send_command(&EngineCommand::SeekRelative { delta_frames })?;
            if let Some(anchor) = state.anchor_position_seconds.as_mut() {
                *anchor += delta_frames as f64 / rate;
            }
            Ok(())
        })
    }

    pub fn start_master_fade(
        &self,
        target_gain: f32,
        duration_seconds: f64,
    ) -> Result<(), DesktopError> {
        self.start_master_fade_from(None, target_gain, duration_seconds)
    }

    /// Like `start_master_fade`, but the ramp starts at `from_gain` instead
    /// of the current gain. The mixer applies only the latest fade request
    /// per block, so "mute, then ramp up" must travel as one request.
    pub fn start_master_fade_from(
        &self,
        from_gain: Option<f32>,
        target_gain: f32,
        duration_seconds: f64,
    ) -> Result<(), DesktopError> {
        self.with_engine_state("start_master_fade", None, |engine, _state| {
            if jump_debug_logging_enabled() {
                eprintln!(
                    "[LT_JUMP_DEBUG][rust-command] start_master_fade from_gain={from_gain:?} target_gain={target_gain:.6} duration_seconds={duration_seconds:.9}"
                );
            }
            engine.send_command(&EngineCommand::StartMasterFade {
                target_gain: target_gain.clamp(0.0, 1.0),
                duration_seconds: duration_seconds.max(0.0),
                from_gain: from_gain.map(|gain| gain.clamp(0.0, 1.0)),
            })?;
            Ok(())
        })
    }

    /// What the engine currently runs at, and what the open device can do.
    ///
    /// The supported list is empty whenever we couldn't ask — only the OPEN
    /// device reports its rates, and rate-lying backends report none — so
    /// callers must read empty as "unknown", never "supports nothing".
    pub fn current_sample_rate_capabilities(&self) -> (u32, Vec<u32>) {
        let Ok(snapshot) = self.engine_snapshot() else {
            return (0, Vec::new());
        };
        let engine_rate = snapshot.device.sample_rate.max(0) as u32;
        let supported = snapshot
            .device
            .supported_sample_rates
            .iter()
            .filter(|rate| **rate > 0)
            .map(|rate| *rate as u32)
            .collect();
        (engine_rate, supported)
    }

    /// Reopen the device at `sample_rate`.
    ///
    /// Used when a session's audio is at a rate the engine isn't running at:
    /// matching the device to the audio turns a decode+resample+cache of every
    /// file into plain native streaming. Best-effort — a driver may refuse, in
    /// which case the engine keeps its current rate and the caller falls back
    /// to converting.
    pub fn set_output_sample_rate(&self, sample_rate: u32) -> Result<(), DesktopError> {
        self.with_engine_state("set_output_sample_rate", None, |engine, state| {
            let rate_before = engine_sample_rate(engine);
            engine.send_command(&EngineCommand::SetSampleRate {
                sample_rate: sample_rate as i32,
            })?;
            forget_session_after_rate_change(state, rate_before, engine_sample_rate(engine));
            Ok(())
        })
    }

    pub fn engine_snapshot(&self) -> Result<EngineSnapshot, DesktopError> {
        self.engine_snapshot_inner(false)
    }

    /// The engine's audio clock (redundancy step 02): where the transport was
    /// at the start of the last rendered block and how long ago, plus the
    /// output latency. Cheap: a plain C struct, no JSON. Like the meter
    /// thread, never waits for the state lock: None when a command holds it
    /// (skip this sample) or before the engine has rendered anything.
    pub fn audio_clock_reading(&self) -> Option<lt_audio_engine_v2::AudioClockReading> {
        let state = self.state.try_lock().ok()?;
        state.engine.as_ref()?.audio_clock()
    }

    pub fn project_audio_preparation_snapshot(&self) -> Result<EngineSnapshot, DesktopError> {
        self.engine_snapshot_inner(true)
    }

    fn engine_snapshot_inner(
        &self,
        current_sources_only: bool,
    ) -> Result<EngineSnapshot, DesktopError> {
        // Defense in depth: retry a few times before giving up with "state
        // locked". The root cause of long lock holds is fixed (waits no longer
        // hold the lock), but a brief overlap with any other command shouldn't
        // make a project load/save fail. ~3 tries x 10ms covers short overlaps;
        // a genuinely poisoned lock fails immediately (no point retrying).
        const SNAPSHOT_LOCK_RETRIES: u32 = 3;
        let mut state = 'acquire: loop {
            for attempt in 0..SNAPSHOT_LOCK_RETRIES {
                match self.state.try_lock() {
                    Ok(guard) => break 'acquire guard,
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err(DesktopError::AudioCommand(
                            "audio v2 state lock poisoned".into(),
                        ))
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {
                        if attempt + 1 < SNAPSHOT_LOCK_RETRIES {
                            thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
            }
            return Err(DesktopError::AudioCommand(
                "engine_snapshot: state locked".into(),
            ));
        };
        let mut snapshot = ensure_engine(&mut state)?
            .get_snapshot()
            .map_err(|e| DesktopError::AudioCommand(e.to_string()))?;
        if current_sources_only {
            snapshot.source_states.retain(|source| {
                state
                    .current_song_source_ids
                    .contains(&normalize_source_id(&source.source_id))
            });
        }
        Ok(snapshot)
    }

    /// Enumerate output devices through the LIVE engine (the one playback uses),
    /// reusing it via `ensure_engine` instead of spinning up a throwaway engine.
    /// The throwaway path paid a full, multi-second `open_device` on every
    /// Settings open (and on a process-global DirectSound stack it tore down the
    /// live playback stream). Uses try_lock with a short retry so a device-list
    /// refresh never blocks behind an in-flight command — it degrades to "state
    /// locked" exactly like engine_snapshot.
    pub fn list_devices(
        &self,
        force_rescan: bool,
    ) -> Result<AudioOutputDevicesResponse, DesktopError> {
        const LIST_LOCK_RETRIES: u32 = 3;
        let mut state = 'acquire: loop {
            for attempt in 0..LIST_LOCK_RETRIES {
                match self.state.try_lock() {
                    Ok(guard) => break 'acquire guard,
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err(DesktopError::AudioCommand(
                            "audio v2 state lock poisoned".into(),
                        ))
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {
                        if attempt + 1 < LIST_LOCK_RETRIES {
                            thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
            }
            return Err(DesktopError::AudioCommand(
                "list_devices: state locked".into(),
            ));
        };
        let mut devices = ensure_engine(&mut state)?
            .list_devices_ext(force_rescan)
            .map_err(|e| DesktopError::AudioCommand(e.to_string()))?;
        // Android: the engine's Oboe backend only knows the AAudio default
        // route, so the concrete endpoints (USB interface, Bluetooth, wired)
        // come from the JNI enumeration. Without this the Settings dropdown
        // showed a single "system output" entry and a plugged-in USB audio
        // interface was simply not listed. No-op on desktop.
        crate::platform::append_platform_output_devices(&mut devices);
        Ok(devices_response(devices))
    }

    pub fn debug_snapshot(&self) -> Result<AudioDebugSnapshot, DesktopError> {
        let mut state = match self.state.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err(DesktopError::AudioCommand(
                    "debug_snapshot: state locked".into(),
                ))
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(DesktopError::AudioCommand(
                    "audio v2 state lock poisoned".into(),
                ))
            }
        };
        let snapshot = ensure_engine(&mut state)?.get_snapshot().ok();
        let device = snapshot.as_ref().map(|snapshot| snapshot.device.clone());
        let cpu = snapshot.as_ref().map(|snapshot| snapshot.cpu.clone());
        let estimated_position_seconds = snapshot
            .as_ref()
            .map(|snapshot| snapshot.current_seconds)
            .or_else(|| estimate_position(&state));

        let mut runtime_state = AudioRuntimeStateSummary::default();
        if let Some(snapshot) = snapshot.as_ref() {
            runtime_state.ram_cache_used_mb =
                (snapshot.source_cache.ram_bytes_used / (1024 * 1024)) as usize;
            runtime_state.disk_cache_used_mb =
                (snapshot.source_cache.disk_bytes_used / (1024 * 1024)) as usize;
            runtime_state.cached_audio_buffers = snapshot.source_cache.blocks_cached as usize;
            runtime_state.cached_audio_preload_bytes =
                snapshot.source_cache.ram_bytes_used as usize;
        }

        Ok(AudioDebugSnapshot {
            enabled: true,
            log_commands: false,
            command_count: state.command_count,
            last_command: state.last_command.clone(),
            last_restart: state.last_restart.clone(),
            last_sync: state.last_sync.clone(),
            last_stop: state.last_stop.clone(),
            runtime_state,
            playhead: AudioPlayheadEstimate {
                running: state.running,
                anchor_position_seconds: state.anchor_position_seconds,
                estimated_position_seconds,
                song_duration_seconds: state.song_duration_seconds,
                anchor_age_ms: state
                    .anchor_started_at
                    .map(|started| started.elapsed().as_secs_f64() * 1000.0),
                last_start_reason: state.last_start_reason.clone(),
            },
            backend_counters: AudioBackendCountersSummary {
                backend: device.as_ref().map(|device| device.backend.clone()),
                device: device.as_ref().map(|device| device.device_name.clone()),
                sample_rate: device
                    .as_ref()
                    .map(|device| device.sample_rate.max(0) as u32)
                    .unwrap_or_default(),
                actual_buffer_size: device
                    .as_ref()
                    .map(|device| device.buffer_size.max(0) as usize)
                    .unwrap_or_default(),
                callback_count: cpu
                    .as_ref()
                    .map(|cpu| cpu.callback_count.max(0) as u64)
                    .unwrap_or_default(),
                xrun_count: cpu
                    .as_ref()
                    .map(|cpu| cpu.underrun_count.max(0) as u64)
                    .unwrap_or_default(),
                ..AudioBackendCountersSummary::default()
            },
        })
    }

    /// Cambio de tono preparado: si lo que el motor debería sonar ahora
    /// (audio preparado que ya está en disco, o la reserva del tono anterior)
    /// no es lo que tiene, le reenvía las pistas con un upsert. Encola además
    /// lo que falte. Antes del upsert deja cargadas las fuentes nuevas, para
    /// que el cambio no tenga un hueco de silencio.
    ///
    /// Se llama tras cada edición confirmada y cuando la cola termina.
    pub fn refresh_prerendered_clips(&self, song: &Song) -> Result<(), DesktopError> {
        self.refresh_prerendered_clips_inner(song, true)
    }

    /// Solo la primera mitad de [`Self::refresh_prerendered_clips`]: deja
    /// cargado en el motor el audio preparado nuevo, sin tocar la sesión. Se
    /// llama sin el lock de la sesión, para que la espera no bloquee la app;
    /// después, con el lock y la canción al día, el refresco ya no espera.
    pub fn preload_prerendered_sources(&self, song: &Song) -> Result<(), DesktopError> {
        self.refresh_prerendered_clips_inner(song, false)
    }

    fn refresh_prerendered_clips_inner(&self, song: &Song, upsert: bool) -> Result<(), DesktopError> {
        if !self.has_loaded_session() {
            return Ok(());
        }
        let mut new_sources: Vec<String> = Vec::new();
        let mut differs = false;
        self.with_engine_state("prerender_plan", None, |engine, state| {
            let resolved = song_with_resolved_audio_paths(state.song_dir.as_deref(), song);
            let mut runtime = song_with_warped_timeline(&resolved);
            // Sobre una copia: la reserva real solo cambia con lo que se envíe.
            let mut sent = state.prerender_sent.clone();
            let (prerendered, missing) = pitch_prerender::substitute(
                &resolved,
                &mut runtime,
                engine_frame_rate(engine) as u32,
                &mut sent,
            );
            if upsert {
                queue_prerenders(&resolved, missing);
            }
            let signature = prerender_signature(&runtime, &prerendered);
            differs = signature != state.prerender_signature;
            if differs {
                new_sources = runtime
                    .clips
                    .iter()
                    .filter(|clip| prerendered.contains(&clip.id))
                    .map(|clip| clip.file_path.clone())
                    .filter(|path| !state.prerender_signature.contains(path.as_str()))
                    .collect();
            }
            Ok(())
        })?;
        if !differs {
            return Ok(());
        }
        if !new_sources.is_empty() {
            self.prepare_sources(&new_sources)?;
            self.wait_for_sources(&new_sources, Duration::from_secs(10));
        }
        if !upsert {
            return Ok(());
        }
        self.upsert_song_tracks(song)
    }

    /// Espera a que el motor tenga listas (o fallidas) estas fuentes.
    fn wait_for_sources(&self, ids: &[String], timeout: Duration) {
        let wanted: HashSet<String> = ids.iter().map(|id| normalize_engine_audio_path(id)).collect();
        let started_at = Instant::now();
        while started_at.elapsed() < timeout {
            let ready = {
                let Ok(state) = self.state.lock() else {
                    return;
                };
                let Some(engine) = state.engine.as_ref() else {
                    return;
                };
                match engine.get_snapshot() {
                    Ok(snapshot) => {
                        let done = snapshot
                            .source_states
                            .iter()
                            .filter(|source| {
                                wanted.contains(&normalize_engine_audio_path(&source.source_id))
                                    && matches!(
                                        source.status.as_str(),
                                        "ready" | "cache_ready" | "failed" | "cancelled"
                                    )
                            })
                            .count();
                        done >= wanted.len()
                    }
                    Err(_) => return,
                }
            };
            if ready {
                return;
            }
            thread::sleep(Duration::from_millis(30));
        }
    }

    /// Resumen del cambio de tono preparado si hay renders en curso. Tiene
    /// prioridad sobre el estado del motor en los dos muestreadores: si solo
    /// lo mirase uno, el sondeo periódico lo pisaría y el indicador no saldría.
    fn prerender_pitch_summary() -> Option<PitchPrepareSummary> {
        let prerender = pitch_prerender::worker().progress();
        if !prerender.active {
            return None;
        }
        Some(PitchPrepareSummary {
            pitch_prepare_active: true,
            pitch_prepare_pending: true,
            pitch_prepare_progress: prerender.percent(),
            pitch_jobs_pending: prerender.total.saturating_sub(prerender.done),
            pitch_jobs_completed: prerender.done,
            pitch_jobs_failed: prerender.failed,
            pitch_prepare_status: "preparing".into(),
            last_pitch_prepare_reason: "prerender".into(),
            ..PitchPrepareSummary::default()
        })
    }

    pub fn pitch_prepare_summary(&self) -> PitchPrepareSummary {
        // Cambio de tono preparado en curso: es lo que el usuario espera ver.
        if let Some(summary) = Self::prerender_pitch_summary() {
            return summary;
        }
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(_) => return PitchPrepareSummary::default(),
        };
        let Ok(snapshot) = ensure_engine(&mut state).and_then(|engine| {
            engine
                .get_snapshot()
                .map_err(|error| DesktopError::AudioCommand(error.to_string()))
        }) else {
            return PitchPrepareSummary::default();
        };
        let pitch = snapshot.pitch;
        PitchPrepareSummary {
            pitch_prepare_active: pitch.pitch_prepare_active,
            pitch_prepare_pending: pitch.pitch_prepare_pending,
            pitch_prepare_progress: pitch.pitch_prepare_progress,
            pitch_proxy_blocks_ready: pitch.pitch_proxy_blocks_ready,
            pitch_proxy_blocks_missing: pitch.pitch_proxy_blocks_missing,
            pitch_proxy_blocks_pending: pitch.pitch_proxy_blocks_pending,
            pitch_jobs_pending: pitch.pitch_jobs_pending,
            pitch_jobs_running: pitch.pitch_jobs_running,
            pitch_jobs_completed: pitch.pitch_jobs_completed,
            pitch_jobs_failed: pitch.pitch_jobs_failed,
            pitch_prepare_status: pitch.pitch_prepare_status,
            pitch_prepare_message: pitch.pitch_prepare_message,
            active_pitch_render_path: pitch.active_pitch_render_path,
            last_pitch_prepare_reason: pitch.last_pitch_prepare_reason,
            last_pitch_proxy_error: pitch.last_pitch_proxy_error,
            last_missing_proxy_key: pitch.last_missing_proxy_key,
            last_missing_proxy_block_index: pitch.last_missing_proxy_block_index,
        }
    }

    /// Aggregate source-preparation readiness for the global "Preparando audio…"
    /// indicator. Mirrors `pitch_prepare_summary`'s plumbing. The aggregate
    /// percent is REAL: each source's live `progress_percent` is averaged, with
    /// terminal sources counted as 100%.
    pub fn source_readiness_summary(&self) -> SourceReadinessSummary {
        // The UI polls this all along, so the log gets them with or without
        // statistics. Before the lock: they need no engine.
        crate::infra::error_log::write_engine_problems();
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(_) => return SourceReadinessSummary::default(),
        };
        let Ok(snapshot) = ensure_engine(&mut state).and_then(|engine| {
            engine
                .get_snapshot()
                .map_err(|error| DesktopError::AudioCommand(error.to_string()))
        }) else {
            return SourceReadinessSummary::default();
        };

        // Only the current song's sources: the engine keeps every source ever
        // registered this run alive across LoadSession (by design, to skip
        // re-decodes), so the raw snapshot total accumulates across sessions.
        let current_sources: Vec<_> = snapshot
            .source_states
            .iter()
            .filter(|source| {
                state
                    .current_song_source_ids
                    .contains(&normalize_source_id(&source.source_id))
            })
            .collect();

        let total = current_sources.len();
        let mut ready_count = 0usize;
        let mut loading_count = 0usize;
        let mut failed_count = 0usize;
        let mut progress_sum: f64 = 0.0;
        for source in &current_sources {
            match source.status.as_str() {
                "ready" | "cache_ready" => {
                    ready_count += 1;
                    progress_sum += 100.0;
                }
                "failed" | "cancelled" => {
                    failed_count += 1;
                    // A source that never loads is a track that plays SILENCE
                    // for the whole song, and nothing else records it: the
                    // wait loop treats failed as done so playback is not held
                    // up, and the only UI mention lives inside the preparing
                    // indicator, which is debounced and gone by the time the
                    // user presses play. Put it in the error log, which the
                    // Diagnostics panel can show on the device.
                    report_failed_source(&source.source_id, &source.error_message);
                    progress_sum += 100.0;
                }
                _ => {
                    // "unloaded" | "loading" (or anything non-terminal).
                    loading_count += 1;
                    progress_sum += source.progress_percent.clamp(0, 100) as f64;
                }
            }
        }

        // Terminal states match the `sources_ready` predicate used by the wait
        // loop: every source is ready/cached or failed/cancelled.
        let sources_ready = total == 0 || (ready_count + failed_count) >= total;
        let progress_percent = if total == 0 {
            100.0
        } else {
            progress_sum / total as f64
        };

        SourceReadinessSummary {
            sources_ready,
            sources_total: total,
            sources_ready_count: ready_count,
            sources_loading_count: loading_count,
            sources_failed_count: failed_count,
            sources_progress_percent: progress_percent,
            cache_ram_used_mb: snapshot.source_cache.ram_bytes_used / (1024 * 1024),
            cache_disk_used_mb: snapshot.source_cache.disk_bytes_used / (1024 * 1024),
        }
    }

    /// Combined sampler: one `get_snapshot()` FFI call yields both pitch and
    /// source-readiness summaries. On Linux, each `get_snapshot()` costs
    /// ~100 ms, so calling this instead of the two separate methods halves
    /// the hold-time of the audio state lock during the periodic sync.
    pub fn pitch_and_source_summary(
        &self,
    ) -> (PitchPrepareSummary, SourceReadinessSummary) {
        let mut state = match self.state.lock() {
            Ok(state) => state,
            Err(_) => return (PitchPrepareSummary::default(), SourceReadinessSummary::default()),
        };
        let Ok(snapshot) = ensure_engine(&mut state).and_then(|engine| {
            engine
                .get_snapshot()
                .map_err(|error| DesktopError::AudioCommand(error.to_string()))
        }) else {
            return (PitchPrepareSummary::default(), SourceReadinessSummary::default());
        };

        let pitch = snapshot.pitch;
        let pitch_summary = PitchPrepareSummary {
            pitch_prepare_active: pitch.pitch_prepare_active,
            pitch_prepare_pending: pitch.pitch_prepare_pending,
            pitch_prepare_progress: pitch.pitch_prepare_progress,
            pitch_proxy_blocks_ready: pitch.pitch_proxy_blocks_ready,
            pitch_proxy_blocks_missing: pitch.pitch_proxy_blocks_missing,
            pitch_proxy_blocks_pending: pitch.pitch_proxy_blocks_pending,
            pitch_jobs_pending: pitch.pitch_jobs_pending,
            pitch_jobs_running: pitch.pitch_jobs_running,
            pitch_jobs_completed: pitch.pitch_jobs_completed,
            pitch_jobs_failed: pitch.pitch_jobs_failed,
            pitch_prepare_status: pitch.pitch_prepare_status,
            pitch_prepare_message: pitch.pitch_prepare_message,
            active_pitch_render_path: pitch.active_pitch_render_path,
            last_pitch_prepare_reason: pitch.last_pitch_prepare_reason,
            last_pitch_proxy_error: pitch.last_pitch_proxy_error,
            last_missing_proxy_key: pitch.last_missing_proxy_key,
            last_missing_proxy_block_index: pitch.last_missing_proxy_block_index,
        };
        let pitch_summary = Self::prerender_pitch_summary().unwrap_or(pitch_summary);

        let current_sources: Vec<_> = snapshot
            .source_states
            .iter()
            .filter(|source| {
                state
                    .current_song_source_ids
                    .contains(&normalize_source_id(&source.source_id))
            })
            .collect();

        let total = current_sources.len();
        let mut ready_count = 0usize;
        let mut loading_count = 0usize;
        let mut failed_count = 0usize;
        let mut progress_sum: f64 = 0.0;
        for source in &current_sources {
            match source.status.as_str() {
                "ready" | "cache_ready" => {
                    ready_count += 1;
                    progress_sum += 100.0;
                }
                "failed" | "cancelled" => {
                    failed_count += 1;
                    report_failed_source(&source.source_id, &source.error_message);
                    progress_sum += 100.0;
                }
                _ => {
                    loading_count += 1;
                    progress_sum += source.progress_percent.clamp(0, 100) as f64;
                }
            }
        }
        let sources_ready = total == 0 || (ready_count + failed_count) >= total;
        let progress_percent = if total == 0 {
            100.0
        } else {
            progress_sum / total as f64
        };
        let source_summary = SourceReadinessSummary {
            sources_ready,
            sources_total: total,
            sources_ready_count: ready_count,
            sources_loading_count: loading_count,
            sources_failed_count: failed_count,
            sources_progress_percent: progress_percent,
            cache_ram_used_mb: snapshot.source_cache.ram_bytes_used / (1024 * 1024),
            cache_disk_used_mb: snapshot.source_cache.disk_bytes_used / (1024 * 1024),
        };

        (pitch_summary, source_summary)
    }

    pub fn replace_song_buffers(
        &self,
        song_dir: &Path,
        song: &Song,
        reason: &str,
    ) -> Result<(), DesktopError> {
        self.session_rebuild_count.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut r) = self.last_session_rebuild_reason.lock() {
            *r = reason.to_owned();
        }
        let song_dir = song_dir.to_path_buf();
        let song = song.clone();
        self.with_engine_state("sync_song", None, |engine, state| {
            state.song_dir = Some(song_dir);
            force_load_song(engine, state, &song)?;
            state.song_duration_seconds = Some(song.duration_seconds);
            state.last_sync = Some(AudioOperationSummary {
                reason: Some("load_session".into()),
                elapsed_ms: 0.0,
                scheduled_clips: song.clips.len(),
                active_sinks: song.tracks.len(),
                opened_files: 0,
            });
            Ok(())
        })?;
        self.sync_song_loops(&song);
        Ok(())
    }

    /// One pass of the meter thread: a single engine snapshot read under the
    /// state lock, turned into the meter levels, the idle-suspension decision
    /// (only ever acts in the background, i.e. on Android), the "Resume"
    /// prompt after a long idle spell (every platform; `away` = not on
    /// screen) and, when `watchdog` is given, the device watchdog's verdict.
    fn meter_tick(
        &self,
        watchdog: Option<&mut Option<bool>>,
        idle_policy: &mut IdleSuspendPolicy,
        backgrounded: bool,
        wake_policy: &mut WakePromptPolicy,
        away: bool,
    ) -> MeterTick {
        // try_lock so the meter thread never blocks command dispatch: if a
        // command holds the lock this tick is simply skipped.
        let Ok(mut state) = self.state.try_lock() else {
            return MeterTick::default();
        };
        if ensure_engine(&mut state).is_err() {
            return MeterTick::default();
        }
        let Some(engine) = state.engine.take() else {
            return MeterTick::default();
        };
        let mut tick = MeterTick::default();
        // The light read: this runs every 33 ms while playing, and a full
        // snapshot carries every source's state (it grows with the session
        // and takes the preparation workers' locks). Nothing below reads it.
        if let Ok(snapshot) = engine.get_meter_snapshot() {
            if let Some(previously_fallback) = watchdog {
                tick.device_status = self.device_watchdog_apply(
                    &mut state,
                    &engine,
                    &snapshot.device,
                    previously_fallback,
                );
            }
            let playing = matches!(snapshot.playback_state, PlaybackState::Playing);
            let suspended = snapshot.device.output_suspended;
            // A vamp between songs is the transport paused on purpose with the
            // click still going: not idle.
            let idle = !playing
                && !snapshot.transport_pending_start
                && !snapshot.pad.enabled
                && !snapshot.loops.wants_audio
                && !snapshot.loops.one_shot_wants_audio
                && !snapshot.pitch.mixer_song_gap_vamp_active;
            tick.idle_wake = wake_policy.step(SystemTime::now(), away, idle);
            let request = match idle_policy.step(Instant::now(), backgrounded, idle, suspended) {
                SuspendAction::None => None,
                SuspendAction::Suspend => Some(true),
                SuspendAction::Resume => Some(false),
            };
            if let Some(suspend) = request {
                if let Err(error) =
                    engine.send_command(&EngineCommand::SetOutputSuspended { suspended: suspend })
                {
                    eprintln!("[libretracks-audio] output suspend={suspend} failed: {error}");
                }
            }
            let tracks: Vec<AudioMeterLevel> = snapshot
                .track_meters
                .into_iter()
                .map(|meter| AudioMeterLevel {
                    track_id: meter.track_id,
                    left_peak: meter.left_peak,
                    right_peak: meter.right_peak,
                })
                .collect();
            let regions: Vec<RegionMeterLevel> = snapshot
                .region_meters
                .into_iter()
                .map(|meter| {
                    // An engine without per-channel region meters leaves both
                    // at zero: show its mono peak on both sides.
                    let stereo = meter.left_peak > 0.0 || meter.right_peak > 0.0;
                    RegionMeterLevel {
                        region_id: meter.region_id,
                        peak: meter.peak,
                        left_peak: if stereo { meter.left_peak } else { meter.peak },
                        right_peak: if stereo { meter.right_peak } else { meter.peak },
                    }
                })
                .collect();
            tick.frame = Some(MeterFrame {
                tracks,
                regions,
                rhythm: crate::rhythm::meters::rhythm_meter_payload(&snapshot.loops),
                rhythm_active: crate::rhythm::meters::wants_fast_poll(&snapshot.loops),
                playing,
                suspended,
            });
        }
        state.engine = Some(engine);
        tick
    }

    /// Whether the app came back from a long idle suspension since the last
    /// call. Clears the flag: the prompt shows once per wake.
    pub fn take_idle_wake_pending(&self) -> bool {
        self.idle_wake_pending.swap(false, Ordering::Relaxed)
    }

    /// The WebView's visibility (desktop, iOS). Ignored on Android.
    pub fn set_app_hidden(&self, hidden: bool) {
        self.app_hidden.store(hidden, Ordering::Relaxed);
    }

    /// Close and reopen the configured output device, so audio comes back the
    /// way a restart of the app brings it back. The "Resume" button after a
    /// long idle suspension sends it.
    pub fn reopen_output_device(&self) -> Result<(), DesktopError> {
        self.with_engine_state("reopen_output_device", None, |engine, _state| {
            engine.send_command(&EngineCommand::ReopenOutputDevice)?;
            Ok(())
        })
    }

    /// Show the ASIO driver's settings window, then list the devices again:
    /// what the user switches on there decides which outputs exist. The device
    /// is closed meanwhile, because a driver in use can refuse the second
    /// load or show its own hardware as busy. Blocks until the window closes,
    /// without holding the state lock.
    pub fn open_driver_panel(
        &self,
        device_name: &str,
    ) -> Result<AudioOutputDevicesResponse, DesktopError> {
        self.with_engine_state("release_output_device", None, |engine, _state| {
            engine.send_command(&EngineCommand::ReleaseOutputDevice)?;
            Ok(())
        })?;
        let shown = crate::infra::audio_driver_probe::show_control_panel(device_name);
        // Before reopening, so the channel probe also finds the driver free.
        let devices = self.list_devices(true);
        // Always, whatever failed above: otherwise the app stays silent.
        let reopened = self.reopen_output_device();
        shown.map_err(DesktopError::AudioCommand)?;
        reopened?;
        devices
    }

    pub fn current_output_meter_level(
        &self,
    ) -> Result<AudioOutputMeterLevel, DesktopError> {
        let mut state = match self.state.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err(DesktopError::AudioCommand(
                    "output meters: state locked".into(),
                ))
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(DesktopError::AudioCommand(
                    "audio v2 state lock poisoned".into(),
                ))
            }
        };
        let snapshot = ensure_engine(&mut state)?
            .get_snapshot()
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        Ok(AudioOutputMeterLevel {
            left_peak: snapshot.meters.left_peak,
            right_peak: snapshot.meters.right_peak,
        })
    }

    /// E2E-only: capture the most recent final stereo output for spectral
    /// analysis. Release builds without the E2E capture flag return an error.
    pub fn capture_output_samples(
        &self,
    ) -> Result<AudioOutputCapture, DesktopError> {
        let mut state = match self.state.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err(DesktopError::AudioCommand(
                    "output capture: state locked".into(),
                ))
            }
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(DesktopError::AudioCommand(
                    "audio v2 state lock poisoned".into(),
                ))
            }
        };
        let capture = ensure_engine(&mut state)?
            .capture_output_samples()
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        Ok(AudioOutputCapture {
            sample_rate: capture.sample_rate,
            left: capture.left,
            right: capture.right,
        })
    }

    /// Device watchdog (runs ~2×/s on the meter thread). The C++ stall monitor
    /// detects a dead output stream (typical after system suspend / endpoint
    /// power-down: pressing Play "does nothing" because the transport clock is
    /// advanced from the audio callback) and switches the engine to its
    /// internal fallback clock. This tick notices `device.fallback_active` in
    /// the snapshot and (a) retries the configured device every couple of
    /// seconds, (b) reports status flips so the UI can show/hide the
    /// "no audio output" badge. The user never has to touch "Refresh devices".
    fn device_watchdog_apply(
        &self,
        state: &mut ControllerState,
        engine: &Engine,
        device: &DeviceInfo,
        previously_fallback: &mut Option<bool>,
    ) -> Option<AudioDeviceStatusEvent> {
        const RECOVERY_RETRY_INTERVAL: Duration = Duration::from_secs(2);
        let mut event = None;
        let fallback = device.fallback_active;
        if *previously_fallback != Some(fallback) {
            *previously_fallback = Some(fallback);
            if fallback {
                eprintln!(
                    "[libretracks-audio] output device lost ({}); engine running on                      internal fallback clock, retrying every {}s",
                    device.last_error,
                    RECOVERY_RETRY_INTERVAL.as_secs(),
                );
            } else {
                eprintln!(
                    "[libretracks-audio] output device active: \"{}\" ({})",
                    device.device_name, device.backend,
                );
            }
            event = Some(AudioDeviceStatusEvent {
                fallback_active: fallback,
                device_name: device.device_name.clone(),
                last_error: device.last_error.clone(),
            });
        }
        if fallback {
            let due = state
                .last_device_recovery_attempt
                .map_or(true, |last| last.elapsed() >= RECOVERY_RETRY_INTERVAL);
            if due {
                let rate_before = engine_sample_rate(engine);
                if let Err(error) = engine.send_command(&EngineCommand::RecoverOutputDevice) {
                    if audio_debug_logging_enabled() {
                        eprintln!("[libretracks-audio] device recovery attempt failed: {error}");
                    }
                }
                forget_session_after_rate_change(state, rate_before, engine_sample_rate(engine));
                // Stamp AFTER the attempt: a slow failing open (seconds on
                // DirectSound) must not make the next tick immediately due
                // and starve the state lock.
                state.last_device_recovery_attempt = Some(Instant::now());
            }
        } else {
            state.last_device_recovery_attempt = None;
        }
        event
    }

    /// True once a session has been loaded into the engine (signature set).
    /// Used to decide whether a structural edit can use the incremental upsert
    /// (mutates the existing session) or needs a full initial load first.
    pub fn has_loaded_session(&self) -> bool {
        self.state
            .lock()
            .map(|s| s.loaded_session_signature.is_some())
            .unwrap_or(false)
    }

    /// Start decoding the given audio files to cache (+ same-pass waveform
    /// peaks) immediately, WITHOUT a session — Ableton-style: the moment a file
    /// is imported to the library (or dragged in), preparation begins, so by the
    /// time it reaches the timeline the cache + waveform already exist. Paths are
    /// normalized to the engine source-id form. No-op for files already prepared.
    pub fn prepare_sources(&self, resolved_paths: &[String]) -> Result<(), DesktopError> {
        if resolved_paths.is_empty() {
            return Ok(());
        }
        let sources: Vec<SourceRef> = resolved_paths
            .iter()
            .map(|p| {
                let id = normalize_engine_audio_path(p);
                SourceRef {
                    id: id.clone(),
                    file_path: id,
                }
            })
            .collect();
        self.with_engine_state("prepare_sources", None, |engine, _state| {
            engine.send_command(&EngineCommand::PrepareSources { sources })?;
            Ok(())
        })
    }

    /// True if the engine has this source registered (decoding in progress OR
    /// done) — i.e. its streaming decode will produce the waveform peaks, so the
    /// UI must NOT enqueue a redundant full re-decode for it.
    pub fn source_is_known(&self, source_id: &str) -> bool {
        // The engine knows sources by their normalized path (verbatim \\?\
        // prefix stripped, forward slashes) — see song_with_resolved_audio_paths.
        // The waveform lookup passes the raw resolved path which may still carry
        // the prefix, so normalize before comparing or it never matches.
        let needle = normalize_engine_audio_path(source_id);
        let mut state = match self.state.lock() {
            Ok(s) => s,
            Err(_) => return false,
        };
        let Some(engine) = state.engine.as_mut() else {
            return false;
        };
        match engine.get_snapshot() {
            Ok(snap) => snap
                .source_states
                .iter()
                .any(|s| normalize_engine_audio_path(&s.source_id) == needle),
            Err(_) => false,
        }
    }

    /// Whether the engine will ever hand us same-pass waveform peaks for this
    /// source. False for a source streamed in place (a WAV already at the
    /// device rate), which never decodes and so never produces peaks — waiting
    /// on those is pure delay before the inevitable full decode.
    ///
    /// Returns false when the source is unknown, which is also the safe answer:
    /// the caller falls through to generating the waveform itself.
    pub fn source_will_publish_peaks(&self, source_id: &str) -> bool {
        let needle = normalize_engine_audio_path(source_id);
        let mut state = match self.state.lock() {
            Ok(s) => s,
            Err(_) => return false,
        };
        let Some(engine) = state.engine.as_mut() else {
            return false;
        };
        match engine.get_snapshot() {
            Ok(snap) => snap
                .source_states
                .iter()
                .find(|s| normalize_engine_audio_path(&s.source_id) == needle)
                .map(|s| s.will_publish_peaks)
                .unwrap_or(false),
            Err(_) => false,
        }
    }

    /// Waveform peaks for an already-loaded source, computed in the same pass
    /// as the streaming decode (no re-decode). Returns None if the source isn't
    /// loaded yet. Lets the import flow write the waveform cache from the audio
    /// decode we already did, so the cosmetic waveform worker never re-decodes
    /// the file — the second decode was the residual import-time CPU contention.
    pub fn source_peaks(
        &self,
        source_id: &str,
        resolution_frames: usize,
    ) -> Option<lt_audio_engine_v2::SourcePeaks> {
        // Normalize to the engine's source-id form (see source_is_known).
        let source_id = normalize_engine_audio_path(source_id);
        let mut state = self.state.lock().ok()?;
        let engine = state.engine.as_mut()?;
        engine.source_peaks(&source_id, resolution_frames).ok()
    }

    /// Exact display-sized peaks for a visible source interval. This only
    /// takes the audio-controller mutex; callers do not need (and must not
    /// take) the project session lock while the PCM cache is read.
    pub fn source_peaks_window(
        &self,
        waveform_key: &str,
        start_seconds: f64,
        end_seconds: f64,
        bucket_count: usize,
    ) -> Option<lt_audio_engine_v2::SourcePeaksWindow> {
        if !start_seconds.is_finite()
            || !end_seconds.is_finite()
            || start_seconds < 0.0
            || end_seconds <= start_seconds
            || bucket_count == 0
        {
            return None;
        }

        let mut state = self.state.lock().ok()?;
        let source_path =
            crate::state::resolve_audio_file_path(state.song_dir.as_ref()?, waveform_key);
        let source_id = normalize_engine_audio_path(&source_path.to_string_lossy());
        let engine = state.engine.as_mut()?;
        let sample_rate = engine.get_snapshot().ok()?.device.sample_rate;
        if sample_rate <= 0 {
            return None;
        }
        let rate = f64::from(sample_rate);
        let start_frame = (start_seconds * rate).floor().max(0.0) as i64;
        let end_frame = (end_seconds * rate).ceil().max(0.0) as i64;
        engine
            .source_peaks_window(&source_id, start_frame, end_frame, bucket_count)
            .ok()
    }

    pub fn prepare_song_buffers_async(&self, song_dir: PathBuf, _song: Song) {
        // Source preparation is owned by the C++ engine after LoadSession.
        // Avoid issuing a second LoadSession immediately before Play; replacing
        // the native preparation queue while decode workers are active can race
        // with worker completion callbacks.
        if let Ok(mut state) = self.state.lock() {
            state.song_dir = Some(song_dir);
            state.command_count += 1;
            state.last_command = Some(AudioCommandTrace {
                kind: "prepare_sources".into(),
                reason: Some("engine_v2_owned".into()),
            });
        }
    }

    fn with_engine_state(
        &self,
        kind: &str,
        reason: Option<PlaybackStartReason>,
        f: impl FnOnce(&Engine, &mut ControllerState) -> Result<(), DesktopError>,
    ) -> Result<(), DesktopError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| DesktopError::AudioCommand("audio v2 state lock poisoned".into()))?;
        state.command_count += 1;
        state.last_command = Some(AudioCommandTrace {
            kind: kind.into(),
            reason: reason.map(playback_reason_label).map(str::to_string),
        });
        if state.engine.is_none() {
            let engine =
                Engine::new().map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
            engine
                .initialize()
                .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
            state.engine = Some(engine);
        }
        let engine = state
            .engine
            .take()
            .expect("engine should be initialized before command dispatch");
        let should_service_control = !matches!(
            kind,
            "play"
                | "seek"
                | "stop"
                | "update_live_track_mix"
                | "set_track_transpose_enabled_realtime"
                | "set_region_transpose"
                | "set_metronome_enabled_realtime"
                | "set_metronome_volume_realtime"
                | "set_voice_guide_volume_realtime"
                | "set_pad_volume_realtime"
        );
        if should_service_control {
            engine.service_control_thread();
        }
        let result = f(&engine, &mut state);
        state.engine = Some(engine);
        if let Err(ref error) = result {
            if audio_debug_logging_enabled() {
                eprintln!("[engine] with_engine_state kind={kind} failed: {error}");
            }
        }
        result
    }
}

impl Default for AudioController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AudioController {
    fn drop(&mut self) {
        self.meter_thread_stop.store(true, Ordering::Relaxed);
        if let Ok(mut handle) = self.meter_thread.lock() {
            if let Some(handle) = handle.take() {
                let _ = handle.join();
            }
        }
        if let Ok(mut trigger) = self.rhythm_trigger.lock() {
            *trigger = None;
        }
        if let Ok(mut state) = self.state.lock() {
            if let Some(engine) = state.engine.as_ref() {
                let _ = engine.shutdown();
            }
            state.engine = None;
        }
    }
}

#[tauri::command]
pub fn get_audio_output_devices(
    state: State<'_, crate::state::DesktopState>,
    // The Settings "Refresh audio devices" button sends force=true to re-scan
    // the active backend and reopen the device (brief dropout) so hot
    // (un)plugged devices show up. Defaults to false — the automatic fetch on
    // Settings open takes the cheap, dropout-free path.
    force: Option<bool>,
) -> Result<AudioOutputDevicesResponse, String> {
    // Enumerate through the LIVE audio engine (the one playback uses), reusing
    // it instead of spinning up a throwaway. The old code reused EngineV2State,
    // which the normal app flow never populates, so it ALWAYS fell back to
    // creating a throwaway Engine + a full ~multi-second open_device on every
    // Settings open — dozens of redundant device opens that froze playback on
    // slow DirectSound stacks (and on the process-global DirectSound primary
    // buffer, the throwaway's scan tore down the live stream). AudioController::
    // list_devices reuses the live engine and never touches a second JUCE
    // device manager.
    state
        .audio
        .list_devices(force.unwrap_or(false))
        .map_err(|error| {
            eprintln!("[audio] get_audio_output_devices FAILED: {error}");
            // Also to errors.log: a failure here leaves Settings with only
            // "System Default", and stderr is not visible in release builds.
            crate::infra::error_log::log_command_err("get_audio_output_devices", error)
        })
}

/// ASIO drivers hidden because they crashed the probe child process (see
/// `infra::audio_driver_probe`). Settings > Audio lists them.
#[tauri::command]
pub fn get_blocked_audio_drivers() -> Vec<crate::infra::audio_driver_probe::BlockedAudioDriver> {
    crate::infra::audio_driver_probe::blocked_drivers()
}

/// Take a driver off that list. The frontend then asks for a forced device
/// scan, which probes it again in the child (a crash just blocks it again).
#[tauri::command]
pub fn unblock_audio_driver(backend: String, device_name: String) -> Result<bool, String> {
    crate::infra::audio_driver_probe::unblock_driver(&backend, &device_name)
        .map_err(|error| crate::infra::error_log::log_command_err("unblock_audio_driver", error))
}

/// Settings > Audio > "Open driver panel" (ASIO). Returns the device list read
/// after the user closed the driver's window.
#[tauri::command(async)]
pub fn open_audio_driver_panel(
    state: State<'_, crate::state::DesktopState>,
    device_name: String,
) -> Result<AudioOutputDevicesResponse, String> {
    state
        .audio
        .open_driver_panel(&device_name)
        .map_err(|error| crate::infra::error_log::log_command_err("open_audio_driver_panel", error))
}

pub fn audio_debug_logging_enabled() -> bool {
    std::env::var("LIBRETRACKS_AUDIO_DEBUG")
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(false)
}

pub fn jump_debug_logging_enabled() -> bool {
    audio_debug_logging_enabled()
        || std::env::var("LIBRETRACKS_JUMP_DEBUG")
            .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
            .unwrap_or(false)
}

fn ensure_engine(state: &mut ControllerState) -> Result<&Engine, DesktopError> {
    if state.engine.is_none() {
        let engine =
            Engine::new().map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        engine
            .initialize()
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        state.engine = Some(engine);
    }
    Ok(state.engine.as_ref().expect("engine should be initialized"))
}

fn engine_sample_rate(engine: &Engine) -> i32 {
    engine
        .get_snapshot()
        .map(|snapshot| snapshot.device.sample_rate)
        .unwrap_or(0)
}

/// After the device's sample rate changed, the engine re-bakes its timeline
/// from the JSON of the last `LoadSession`, so everything sent since by
/// `UpsertSongTracks` (a song or tracks added, clips moved) is gone from it:
/// a song added before switching devices played silence until a restart.
/// Forgetting the loaded session makes the next play/seek/edit send the whole
/// song again (see `ensure_song_loaded`); `DesktopSession` reloads it at once.
fn forget_session_after_rate_change(state: &mut ControllerState, before: i32, after: i32) {
    if before > 0 && after > 0 && before != after {
        state.loaded_session_signature = None;
    }
}

fn ensure_song_loaded(
    engine: &Engine,
    state: &mut ControllerState,
    song: &Song,
) -> Result<(), DesktopError> {
    let resolved = song_with_resolved_audio_paths(state.song_dir.as_deref(), song);
    let signature = session_signature(&resolved);
    if state.loaded_session_signature.as_deref() == Some(signature.as_str()) {
        return Ok(());
    }
    load_resolved_song(engine, state, &resolved, signature)
}

fn force_load_song(
    engine: &Engine,
    state: &mut ControllerState,
    song: &Song,
) -> Result<(), DesktopError> {
    let resolved = song_with_resolved_audio_paths(state.song_dir.as_deref(), song);
    let signature = session_signature(&resolved);
    load_resolved_song(engine, state, &resolved, signature)
}

/// Normalize a resolved audio path for comparison against the engine's
/// source ids (the engine stores forward-slash paths).
fn normalize_source_id(path: &str) -> String {
    path.trim().replace('\\', "/")
}

/// Sources the "Preparing audio…" readiness summary counts. Expects a song whose
/// clip paths are already resolved (same ids the engine registers).
fn current_song_source_ids(resolved: &Song) -> HashSet<String> {
    resolved
        .clips
        .iter()
        .map(|clip| normalize_source_id(&clip.file_path))
        .filter(|path| !path.is_empty())
        .collect()
}

/// Rol de la pista para el motor: «Guide» si es la guía de la secuencia (ver
/// `libretracks_core::guide_track`), vacío (Normal) en otro caso.
fn engine_track_role(track: &libretracks_core::Track) -> String {
    if libretracks_core::guide_track::is_guide_track(track) {
        "Guide".to_string()
    } else {
        String::new()
    }
}

/// La carga completa lee el rol de cada pista de la clave `role` del JSON de
/// la sesión, que el modelo no guarda: se deduce al cargar, igual que en
/// `UpsertSongTracks`.
fn mark_track_roles_in_session_json(project_value: &mut serde_json::Value, song: &Song) {
    let Some(tracks) = project_value
        .get_mut("tracks")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for (value, track) in tracks.iter_mut().zip(&song.tracks) {
        let role = engine_track_role(track);
        if let (false, Some(object)) = (role.is_empty(), value.as_object_mut()) {
            object.insert("role".to_string(), serde_json::Value::String(role));
        }
    }
}

fn load_resolved_song(
    engine: &Engine,
    state: &mut ControllerState,
    song: &Song,
    signature: String,
) -> Result<(), DesktopError> {
    // Every load path (full or forced) must refresh the set the "Preparing
    // audio…" summary filters by, or new sources are invisible to it.
    state.current_song_source_ids = current_song_source_ids(song);
    let mut runtime_song = song_with_warped_timeline(song);
    let (prerendered, missing_prerenders) = pitch_prerender::substitute(
        song,
        &mut runtime_song,
        engine_frame_rate(engine) as u32,
        &mut state.prerender_sent,
    );
    state.prerender_signature = prerender_signature(&runtime_song, &prerendered);
    let mut project_value = serde_json::to_value(&runtime_song)
        .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
    pitch_prerender::mark_prerendered_in_session_json(&mut project_value, &prerendered);
    mark_track_roles_in_session_json(&mut project_value, &runtime_song);
    mark_warp_segments_in_session_json(&mut project_value, song);
    mark_crossfade_in_session_json(&mut project_value, &runtime_song);
    let project_json = project_value.to_string();
    if audio_debug_logging_enabled() {
        eprintln!(
            "[engine] load_resolved_song: id={} bpm={} duration={:.3}s tracks={} regions={} clips={} markers={{tempo:{}, section:{}, time_sig:{}}} json_bytes={}",
            runtime_song.id,
            runtime_song.bpm,
            runtime_song.duration_seconds,
            runtime_song.tracks.len(),
            runtime_song.regions.len(),
            runtime_song.clips.len(),
            runtime_song.tempo_markers.len(),
            runtime_song.section_markers.len(),
            runtime_song.time_signature_markers.len(),
            project_json.len(),
        );
    }
    engine
        .send_command(&EngineCommand::LoadSession { project_json })
        .map_err(|error| {
            // Load failures are surfaced to the user as a status banner
            // anyway; the verbose line goes only under the debug flag so
            // normal runs stay quiet.
            if audio_debug_logging_enabled() {
                eprintln!("[engine] load_resolved_song FAILED: {error}");
            }
            DesktopError::AudioCommand(error.to_string())
        })?;
    send_song_master_eqs(engine, song)?;
    state.loaded_session_signature = Some(signature);
    queue_prerenders(song, missing_prerenders);
    Ok(())
}

/// Qué clips van con audio preparado y desde qué fichero. Si cambia, el motor
/// necesita la sesión otra vez.
fn prerender_signature(runtime_song: &Song, prerendered: &HashSet<String>) -> String {
    let mut entries: Vec<String> = runtime_song
        .clips
        .iter()
        .filter(|clip| prerendered.contains(&clip.id))
        .map(|clip| format!("{}={}@{}", clip.id, clip.file_path, clip.source_start_seconds))
        .collect();
    entries.sort();
    entries.join("|")
}

/// Encola en segundo plano el audio preparado que le falta a la sesión que
/// se acaba de enviar al motor (nada con el ajuste apagado).
fn queue_prerenders(resolved_song: &Song, missing: Vec<pitch_prerender::ClipBake>) {
    if pitch_prerender::is_enabled() {
        pitch_prerender::worker().sync(resolved_song, missing);
    }
}

/// The session as the engine plays it: audio paths resolved against the song
/// folder and the timeline remapped for warp/varispeed. This is exactly what
/// `load_resolved_song` serialises for `LoadSession`, and the offline render
/// takes the same payload so an export sounds like playback. Returns the JSON
/// and the runtime song it was made from (its region bounds are the ones the
/// engine uses, which a varispeed transpose moves).
pub(crate) fn runtime_session_json(
    song_dir: &Path,
    song: &Song,
) -> Result<(String, Song), DesktopError> {
    let resolved = song_with_resolved_audio_paths(Some(song_dir), song);
    let runtime_song = song_with_warped_timeline(&resolved);
    // Paso 07 (D12): el render offline necesita lo mismo que el motor en vivo
    // (ventanas de crossfade y dueño de cada clip) para sonar igual.
    let mut value = serde_json::to_value(&runtime_song)
        .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
    mark_crossfade_in_session_json(&mut value, &runtime_song);
    Ok((value.to_string(), runtime_song))
}

/// The click as configured in Settings, for the offline render.
pub(crate) fn metronome_render_config(
    settings: &AppSettings,
) -> lt_audio_engine_v2::RenderMetronome {
    lt_audio_engine_v2::RenderMetronome {
        volume: metronome_engine_volume(settings.metronome_volume),
        accent_enabled: settings.metronome_accent_enabled,
        accent_preset: settings.metronome_accent_preset,
        beat_preset: settings.metronome_beat_preset,
        accent_pitch: settings.metronome_accent_pitch,
        beat_pitch: settings.metronome_beat_pitch,
        subdivision: settings.metronome_subdivision,
        subdivision_preset: settings.metronome_subdivision_preset,
        subdivision_pitch: settings.metronome_subdivision_pitch,
        subdivision_gain: settings.metronome_subdivision_gain,
        compound_accents: settings.metronome_compound_accents,
    }
}

fn song_with_resolved_audio_paths(song_dir: Option<&Path>, song: &Song) -> Song {
    let Some(song_dir) = song_dir else {
        return song.clone();
    };
    let mut resolved = song.clone();
    for clip in &mut resolved.clips {
        // Un `content://` de Android se traduce ANTES de normalizar nada: es la
        // ruta que el motor va a abrir, y si llega el URI tal cual (o pegado a
        // la carpeta de la sesión, que es lo que hacía el `join` de abajo) el
        // motor no la abre y la pista suena en silencio.
        if crate::platform::content_uri::is_content_uri(&clip.file_path) {
            clip.file_path = crate::state::resolve_audio_file_path(song_dir, &clip.file_path)
                .to_string_lossy()
                .into_owned();
            continue;
        }
        let normalized_clip_path = normalize_engine_audio_path(&clip.file_path);
        let raw_path = normalized_clip_path.trim();
        if raw_path.is_empty() {
            continue;
        }
        let path = Path::new(raw_path);
        if path.is_relative() {
            clip.file_path = song_dir.join(path).to_string_lossy().replace('\\', "/");
        } else {
            clip.file_path = raw_path.replace('\\', "/");
        }
    }
    resolved
}

/// EQ que lleva una pista en `TrackUpsert` (plan track-eq): solo pistas de
/// audio, recortado con la misma función que los comandos. El motor lo lee
/// tolerante y el upsert manda sobre el valor en vivo, así que deshacer y
/// rehacer devuelven el EQ también al motor.
/// El EQ de máster de cada canción al motor (plan track-eq-2, E10). Tras
/// cada envío de regiones, de pistas o de la sesión: la tabla de EQ del motor
/// guarda el valor en vivo y deshacer/rehacer tiene que pisarlo.
pub(crate) fn send_song_master_eqs(
    engine: &Engine,
    song: &Song,
) -> Result<(), DesktopError> {
    for region in &song.regions {
        engine
            .send_command(&EngineCommand::SetSongMasterEq {
                region_id: region.id.clone(),
                eq: region
                    .master
                    .eq
                    .as_ref()
                    .and_then(|eq| serde_json::to_value(eq.sanitized()).ok()),
            })
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
    }
    Ok(())
}

pub(crate) fn track_eq_for_engine(track: &libretracks_core::Track) -> Option<serde_json::Value> {
    // Audio y carpetas (plan track-eq-2, E9).
    if !libretracks_core::track_eq::track_kind_takes_eq(track.kind) {
        return None;
    }
    track
        .eq
        .as_ref()
        .and_then(|eq| serde_json::to_value(eq.sanitized()).ok())
}

/// Tracks a `CmdUpsertSongTracks` carries. MIDI and video tracks produce no
/// audio and the engine has no concept of them, so they never cross the FFI:
/// MIDI is sent from the Rust transport tick and video by the video runtime.
fn upsert_engine_tracks(song: &Song) -> impl Iterator<Item = &libretracks_core::Track> {
    song.tracks
        .iter()
        .filter(|track| track.kind.reaches_audio_engine())
}

/// Drop what the audio engine must never see: video tracks and their clips.
/// A video track reaching `LoadSession` would become an empty audio track, and
/// its `solo` (which on a video track means "only this picture") would mute
/// every audio track. Kept separate from MIDI, which has always travelled as an
/// empty audio track in the `LoadSession` payload.
fn strip_video_for_engine(song: &mut Song) {
    song.tracks.retain(|track| track.kind != TrackKind::Video);
    song.video_clips.clear();
}

fn song_with_warped_timeline(song: &Song) -> Song {
    let source_song = song.clone();
    let mut runtime = song.clone();
    strip_video_for_engine(&mut runtime);
    let track_transpose_enabled: HashMap<&str, bool> = source_song
        .tracks
        .iter()
        .map(|track| (track.id.as_str(), track.transpose_enabled))
        .collect();

    for clip in &mut runtime.clips {
        let source_start_seconds = clip.timeline_start_seconds;
        let transpose_enabled = track_transpose_enabled
            .get(clip.track_id.as_str())
            .copied()
            .unwrap_or(true);
        clip.timeline_start_seconds = warp_timeline_seconds_at(&source_song, source_start_seconds);
        clip.duration_seconds = audible_clip_duration_seconds(
            &source_song,
            source_start_seconds,
            clip.duration_seconds,
            transpose_enabled,
        );
    }

    for region in &mut runtime.regions {
        let source_start_seconds = region.start_seconds;
        let source_end_seconds = region.end_seconds;
        region.start_seconds = warp_timeline_seconds_at(&source_song, source_start_seconds);
        region.end_seconds = warp_timeline_seconds_at(&source_song, source_end_seconds)
            .max(region.start_seconds + 0.001);
    }

    for marker in &mut runtime.section_markers {
        marker.start_seconds = warp_timeline_seconds_at(&source_song, marker.start_seconds);
    }
    for marker in &mut runtime.tempo_markers {
        let source_start_seconds = marker.start_seconds;
        marker.start_seconds = warp_timeline_seconds_at(&source_song, marker.start_seconds);
        if let Some(scale) = varispeed_scale_at_source_second(&source_song, source_start_seconds) {
            marker.bpm *= scale;
        }
    }
    for marker in &mut runtime.time_signature_markers {
        marker.start_seconds = warp_timeline_seconds_at(&source_song, marker.start_seconds);
    }

    let max_clip_end = runtime
        .clips
        .iter()
        .map(|clip| clip.timeline_start_seconds + clip.duration_seconds)
        .fold(
            warp_timeline_seconds_at(&source_song, source_song.duration_seconds),
            f64::max,
        );
    runtime.duration_seconds = max_clip_end.max(1.0);
    add_varispeed_tempo_boundaries(&source_song, &mut runtime);
    runtime
}

fn semitones_to_pitch_scale(semitones: i32) -> f64 {
    let scale = 2.0_f64.powf(semitones as f64 / 12.0);
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn varispeed_scale_at_source_second(song: &Song, source_seconds: f64) -> Option<f64> {
    song.regions.iter().find_map(|region| {
        if region.warp_enabled
            || region.transpose_semitones == 0
            || source_seconds < region.start_seconds
            || source_seconds >= region.end_seconds
        {
            return None;
        }
        Some(semitones_to_pitch_scale(region.transpose_semitones))
    })
}

fn add_varispeed_tempo_boundaries(source_song: &Song, runtime: &mut Song) {
    let mut synthetic_markers = Vec::new();
    for region in &source_song.regions {
        if region.warp_enabled || region.transpose_semitones == 0 {
            continue;
        }
        let scale = semitones_to_pitch_scale(region.transpose_semitones);
        if (scale - 1.0).abs() < f64::EPSILON {
            continue;
        }
        let view_start = warp_timeline_seconds_at(source_song, region.start_seconds);
        let view_end = warp_timeline_seconds_at(source_song, region.end_seconds).max(view_start);
        // Same as `timeline_math::add_varispeed_tempo_boundaries`: a
        // boundary inside a ramp carries it on.
        let in_ramp =
            |at: f64| libretracks_core::tempo_ramp::tempo_span_at(source_song, at).is_ramp();
        synthetic_markers.push(TempoMarker {
            id: format!("{}_varispeed_start", region.id),
            start_seconds: view_start,
            bpm: effective_bpm_at(source_song, region.start_seconds) * scale,
            ramp: in_ramp(region.start_seconds),
            source_bpm: None,
        });
        synthetic_markers.push(TempoMarker {
            id: format!("{}_varispeed_end", region.id),
            start_seconds: view_end,
            bpm: effective_bpm_at(source_song, region.end_seconds),
            ramp: in_ramp(region.end_seconds),
            source_bpm: None,
        });
    }
    runtime.tempo_markers.extend(synthetic_markers);
    runtime.tempo_markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

fn normalize_engine_audio_path(path: &str) -> String {
    let mut normalized = path
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .replace('\\', "/");
    while normalized.starts_with('?') {
        normalized.remove(0);
    }
    for prefix in ["//?/", "/?/", "file:///"] {
        if let Some(stripped) = normalized.strip_prefix(prefix) {
            normalized = stripped.to_string();
            break;
        }
    }
    normalized
}

fn parse_engine_time_signature(signature: &str) -> Result<(i32, i32), DesktopError> {
    let (beats_per_bar, beat_unit) = signature
        .split_once('/')
        .ok_or_else(|| DesktopError::AudioCommand("time signature is invalid".into()))?;
    let beats_per_bar = beats_per_bar
        .parse::<i32>()
        .map_err(|_| DesktopError::AudioCommand("time signature is invalid".into()))?;
    let beat_unit = beat_unit
        .parse::<i32>()
        .map_err(|_| DesktopError::AudioCommand("time signature is invalid".into()))?;
    if beats_per_bar <= 0 || beat_unit <= 0 {
        return Err(DesktopError::AudioCommand(
            "time signature is invalid".into(),
        ));
    }
    Ok((beats_per_bar, beat_unit))
}

fn session_signature(song: &Song) -> String {
    let mut hasher = DefaultHasher::new();
    song.id.hash(&mut hasher);
    song.title.hash(&mut hasher);
    song.bpm.to_bits().hash(&mut hasher);
    song.time_signature.hash(&mut hasher);
    song.duration_seconds.to_bits().hash(&mut hasher);
    song.tempo_markers.len().hash(&mut hasher);
    song.time_signature_markers.len().hash(&mut hasher);
    song.regions.len().hash(&mut hasher);
    song.section_markers.len().hash(&mut hasher);
    // Video tracks never reach the engine: editing them must not force a
    // `LoadSession` (which rebuilds every warp voice).
    let engine_tracks = || {
        song.tracks
            .iter()
            .filter(|track| track.kind != TrackKind::Video)
    };
    engine_tracks().count().hash(&mut hasher);
    song.clips.len().hash(&mut hasher);
    for track in engine_tracks() {
        track.id.hash(&mut hasher);
        track.name.hash(&mut hasher);
        format!("{:?}", track.kind).hash(&mut hasher);
        track.parent_track_id.hash(&mut hasher);
        // volume/pan/muted/solo/audio_to/transpose_enabled are sent via
        // SetTrack* realtime commands and must NOT change the signature.
        // Including them causes ensure_song_loaded to re-fire LoadSession
        // on the next seek/play, which tears down all 9 Bungee voices and
        // rebuilds them serially (~600ms each = 5s freeze). The realtime
        // command path already keeps the C++ engine state in sync, so
        // skipping LoadSession here is safe and correct.
    }
    for clip in &song.clips {
        clip.id.hash(&mut hasher);
        clip.track_id.hash(&mut hasher);
        clip.file_path.hash(&mut hasher);
        clip.timeline_start_seconds.to_bits().hash(&mut hasher);
        clip.source_start_seconds.to_bits().hash(&mut hasher);
        clip.duration_seconds.to_bits().hash(&mut hasher);
        clip.gain.to_bits().hash(&mut hasher);
        clip.fade_in_seconds.map(f64::to_bits).hash(&mut hasher);
        clip.fade_out_seconds.map(f64::to_bits).hash(&mut hasher);
        for curve in [clip.fade_in_curve, clip.fade_out_curve] {
            FadeCurve::x_or_linear(curve).to_bits().hash(&mut hasher);
            FadeCurve::y_or_linear(curve).to_bits().hash(&mut hasher);
        }
    }
    for marker in &song.tempo_markers {
        marker.id.hash(&mut hasher);
        marker.start_seconds.to_bits().hash(&mut hasher);
        marker.bpm.to_bits().hash(&mut hasher);
        // Rampas y puntos de velocidad cambian el mapa de warp que lee el motor.
        marker.ramp.hash(&mut hasher);
        marker.source_bpm.map(f64::to_bits).hash(&mut hasher);
    }
    for marker in &song.time_signature_markers {
        marker.id.hash(&mut hasher);
        marker.start_seconds.to_bits().hash(&mut hasher);
        marker.signature.hash(&mut hasher);
    }
    for region in &song.regions {
        region.id.hash(&mut hasher);
        region.start_seconds.to_bits().hash(&mut hasher);
        region.end_seconds.to_bits().hash(&mut hasher);
        region.transpose_semitones.hash(&mut hasher);
        region.warp_enabled.hash(&mut hasher);
        region.warp_source_bpm.map(f64::to_bits).hash(&mut hasher);
        // Sin esto, editar un cambio de tono con el transporte parado no
        // llegaba al motor: el Play siguiente veía la misma firma y seguía
        // sonando el tono de antes (+7 bajado a 0 seguía a +7).
        for change in &region.pitch_changes {
            change.offset_seconds.to_bits().hash(&mut hasher);
            change.semitones.hash(&mut hasher);
        }
        // El medley decide `flows_into_next`: sin él, poner o quitar un medley
        // con el transporte parado no llegaba al motor.
        region.medley.hash(&mut hasher);
        // La forma del crossfade con el transporte parado también tiene que
        // llegar al motor (solo se mezcla si hay forma: sin ella, la firma
        // sale igual que antes del plan crossfade-shape).
        if let Some(shape) = region.crossfade_shape {
            (shape.curve.engine_code(), shape.crossing.to_bits()).hash(&mut hasher);
        }
    }
    for marker in &song.section_markers {
        marker.id.hash(&mut hasher);
        marker.start_seconds.to_bits().hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

/// Serialized token for a dragged marker's lane, as the C++ engine parses it.
/// Only sent when the user actually overrode the lane; otherwise the engine
/// keeps deriving the category from the kind.
fn marker_category_token(category: MarkerCategory) -> String {
    match category {
        MarkerCategory::Section => "section".to_string(),
        MarkerCategory::Cue => "cue".to_string(),
    }
}

/// The song's own voice-guide count style for the engine, or -1 to follow the
/// global setting (`SetVoiceGuideConfig::count_style`).
fn region_voice_guide_count_style(region: &libretracks_core::SongRegion) -> i32 {
    region
        .voice_guide_count_style
        .map(|style| style.as_engine_value())
        .unwrap_or(-1)
}

/// A song fade, in engine frames. The fade is set in the song's own seconds;
/// with warp the runtime region is stretched, so the fade is stretched by the
/// same ratio to keep covering the same music. Non-finite or negative = none.
/// Longitud, en segundos de la línea de tiempo del motor, de la ventana de
/// crossfade que abre `runtime.regions[index]` con la anterior. `None` si no
/// tiene crossfade (o no se solapan).
fn runtime_crossfade_window_seconds(runtime: &Song, index: usize) -> Option<f64> {
    let previous = runtime.regions.get(index.checked_sub(1)?)?;
    let (start, end) = libretracks_core::medley::crossfade_window(previous, runtime.regions.get(index)?)?;
    Some(end - start)
}

/// `RegionUpdate::crossfade_in_frames` de la región con id `region.id` (plan
/// crossfade, paso 04). Se calcula sobre la forma de trabajo YA con el tiempo
/// del motor, que es lo que ve C++.
fn region_crossfade_in_frames(
    frame_rate: f64,
    runtime: &Song,
    region: &libretracks_core::SongRegion,
) -> i64 {
    runtime
        .regions
        .iter()
        .position(|candidate| candidate.id == region.id)
        .and_then(|index| runtime_crossfade_window_seconds(runtime, index))
        .map_or(0, |seconds| seconds_to_frames(frame_rate, seconds))
}

/// Curva (código del motor) y cruce de la forma del crossfade de la región con
/// id `region.id` (plan crossfade-shape). `(0, 0.5)`, la forma por defecto, si
/// la región no tiene ventana o no tiene forma.
fn region_crossfade_shape_fields(
    frame_rate: f64,
    runtime: &Song,
    region: &libretracks_core::SongRegion,
) -> (i32, f64) {
    if region_crossfade_in_frames(frame_rate, runtime, region) == 0 {
        return (0, 0.5);
    }
    runtime
        .regions
        .iter()
        .find(|candidate| candidate.id == region.id)
        .and_then(|candidate| candidate.crossfade_shape)
        .map_or((0, 0.5), |shape| (shape.curve.engine_code(), shape.crossing))
}

/// Lo que el motor necesita saber de los crossfades en la sesión completa
/// (`LoadSession`): la ventana de cada región entrante, en segundos del motor
/// (sustituye al `crossfadeSeconds` en segundos de fuente, que no sigue el
/// warp), y el dueño explícito de cada clip. Ver `Region::crossfade_in_frames`
/// y `Clip::owner_region_id` en session.h.
fn mark_crossfade_in_session_json(project: &mut serde_json::Value, runtime: &Song) {
    if let Some(regions) = project.get_mut("regions").and_then(|value| value.as_array_mut()) {
        for (index, value) in regions.iter_mut().enumerate() {
            let Some(object) = value.as_object_mut() else { continue };
            // El motor no lee el objeto `crossfadeShape`: una sola conversion,
            // aqui, a `crossfadeCurve` / `crossfadeCrossing` (solo con ventana y
            // forma no por defecto; el resto, sin claves).
            object.remove("crossfadeShape");
            object.remove("crossfadeCurve");
            object.remove("crossfadeCrossing");
            match runtime_crossfade_window_seconds(runtime, index) {
                Some(seconds) => {
                    object.insert("crossfadeSeconds".to_string(), serde_json::json!(seconds));
                    if let Some(shape) = runtime.regions.get(index).and_then(|r| r.crossfade_shape) {
                        object.insert(
                            "crossfadeCurve".to_string(),
                            serde_json::json!(shape.curve.engine_code()),
                        );
                        object.insert("crossfadeCrossing".to_string(), serde_json::json!(shape.crossing));
                    }
                }
                None => {
                    object.remove("crossfadeSeconds");
                }
            }
        }
    }
    if let Some(clips) = project.get_mut("clips").and_then(|value| value.as_array_mut()) {
        for (value, clip) in clips.iter_mut().zip(&runtime.clips) {
            if let (Some(owner), Some(object)) = (clip.owner_region_id.as_ref(), value.as_object_mut()) {
                object.insert("ownerRegionId".to_string(), serde_json::Value::String(owner.clone()));
            }
        }
    }
    // Y el de cada marca (`owner_region_id` es `serde(skip)`): la voz guía no
    // dice las de la saliente dentro de la ventana.
    if let Some(markers) = project.get_mut("sectionMarkers").and_then(|value| value.as_array_mut()) {
        for (value, marker) in markers.iter_mut().zip(&runtime.section_markers) {
            if let (Some(owner), Some(object)) = (marker.owner_region_id.as_ref(), value.as_object_mut()) {
                object.insert("ownerRegionId".to_string(), serde_json::Value::String(owner.clone()));
            }
        }
    }
}

fn region_fade_frames(
    frame_rate: f64,
    region: &libretracks_core::SongRegion,
    runtime_region: &libretracks_core::SongRegion,
    fade_seconds: f64,
) -> i64 {
    if !fade_seconds.is_finite() || fade_seconds <= 0.0 {
        return 0;
    }
    let length = region.end_seconds - region.start_seconds;
    let runtime_length = runtime_region.end_seconds - runtime_region.start_seconds;
    let ratio = if length > 0.0 && runtime_length > 0.0 {
        runtime_length / length
    } else {
        1.0
    };
    seconds_to_frames(frame_rate, fade_seconds.min(length.max(0.0)) * ratio)
}

fn seconds_to_frame_for_engine(engine: &Engine, seconds: f64) -> i64 {
    seconds_to_frames(engine_frame_rate(engine), seconds)
}

/// The rate the engine bakes frames at. Read it ONCE per command and convert
/// with [`seconds_to_frames`]: it costs a whole engine snapshot (JSON over the
/// FFI, with every source's state), and taking one per clip, region and marker
/// made a warp toggle wait ~1 s in a 10-song session.
fn engine_frame_rate(engine: &Engine) -> f64 {
    engine
        .get_snapshot()
        .ok()
        .map(|snapshot| snapshot.device.sample_rate)
        .filter(|sample_rate| *sample_rate > 0)
        .map(f64::from)
        .unwrap_or(ENGINE_SAMPLE_RATE)
}

/// Tramos de automatización de tempo de una región para el motor, en sus
/// fotogramas. Vacío cuando la región tiene un solo ritmo (el motor sigue con
/// el cálculo de siempre). Ver `libretracks_core::warp_map`.
fn engine_warp_segments(
    song: &Song,
    region: &libretracks_core::SongRegion,
    frame_rate: f64,
) -> Vec<WarpSegmentUpdate> {
    if !libretracks_core::region_has_tempo_automation(song, region) {
        return Vec::new();
    }
    libretracks_core::WarpMap::build(song)
        .region_segments(region)
        .into_iter()
        .map(|segment| WarpSegmentUpdate {
            view_start: segment.view_start * frame_rate,
            view_end: segment.view_end * frame_rate,
            source_start: segment.source_start * frame_rate,
            source_end: segment.source_end * frame_rate,
            target_start_bpm: segment.target.start_bpm,
            target_end_bpm: segment.target.end_bpm,
            source_start_bpm: segment.source.start_bpm,
            source_end_bpm: segment.source.end_bpm,
        })
        .collect()
}

/// Cambios de tono audibles de una región para el motor: su posición en la
/// línea de tiempo (vista) en fotogramas.
fn engine_pitch_changes(
    song: &Song,
    region: &libretracks_core::SongRegion,
    frame_rate: f64,
) -> Vec<PitchChangeUpdate> {
    let mut changes: Vec<PitchChangeUpdate> = region
        .pitch_changes
        .iter()
        .filter(|change| {
            change.offset_seconds >= 0.0
                && change.offset_seconds < region.end_seconds - region.start_seconds
        })
        .map(|change| PitchChangeUpdate {
            frame: seconds_to_frames(
                frame_rate,
                warp_timeline_seconds_at(song, region.start_seconds + change.offset_seconds),
            ),
            semitones: change.semitones,
        })
        .collect();
    changes.sort_by_key(|change| change.frame);
    changes
}

/// La carga completa (`LoadSession`) lee las regiones del JSON del modelo, que
/// no guarda los tramos: se añaden como `warpSegments`, en segundos (el motor
/// los pasa a fotogramas con su frecuencia, como el resto de ese JSON).
fn mark_warp_segments_in_session_json(project_value: &mut serde_json::Value, song: &Song) {
    let Some(regions) = project_value
        .get_mut("regions")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for (value, region) in regions.iter_mut().zip(&song.regions) {
        let Some(object) = value.as_object_mut() else {
            continue;
        };
        // Cambios de tono en segundos de vista (el motor los pasa a fotogramas).
        let pitch: Vec<serde_json::Value> = region
            .pitch_changes
            .iter()
            .map(|change| {
                serde_json::json!({
                    "seconds": warp_timeline_seconds_at(song, region.start_seconds + change.offset_seconds),
                    "semitones": change.semitones,
                })
            })
            .collect();
        if !pitch.is_empty() {
            object.insert("pitchChangesView".to_string(), serde_json::Value::Array(pitch));
        }
        let segments = engine_warp_segments(song, region, 1.0);
        if segments.is_empty() {
            continue;
        }
        if let Ok(json) = serde_json::to_value(&segments) {
            object.insert("warpSegments".to_string(), json);
        }
    }
}

/// El nombre del WAV que dice una marca de anuncio personalizado.
fn engine_custom_cue(marker: &libretracks_core::Marker) -> Option<String> {
    (marker.kind == libretracks_core::MarkerKind::CustomCue)
        .then(|| marker.cue_name.clone())
        .flatten()
}

/// Los anuncios personalizados para el banco de voces del motor (y de la
/// exportación): la carpeta del usuario y los WAV desconocidos del idioma.
pub(crate) fn engine_custom_cue_sources(
    user_dir: Option<&std::path::Path>,
    voices_dir: Option<&str>,
    lang: &str,
) -> Vec<lt_audio_engine_v2::CustomCueSource> {
    libretracks_core::custom_cues::scan_custom_cues(
        user_dir,
        voices_dir.map(std::path::Path::new),
        lang,
    )
    .into_iter()
    .map(|cue| lt_audio_engine_v2::CustomCueSource {
        name: cue.name,
        path: cue.path.to_string_lossy().into_owned(),
    })
    .collect()
}

/// Identifies the recordings a voice bank is decoded from: the language's own
/// and the custom announcements, each with its size and date.
fn voice_bank_key(
    voices_dir: &str,
    lang: &str,
    custom_cues: &[lt_audio_engine_v2::CustomCueSource],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut add = |path: &std::path::Path| {
        path.hash(&mut hasher);
        if let Ok(meta) = std::fs::metadata(path) {
            meta.len().hash(&mut hasher);
            meta.modified().ok().hash(&mut hasher);
        }
    };
    let lang_dir = std::path::Path::new(voices_dir).join(lang);
    add(&lang_dir);
    for folder in ["sections", "cues", "counts"] {
        let mut files: Vec<PathBuf> = std::fs::read_dir(lang_dir.join(folder))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        files.sort();
        files.iter().for_each(|file| add(file));
    }
    for cue in custom_cues {
        add(std::path::Path::new(&cue.path));
    }
    hasher.finish()
}

fn seconds_to_frames(frame_rate: f64, seconds: f64) -> i64 {
    (seconds.max(0.0) * frame_rate).round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{Clip, Song, Track, TrackKind};

    #[test]
    fn the_voice_bank_key_changes_only_with_its_files() {
        let root = tempfile::tempdir().expect("temp dir");
        let voices = root.path().join("voices");
        std::fs::create_dir_all(voices.join("es/sections")).unwrap();
        std::fs::write(voices.join("es/sections/verse.wav"), b"RIFF").unwrap();
        let cue = root.path().join("mine.wav");
        std::fs::write(&cue, b"RIFF").unwrap();
        let cues = [lt_audio_engine_v2::CustomCueSource {
            name: "mine".into(),
            path: cue.to_string_lossy().into_owned(),
        }];
        let key = || voice_bank_key(voices.to_str().unwrap(), "es", &cues);

        let first = key();
        assert_eq!(first, key());
        assert_ne!(first, voice_bank_key(voices.to_str().unwrap(), "en", &cues));
        assert_ne!(first, voice_bank_key(voices.to_str().unwrap(), "es", &[]));
        std::fs::write(&cue, b"RIFF, longer").unwrap();
        let replaced = key();
        assert_ne!(first, replaced);
        std::fs::write(voices.join("es/sections/chorus.wav"), b"RIFF").unwrap();
        assert_ne!(replaced, key());
    }

    // A song added by upsert, then a device at another sample rate: the engine
    // re-bakes from the last LoadSession and loses it, so the next command
    // must send the whole song again.
    #[test]
    fn a_new_sample_rate_forgets_the_loaded_session() {
        let mut state = ControllerState::new();
        state.loaded_session_signature = Some("loaded".into());
        forget_session_after_rate_change(&mut state, 48_000, 48_000);
        assert!(state.loaded_session_signature.is_some(), "same rate keeps it");
        forget_session_after_rate_change(&mut state, 0, 44_100);
        assert!(state.loaded_session_signature.is_some(), "unknown rate keeps it");
        forget_session_after_rate_change(&mut state, 48_000, 44_100);
        assert!(state.loaded_session_signature.is_none());
    }

    fn song_for_signature() -> Song {
        Song {
            id: "song".into(),
            title: "Song".into(),
            artist: None,
            key: None,
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 10.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![],
            tracks: vec![Track {
                eq: None,
                id: "track".into(),
                name: "Track".into(),
                kind: TrackKind::Audio,
                parent_track_id: None,
                volume: 1.0,
                pan: 0.0,
                muted: false,
                solo: false,
                transpose_enabled: true,
                audio_to: "master".into(),
                channel_mode: Default::default(),
                color: None,
                auto_created: false,
                midi_port: None,
                midi_channel: 1,
                midi_enabled: true,
                collapsed: false,
                height_offset: None,
                match_aliases: Vec::new(),
                guide: None,
                song_region_id: None,
            }],
            clips: vec![Clip { owner_region_id: None,
                id: "clip".into(),
                track_id: "track".into(),
                file_path: "audio/test.mp3".into(),
                timeline_start_seconds: 0.0,
                source_start_seconds: 0.0,
                duration_seconds: 10.0,
                gain: 1.0,
                fade_in_seconds: None,
                fade_out_seconds: None,
                fade_in_curve: None,
                fade_out_curve: None,
                color: None,
            }],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![],
        }
    }

    fn crossfaded_song() -> Song {
        let region = |id: &str, start: f64, end: f64, crossfade: Option<f64>| {
            let mut value = serde_json::json!({
                "id": id, "name": id, "startSeconds": start, "endSeconds": end,
            });
            if let Some(seconds) = crossfade {
                value["crossfadeSeconds"] = serde_json::json!(seconds);
            }
            serde_json::from_value::<libretracks_core::SongRegion>(value)
                .expect("a minimal region deserializes")
        };
        let mut song = song_for_signature();
        song.duration_seconds = 10.0;
        // Forma de trabajo: B empieza 2 s antes de que acabe A.
        song.regions = vec![region("A", 0.0, 6.0, None), region("B", 4.0, 10.0, Some(2.0))];
        song.clips[0].owner_region_id = Some("B".into());
        song
    }

    // Plan crossfade, paso 04 (C4): lo que el motor lee de los crossfades.
    #[test]
    fn the_engine_receives_the_window_and_the_clip_owner() {
        let song = crossfaded_song();
        let runtime = song_with_warped_timeline(&song);
        assert_eq!(region_crossfade_in_frames(48_000.0, &runtime, &song.regions[0]), 0);
        assert_eq!(region_crossfade_in_frames(48_000.0, &runtime, &song.regions[1]), 96_000);

        let mut value = serde_json::to_value(&runtime).expect("json");
        mark_crossfade_in_session_json(&mut value, &runtime);
        assert!(value["regions"][0].get("crossfadeSeconds").is_none());
        assert_eq!(value["regions"][1]["crossfadeSeconds"], 2.0);
        assert_eq!(value["clips"][0]["ownerRegionId"], "B");
    }

    // Plan crossfade-shape, paso 03: la forma viaja al motor (directo y offline).
    fn shaped_runtime() -> Song {
        let mut song = crossfaded_song();
        song.regions[1].crossfade_shape = libretracks_core::crossfade_shape::CrossfadeShape::normalized(
            libretracks_core::crossfade_shape::CrossfadeCurve::Linear,
            0.35,
        );
        song_with_warped_timeline(&song)
    }

    #[test]
    fn the_shape_travels_in_the_session_json_and_only_with_a_window() {
        let runtime = shaped_runtime();
        assert_eq!(region_crossfade_shape_fields(48_000.0, &runtime, &runtime.regions[0]), (0, 0.5));
        assert_eq!(region_crossfade_shape_fields(48_000.0, &runtime, &runtime.regions[1]), (1, 0.35));
        let mut value = serde_json::to_value(&runtime).expect("json");
        assert!(value["regions"][1].get("crossfadeShape").is_some());
        mark_crossfade_in_session_json(&mut value, &runtime);
        assert_eq!(value["regions"][1]["crossfadeCurve"], 1);
        assert_eq!(value["regions"][1]["crossfadeCrossing"], 0.35);
        assert!(value["regions"][1].get("crossfadeShape").is_none(), "el motor no lee el objeto");
        assert!(value["regions"][0].get("crossfadeCurve").is_none());

        // Sin forma (o sin ventana) las dos claves se quitan.
        let mut plain = runtime.clone();
        plain.regions[1].crossfade_shape = None;
        let mut value = serde_json::to_value(&plain).expect("json");
        value["regions"][1]["crossfadeCurve"] = serde_json::json!(2);
        mark_crossfade_in_session_json(&mut value, &plain);
        assert!(value["regions"][1].get("crossfadeCurve").is_none());
        assert!(value["regions"][1].get("crossfadeCrossing").is_none());
        let mut windowless = runtime.clone();
        windowless.regions[1].crossfade_seconds = None;
        assert_eq!(region_crossfade_shape_fields(48_000.0, &windowless, &windowless.regions[1]), (0, 0.5));
        let mut value = serde_json::to_value(&windowless).expect("json");
        mark_crossfade_in_session_json(&mut value, &windowless);
        assert!(value["regions"][1].get("crossfadeCurve").is_none());
    }

    #[test]
    fn a_shape_change_alone_changes_the_session_signature() {
        let shaped = shaped_runtime();
        let mut plain = shaped.clone();
        plain.regions[1].crossfade_shape = None;
        assert_ne!(session_signature(&shaped), session_signature(&plain));
        let mut other = shaped.clone();
        other.regions[1].crossfade_shape = libretracks_core::crossfade_shape::CrossfadeShape::normalized(
            libretracks_core::crossfade_shape::CrossfadeCurve::Linear,
            0.65,
        );
        assert_ne!(session_signature(&shaped), session_signature(&other));
    }

    // Sin crossfade el JSON que ve el motor no cambia (R2).
    #[test]
    fn a_session_without_crossfades_sends_no_new_fields() {
        let mut song = crossfaded_song();
        song.regions[1].crossfade_seconds = None;
        song.clips[0].owner_region_id = None;
        let runtime = song_with_warped_timeline(&song);
        let before = serde_json::to_value(&runtime).expect("json");
        let mut after = before.clone();
        mark_crossfade_in_session_json(&mut after, &runtime);
        assert_eq!(before, after);
    }

    // El dueño de las marcas viaja en el JSON de LoadSession (es `serde(skip)`).
    #[test]
    fn marker_owner_travels_in_the_session_json() {
        let mut song = crossfaded_song();
        let marker = |id: &str, start: f64| {
            serde_json::from_value::<libretracks_core::Marker>(serde_json::json!({
                "id": id, "name": id, "startSeconds": start, "digit": null,
            }))
            .expect("a minimal marker deserializes")
        };
        let mut owned = marker("m_owned", 1.0);
        owned.owner_region_id = Some("A".into());
        song.section_markers = vec![marker("m_plain", 0.5), owned];
        let runtime = song_with_warped_timeline(&song);
        let mut value = serde_json::to_value(&runtime).expect("json");
        mark_crossfade_in_session_json(&mut value, &runtime);
        let markers = value["sectionMarkers"].as_array().expect("markers");
        let owned = markers.iter().find(|m| m["id"] == "m_owned").expect("m_owned");
        assert_eq!(owned["ownerRegionId"], "A");
        assert!(markers.iter().filter(|m| m["id"] != "m_owned").all(|m| m.get("ownerRegionId").is_none()));
    }

    #[test]
    fn session_signature_changes_when_bpm_changes() {
        let mut song = song_for_signature();
        let before = session_signature(&song);
        song.bpm = 96.0;
        assert_ne!(before, session_signature(&song));
    }

    #[test]
    fn session_signature_changes_when_a_pitch_change_or_speed_point_changes() {
        let mut song = song_for_signature();
        song.regions.push(
            serde_json::from_value(serde_json::json!({
                "id": "r", "name": "R", "startSeconds": 0.0, "endSeconds": 10.0,
                "pitchChanges": [{ "id": "p", "offsetSeconds": 4.0, "semitones": 7 }],
            }))
            .expect("region"),
        );
        let before = session_signature(&song);
        song.regions[0].pitch_changes[0].semitones = 0;
        let after_pitch = session_signature(&song);
        assert_ne!(before, after_pitch);
        song.tempo_markers.push(TempoMarker {
            id: "t".into(),
            start_seconds: 5.0,
            bpm: 120.0,
            ramp: false,
            source_bpm: None,
        });
        let plain = session_signature(&song);
        song.tempo_markers[0].source_bpm = Some(110.0);
        assert_ne!(plain, session_signature(&song));
        let before_medley = session_signature(&song);
        song.regions[0].medley = Some("Medley".into());
        assert_ne!(before_medley, session_signature(&song));
    }

    #[test]
    fn session_signature_changes_when_time_signature_changes() {
        let mut song = song_for_signature();
        let before = session_signature(&song);
        song.time_signature = "6/8".into();
        assert_ne!(before, session_signature(&song));
    }

    #[test]
    fn engine_audio_path_normalization_strips_malformed_windows_verbatim_prefix() {
        assert_eq!(
            normalize_engine_audio_path("?//?/C:/Users/me/song.mp3"),
            "C:/Users/me/song.mp3"
        );
    }

    #[test]
    fn metronome_engine_volume_passes_saved_gain_through() {
        assert_eq!(metronome_engine_volume(0.0), 0.0);
        assert_eq!(metronome_engine_volume(1.0), 1.0);
        assert_eq!(metronome_engine_volume(2.0), 2.0);
    }

    /// The whole point of the fix: the top of the +20 dB fader has to reach the
    /// engine intact. The old `clamp(0.0, 1.0) * 2.5` flattened everything above
    /// 1.0 to 2.5, which is why 0 dB and +20 dB sounded identical.
    #[test]
    fn metronome_engine_volume_reaches_the_top_of_the_fader() {
        assert_eq!(metronome_engine_volume(10.0), 10.0);
        assert!(metronome_engine_volume(10.0) > metronome_engine_volume(1.0) * 5.0);
        // Still bounded, so a corrupt setting cannot blow up the output.
        assert_eq!(metronome_engine_volume(99.0), 10.0);
    }

    fn source_state(status: &str) -> lt_audio_engine_v2::SourcePreparationInfo {
        lt_audio_engine_v2::SourcePreparationInfo {
            status: status.into(),
            ..Default::default()
        }
    }

    fn snapshot_with(statuses: &[&str]) -> EngineSnapshot {
        EngineSnapshot {
            source_states: statuses.iter().map(|s| source_state(s)).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn sources_ready_is_true_when_no_sources() {
        assert!(sources_ready(&snapshot_with(&[])));
    }

    #[test]
    fn sources_ready_is_true_when_all_terminal() {
        assert!(sources_ready(&snapshot_with(&["ready", "cache_ready"])));
    }

    #[test]
    fn sources_ready_counts_failed_and_cancelled_as_done() {
        // A broken/cancelled source must never hang the wait.
        assert!(sources_ready(&snapshot_with(&[
            "ready",
            "failed",
            "cancelled"
        ])));
    }

    #[test]
    fn sources_ready_is_false_while_any_pending() {
        assert!(!sources_ready(&snapshot_with(&["ready", "loading"])));
        assert!(!sources_ready(&snapshot_with(&["unloaded"])));
    }

    /// C4 del paso 03 del plan de vídeo: lo que recibe el motor (payload de
    /// `LoadSession`, pistas del upsert y firma de sesión) es idéntico con y
    /// sin pistas de vídeo, incluso con una pista de vídeo en solo.
    #[test]
    fn engine_payload_is_identical_with_and_without_video_tracks() {
        let without_video = song_for_signature();
        let mut with_video = without_video.clone();
        let mut video_track = with_video.tracks[0].clone();
        video_track.id = "video".into();
        video_track.name = "Letras".into();
        video_track.kind = TrackKind::Video;
        video_track.solo = true;
        with_video.tracks.push(video_track);
        with_video.video_clips.push(libretracks_core::VideoClip {
            id: "vc".into(),
            track_id: "video".into(),
            file_path: "D:/v.mp4".into(),
            timeline_start_seconds: 0.0,
            source_start_seconds: 0.0,
            duration_seconds: 5.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fit: None,
            color: None,
        });

        let load_session_json =
            |song: &Song| serde_json::to_string(&song_with_warped_timeline(song)).expect("json");
        assert_eq!(
            load_session_json(&with_video),
            load_session_json(&without_video)
        );
        assert_eq!(
            session_signature(&with_video),
            session_signature(&without_video)
        );
        let upsert_ids = |song: &Song| {
            upsert_engine_tracks(song)
                .map(|track| track.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(upsert_ids(&with_video), upsert_ids(&without_video));
    }
}

fn estimate_position(state: &ControllerState) -> Option<f64> {
    let anchor = state.anchor_position_seconds?;
    if state.running {
        Some(anchor + state.anchor_started_at?.elapsed().as_secs_f64())
    } else {
        Some(anchor)
    }
}

fn playback_prepare_wait_timeout() -> Duration {
    let millis = std::env::var("LIBRETRACKS_PLAYBACK_PREPARE_WAIT_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|value| *value <= 120_000)
        .unwrap_or(5_000);
    Duration::from_millis(millis)
}

/// True when every source in the snapshot has reached a terminal preparation
/// state (decoded/cached, or failed/cancelled — both count as "done" so a broken
/// source never hangs the wait). An empty source set is trivially ready.
/// Record a source that will never load, once per source + reason.
///
/// The readiness summary is polled continuously, so this must not append a
/// line per poll. The set is process-wide on purpose: the engine keeps sources
/// registered across session loads, and one report per failure is what a bug
/// report needs.
fn report_failed_source(source_id: &str, error_message: &str) {
    static REPORTED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let reported = REPORTED.get_or_init(|| Mutex::new(HashSet::new()));
    let key = format!("{source_id}|{error_message}");
    let mut guard = match reported.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if !guard.insert(key) {
        return;
    }
    crate::infra::error_log::write_error(&format!(
        "audio source failed to load (its track plays silence): {source_id} — {}",
        if error_message.is_empty() {
            "no reason reported by the engine"
        } else {
            error_message
        }
    ));
}

fn sources_ready(snapshot: &EngineSnapshot) -> bool {
    let total = snapshot.source_states.len();
    if total == 0 {
        return true;
    }
    let ready = snapshot
        .source_states
        .iter()
        .filter(|source| {
            matches!(
                source.status.as_str(),
                "ready" | "cache_ready" | "failed" | "cancelled"
            )
        })
        .count();
    ready >= total
}

fn playback_reason_label(reason: PlaybackStartReason) -> &'static str {
    match reason {
        PlaybackStartReason::InitialPlay => "initial_play",
        PlaybackStartReason::ResumePlay => "resume_play",
        PlaybackStartReason::Seek => "seek",
        PlaybackStartReason::ImmediateJump => "immediate_jump",
        PlaybackStartReason::TransportResync => "transport_resync",
    }
}

fn devices_response(devices: Vec<DeviceInfo>) -> AudioOutputDevicesResponse {
    let mut names = Vec::new();
    let mut channel_counts = HashMap::new();
    let mut backends = Vec::new();
    let mut descriptors = Vec::new();

    for (index, device) in devices.into_iter().enumerate() {
        let name = if device.device_name.is_empty() {
            device.device_id.clone()
        } else {
            device.device_name.clone()
        };
        let stable_id = if device.device_id.is_empty() {
            name.clone()
        } else {
            device.device_id.clone()
        };
        names.push(name.clone());
        let output_channels = if device.output_channel_count > 0 {
            device.output_channel_count as usize
        } else {
            ENGINE_V2_FALLBACK_OUTPUT_CHANNELS
        };
        channel_counts.insert(name.clone(), output_channels);
        channel_counts.insert(stable_id.clone(), output_channels);
        let backend = backend_from_str(&device.backend);
        if !backends.contains(&backend) {
            backends.push(backend);
        }
        descriptors.push(AudioDeviceDescriptor {
            backend,
            backend_id: device.backend.clone(),
            stable_id,
            name: name.clone(),
            display_name: name,
            is_default: index == 0,
            max_output_channels: output_channels,
            default_sample_rate: (device.sample_rate > 0).then_some(device.sample_rate as u32),
            // Prefer what the device actually advertises (only known for the
            // open device — see DeviceInfo::supported_sample_rates). Fall back
            // to its current rate, then to the common pair, so a device whose
            // rates we can't probe still offers something selectable.
            supported_sample_rates: if !device.supported_sample_rates.is_empty() {
                device
                    .supported_sample_rates
                    .iter()
                    .filter(|rate| **rate > 0)
                    .map(|rate| *rate as u32)
                    .collect()
            } else if device.sample_rate > 0 {
                vec![device.sample_rate as u32]
            } else {
                vec![44100, 48000]
            },
            supported_buffer_sizes: if device.buffer_size > 0 {
                vec![device.buffer_size as u32]
            } else {
                vec![128, 256, 512, 1024]
            },
            supported_sample_formats: vec![AudioSampleFormat::F32],
        });
    }

    AudioOutputDevicesResponse {
        default_device: names.first().cloned(),
        devices: names,
        channel_counts,
        backends,
        device_descriptors: descriptors,
    }
}

fn backend_from_str(value: &str) -> AudioBackendKind {
    match value.to_ascii_lowercase().as_str() {
        "asio" => AudioBackendKind::Asio,
        // JUCE 6+ on Windows exposes three WASAPI typenames depending on the
        // shared/exclusive/low-latency mode it was opened in. All three are
        // the same backend from the user's point of view.
        "wasapi"
        | "windows audio"
        | "wasapi shared"
        | "wasapi exclusive"
        | "windows audio (low latency mode)"
        | "windows audio (exclusive mode)" => AudioBackendKind::Wasapi,
        // "coreaudio-ios" is our own RemoteIO backend (audio_device_manager_ios.mm),
        // not a JUCE typename. Same backend from the user's point of view.
        "coreaudio" | "core_audio" | "core audio" | "coreaudio-ios" => {
            AudioBackendKind::CoreAudio
        }
        "alsa" => AudioBackendKind::Alsa,
        "jack" => AudioBackendKind::Jack,
        "directsound" | "direct_sound" | "direct sound" => AudioBackendKind::DirectSound,
        "mme" => AudioBackendKind::Mme,
        "oboe" => AudioBackendKind::Oboe,
        other => {
            // Surface unknown backend typenames so we can extend the match
            // arms above instead of silently hiding the backend behind
            // "Unknown" in the UI dropdown. Logged only the first time per
            // value via a static dedup set is overkill; this fires once per
            // device-list refresh which is rare.
            eprintln!(
                "[audio] backend_from_str: unknown JUCE typename {:?}, mapping to Unknown",
                other
            );
            AudioBackendKind::Unknown
        }
    }
}

impl From<lt_audio_engine_v2::EngineError> for DesktopError {
    fn from(error: lt_audio_engine_v2::EngineError) -> Self {
        DesktopError::AudioCommand(error.to_string())
    }
}

#[allow(dead_code)]
fn jump_target_marker(marker_id: String) -> (JumpTarget, JumpTrigger) {
    (
        JumpTarget {
            kind: JumpTargetKind::Marker,
            id: Some(marker_id),
            frame: None,
        },
        JumpTrigger::Immediate,
    )
}
