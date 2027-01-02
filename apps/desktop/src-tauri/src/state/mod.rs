use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use libretracks_audio::{ActiveVamp, AudioEngine, JumpTrigger, PlaybackState, TransitionType, VampMode};
use libretracks_core::mix_scene::SceneLatches;
use libretracks_core::{
    region_warp_ratio_in_song, source_seconds_at_view, warp_timeline_seconds_at, Song, SongRegion,
    TempoMarker, TrackKind,
};
use libretracks_project::{
    append_wav_files_to_song, downsample_peaks_over_span, global_waveform_file_path,
    import_song_package as import_song_package_into_project, load_global_waveform,
    load_or_generate_global_waveform, merge_extracted_song_package,
    waveform_summary_from_channel_peaks, write_global_waveform, ExtractedSongPackage,
    ImportOperationMetrics, ProjectError, SongImportTrackMode, WaveformSummary, SONG_FILE_NAME,
};
use rayon::prelude::*;

use serde::{Deserialize, Serialize};
use serde_json::to_vec;
use tauri::{AppHandle, Emitter, Manager};

use crate::audio::engine::{
    jump_debug_logging_enabled, AudioController, PlaybackStartReason,
    ENGINE_WAVEFORM_RESOLUTION_FRAMES,
};
use crate::audio::automation::{
    AutomationAction, AutomationCue, AutomationDocument, AutomationJumpTarget,
    AutomationTransitionMode,
};
use crate::infra::error::DesktopError;
use crate::midi::output::MidiOutputManager;
use crate::midi::MidiManager;
use crate::models::view::{
    active_vamp_to_summary, active_vamp_to_warped_summary, automation_cues_to_summary,
    automation_jump_target_to_summary, empty_musical_position_summary, marker_to_warped_summary,
    mix_scenes_to_summary, musical_position_summary, pending_jump_to_summary,
    partial_waveform_summary_to_dto, pending_jump_to_warped_summary, song_to_view,
    waveform_key_for_file_path, waveform_summary_to_dto, PendingAutomationCueSummary,
};
use crate::models::{
    DesktopPerformanceSnapshot, PitchPrepareSummary, SongPackageImportResponse, SongView,
    SourceReadinessSummary, TransportClockSummary,
    TransportDriftSummary, TransportSnapshot, WaveformSummaryDto,
};
use crate::infra::settings::AppSettings;

/// Theme-split `impl DesktopSession` blocks. Each submodule owns one coherent
/// slice of the session's behavior and reaches the `pub(super)` fields defined
/// here. See docs/REDESIGN_state_rs_module_split.md.
pub(crate) mod arrangement;
mod audio_prep;
mod charts;
mod lyrics_edit;
mod covers;
mod disk_space_notice;
mod automation_runtime;
mod vamp_cue_runtime;
#[cfg(test)]
mod vamp_cue_tests;
mod cue_follow;
mod cue_library;
mod cue_place;
mod cue_rules;
pub(crate) use cue_place::{CueAssignment, CuePlacementRequest, PlaceCueResult};
pub(crate) use cue_rules::{ApplyPackResult, PackPreview};
mod external_import;
mod fade_stop;
mod history;
mod library;
mod midi_edit;
mod midi_runtime;
mod lead_runtime;
mod medley;
mod song_crossfade;
mod song_transition;
pub(crate) mod song_volume_runtime;
mod click_tempo;
mod library_cleanup;
mod make_room;
pub(crate) use library_cleanup::{LibraryCleanupResult, UnusedLibraryAsset};
pub(crate) use medley::MedleyPlan;
pub(crate) mod lyrics_runtime;
mod video_edit;
mod video_library;
mod video_audio;
mod redundancy;
mod regions;
pub(crate) use arrangement::check_clip_gain;
pub use redundancy::{FingerprintSource, Forwarder, IntentOrigin, OriginatedIntent};
pub use regions::KeyChangeInput;
use regions::set_region_key_changes;
mod ruler_markers;
mod session;
pub use external_import::{parse_external_project, ExternalAudio};
pub use session::ExistingProjectDir;
pub use ruler_markers::{RulerMarkerKind, RulerMarkerPlacement, RulerMarkerRef};
pub use tempo_automation::SpeedPointRef;
mod song_analysis;
pub use song_analysis::AnalysedSection;
mod song_edit;
mod song_loops;
mod song_templates;
mod template_catalog;
pub(crate) use song_templates::{BUILTIN_BAND_TEMPLATE, NO_TEMPLATE};
pub(crate) use template_catalog::import_template_into_catalog;
mod song_reorder;
mod song_structure;
mod structure_guard;
pub mod command_guard;
pub mod reference_guard;
mod song_info;
mod tempo_automation;
#[cfg(test)]
mod tempo_automation_tests;
mod timeline_math;
mod missing_media;
pub(crate) use missing_media::{list_files_under, missing_for_song, plan_folder_relink, MissingMediaEntry};
pub(crate) use video_edit::VideoClipProps;
pub(crate) use video_library::{
    mark_unplayable_video_assets, mark_videos_left_out, package_extract_options, resolve_video_source,
    video_source_present, VideoAssetSummary,
};
// Only a phone copies picked videos (`commands/video.rs`, plan video-mobile).
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) use video_library::free_space_near;
pub(crate) use self::TransportClockMirror as VideoTransportClock;
mod track_colors;
mod track_eq;
mod track_split;
pub(crate) use track_split::track_has_stereo_audio;
mod track_tree;

use library::*;
use song_edit::*;
use timeline_math::*;
use track_tree::*;
// Consumed from outside the `state` module (commands/project.rs) as
// `crate::state::…`, so re-export at the module root now that they live in the
// `library` submodule.
pub(crate) use library::{
    import_audio_files_from_bytes_to_library, import_audio_files_from_paths_to_library,
    import_referenced_audio_uris_to_library, import_staged_audio_files_to_library,
    list_library_assets,
};

pub(super) const LIBRARY_MANIFEST_FILE_NAME: &str = "library.json";
const LIBRARY_IMPORT_PROGRESS_EVENT: &str = "library:import-progress";
const PROJECT_LOAD_PROGRESS_EVENT: &str = "project:load-progress";
const SESSION_EXPORT_PROGRESS_EVENT: &str = "session:export-progress";
pub const WAVEFORM_READY_EVENT: &str = "waveform:ready";
pub const WAVEFORM_PROGRESS_EVENT: &str = "waveform:progress";
const TRANSPORT_RUNTIME_SYNC_INTERVAL: Duration = Duration::from_millis(250);
const TRANSPORT_PITCH_SYNC_INTERVAL: Duration = Duration::from_millis(800);
const MIDI_RUNTIME_TICK_INTERVAL: Duration = Duration::from_millis(10);
/// Track volume faders are an Ableton-style dB scale reaching +10 dB, i.e. a
/// linear gain of 10^(10/20) ≈ 3.1623. Track gain must clamp to this headroom,
/// not to unity — clamping to 1.0 here snaps every above-0-dB fader back down.
/// Keep in sync with `TRACK_FADER_SCALE` in packages/shared/src/faderScale.ts.
pub(crate) const MAX_TRACK_GAIN: f64 = 3.162_277_66;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryImportProgressEvent {
    percent: u8,
    message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionExportProgressEvent {
    percent: u8,
    message: String,
    /// True on the terminal event (success or failure) so the UI can dismiss the
    /// overlay; `error` is set when the export failed.
    done: bool,
    error: Option<String>,
}

/// Emit whole-session export progress to the frontend overlay. `percent` is
/// clamped; the terminal event carries `done = true` (and `error` on failure).
pub(crate) fn emit_session_export_progress(
    app: &AppHandle,
    percent: u8,
    message: String,
    done: bool,
    error: Option<String>,
) {
    let payload = SessionExportProgressEvent {
        percent: percent.min(100),
        message,
        done,
        error,
    };
    if let Err(emit_error) = app.emit(SESSION_EXPORT_PROGRESS_EVENT, payload) {
        eprintln!("[libretracks-project] failed to emit export progress: {emit_error}");
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectLoadProgressEvent {
    pub percent: u8,
    pub message: String,
    pub sources_ready: usize,
    pub sources_total: usize,
    pub ram_cache_mb: usize,
    pub disk_cache_mb: usize,
    pub emitted_at_unix_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFileImportPayload {
    pub file_name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFilePathImportPayload {
    pub file_name: String,
    pub source_path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformReadyEvent {
    pub song_dir: String,
    pub waveform_key: String,
    pub summary: WaveformSummaryDto,
}

/// Emitted repeatedly while a waveform is being analysed, carrying the peaks
/// completed so far. The renderer paints that part and leaves the remainder as
/// placeholder, so a slow file reads as "still working" instead of "frozen".
/// A `waveform:ready` for the same key always follows and supersedes it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformProgressEvent {
    pub song_dir: String,
    pub waveform_key: String,
    /// Seconds of source covered so far.
    pub analyzed_seconds: f64,
    /// Total seconds expected (0 when the decoder could not report a duration).
    pub duration_seconds: f64,
    pub summary: WaveformSummaryDto,
}

#[derive(Clone)]
pub struct WaveformJob {
    pub app: tauri::AppHandle,
    pub song_dir: PathBuf,
    pub waveform_key: String,
}

/// Work the waveform thread can be given. `Prime` exists because building the
/// global cache from the engine's same-pass peaks is too slow to run under the
/// session lock (see `load_waveforms`); it is the same work, just off the
/// command thread.
#[derive(Clone)]
pub enum WaveformTask {
    Generate(WaveformJob),
    Prime {
        app: tauri::AppHandle,
        song_dir: PathBuf,
        song: Box<Song>,
    },
}

#[derive(Clone)]
pub struct WaveformGenerationQueue {
    sender: mpsc::Sender<WaveformTask>,
    in_flight: Arc<Mutex<HashSet<String>>>,
    /// Song dirs whose prime pass has already completed. Without this the
    /// frontend's ~600 ms poll would re-clone the Song and re-run a full
    /// 25-source prime for the rest of the session, all under the session lock.
    /// Cleared when the song reloads (a new song dir gets its own key).
    primed: Arc<Mutex<HashSet<String>>>,
    // The engine, so the worker can reuse the peaks the streaming decode ALREADY
    // computed (source_peaks) instead of re-decoding the whole file. None in
    // tests / before the controller exists.
    audio: Arc<Mutex<Option<Arc<AudioController>>>>,
}

pub struct DesktopState {
    pub audio: Arc<AudioController>,
    pub midi: MidiManager,
    /// Outbound MIDI port driven by the timeline's MIDI tracks. Independent of
    /// `midi` (input): a show can send without any controller attached.
    pub midi_output: Arc<MidiOutputManager>,
    pub waveform_jobs: WaveformGenerationQueue,
    pub session: Arc<Mutex<DesktopSession>>,
    midi_runtime_started: AtomicBool,
    midi_runtime_stop: Arc<AtomicBool>,
    runtime_waker: RuntimeWaker,
    midi_runtime_thread: Mutex<Option<thread::JoinHandle<()>>>,
    pub project_load_progress: Mutex<Option<ProjectLoadProgressEvent>>,
    /// OS resource sampler backing the top-bar CPU/RAM/disk meter. Independent
    /// of the session lock so sampling can never be blocked by heavy session
    /// work.
    pub resource_monitor: crate::platform::resource_monitor::ResourceMonitor,
    /// libmpv, thumbnails and (later) the video output. Tolerates libmpv
    /// being absent: video then reports itself unavailable.
    pub video: Arc<crate::video::VideoSystem>,
}

impl Default for DesktopState {
    fn default() -> Self {
        let audio = Arc::new(AudioController::default());
        let waveform_jobs = WaveformGenerationQueue::default();
        // Let the waveform worker reuse the engine's same-pass peaks instead of
        // re-decoding each file.
        waveform_jobs.set_audio(Arc::clone(&audio));
        let midi_output = Arc::new(MidiOutputManager::default());
        let mut session = DesktopSession::default();
        // The session drives MIDI playback from the transport tick, so it needs
        // the port handle without it being threaded through sync_position.
        session.midi_output = Some(Arc::clone(&midi_output));
        let video = Arc::new(crate::video::VideoSystem::default());
        let runtime_waker = RuntimeWaker {
            midi: Arc::new((Mutex::new(false), Condvar::new())),
            video: Arc::clone(&video),
        };
        // Play wakes the parked threads from inside the session, whoever
        // pressed it.
        session.runtime_waker = Some(runtime_waker.clone());
        Self {
            audio,
            midi: MidiManager::default(),
            midi_output,
            waveform_jobs,
            session: Arc::new(Mutex::new(session)),
            midi_runtime_started: AtomicBool::new(false),
            midi_runtime_stop: Arc::new(AtomicBool::new(false)),
            runtime_waker,
            midi_runtime_thread: Mutex::new(None),
            project_load_progress: Mutex::new(None),
            resource_monitor: crate::platform::resource_monitor::ResourceMonitor::default(),
            video,
        }
    }
}

impl DesktopState {
    /// Drive timeline MIDI independently of the UI's 250 ms snapshot poll. It
    /// ticks at 10 ms only while useful and parks on the condition otherwise.
    pub(crate) fn start_midi_runtime(&self) {
        if self
            .midi_runtime_started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let stop = Arc::clone(&self.midi_runtime_stop);
        let wake = Arc::clone(&self.runtime_waker.midi);
        let session = Arc::clone(&self.session);
        let handle = thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let active = match session.try_lock() {
                    Ok(mut session) => {
                        let midi = session.midi_runtime_should_tick();
                        if midi {
                            let _ = session.advance_midi_playback();
                        }
                        // Lyrics: events to the worker's channel only (D17).
                        let lyrics = session.lyrics_should_tick();
                        if lyrics {
                            session.advance_lyrics();
                        }
                        midi || lyrics
                    }
                    Err(std::sync::TryLockError::WouldBlock) => true,
                    Err(std::sync::TryLockError::Poisoned(_)) => false,
                };

                let (wake_requested, condition) = &*wake;
                let Ok(mut requested) = wake_requested.lock() else {
                    break;
                };
                if active {
                    if !*requested && !stop.load(Ordering::Relaxed) {
                        let Ok((guard, _)) = condition.wait_timeout(
                            requested,
                            MIDI_RUNTIME_TICK_INTERVAL,
                        ) else {
                            break;
                        };
                        requested = guard;
                    }
                } else {
                    while !*requested && !stop.load(Ordering::Relaxed) {
                        let Ok(guard) = condition.wait(requested) else {
                            return;
                        };
                        requested = guard;
                    }
                }
                *requested = false;
            }
        });
        if let Ok(mut slot) = self.midi_runtime_thread.lock() {
            *slot = Some(handle);
        }
    }

    pub(crate) fn notify_midi_runtime(&self) {
        self.runtime_waker.wake();
    }
}

/// Wakes the threads that follow the playhead (timeline MIDI + lyrics, and
/// video), which park while nothing plays.
#[derive(Clone)]
pub(super) struct RuntimeWaker {
    midi: Arc<(Mutex<bool>, Condvar)>,
    video: Arc<crate::video::VideoSystem>,
}

impl RuntimeWaker {
    /// Safe with the session lock held: neither thread locks the session
    /// while holding its wake flag.
    pub(super) fn wake(&self) {
        // Every transport/edit notification concerns the video sync too.
        self.video.runtime.notify();
        let (wake_requested, condition) = &*self.midi;
        if let Ok(mut requested) = wake_requested.lock() {
            *requested = true;
            condition.notify_one();
        }
    }
}

impl Drop for DesktopState {
    fn drop(&mut self) {
        self.video.thumbnails.stop();
        self.video.runtime.stop();
        self.midi_runtime_stop.store(true, Ordering::Relaxed);
        self.notify_midi_runtime();
        if let Ok(mut slot) = self.midi_runtime_thread.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
    }
}

pub struct DesktopSession {
    pub engine: AudioEngine,
    // Fields are `pub(super)` so the theme-split `impl DesktopSession` blocks in
    // sibling modules (state/automation_runtime.rs, …) can reach them. The
    // visibility stops at the `state` module boundary — nothing leaks outside.
    pub(super) transport_clock: TransportClock,
    pub song_dir: Option<PathBuf>,
    pub(super) song_file_path: Option<PathBuf>,
    pub(super) last_drift_sample: Option<TransportDriftSummary>,
    pub(super) last_runtime_pitch: Option<PitchPrepareSummary>,
    pub(super) last_source_readiness: Option<SourceReadinessSummary>,
    pub(super) last_transport_runtime_sync_at: Option<Instant>,
    pub(super) last_transport_pitch_sync_at: Option<Instant>,
    pub(super) last_native_scheduled_jump_executed_count: u64,
    /// Last `mixer_song_end_pause_count` seen from the native engine. When it
    /// moves, the mixer paused on a song end by itself ("pause at song end")
    /// and the Rust transport has to follow.
    pub(super) last_native_song_end_pause_count: u64,
    /// That song-end pause left the vamp between songs holding (click still
    /// going). Cleared by Play, Pause and Stop.
    pub(super) song_gap_vamp_holding: bool,
    /// The vamp loop currently programmed in the native scheduler, as
    /// `(start_seconds, end_seconds)` in source time.
    ///
    /// `schedule_jump_at_frame` cancels every live jump before enqueuing the new
    /// one, so re-sending an identical vamp loop on each `sync_position` tick
    /// opened a window where the audio block containing `trigger_frame` could be
    /// rendered while no jump was scheduled — the wrap then fell through to the
    /// tick-resolution Rust fallback instead of the sample-exact native path.
    /// Marker jumps never had this problem because they are scheduled once.
    pub(super) scheduled_native_vamp_loop: Option<(f64, f64)>,
    /// The loop the person just left. While the playhead keeps going from
    /// there, a cue inside it must not start the vamp again.
    pub(super) released_vamp: Option<ActiveVamp>,
    pub(super) automation: AutomationDocument,
    /// Set when the open session came from a reference package (plan
    /// `reference-mode`): `reference.json` in its folder. Turns on the guards
    /// in `reference_guard`. `None` in every normal session.
    pub reference: Option<libretracks_project::reference::ReferenceMeta>,
    /// Canciones de referencia dentro de esta sesión (`reference-regions.json`).
    /// Solo ellas son de solo lectura; ver `reference_guard::check_regions`.
    pub reference_regions: Vec<libretracks_project::reference::ReferenceRegion>,
    /// Redundancy (docs/plans/completed/redundancy step 04): every transport change
    /// leaves here as one intent, see `state/redundancy.rs`.
    pub(super) intents: redundancy::IntentBus,
    pub(super) pending_automation_jump: Option<PendingAutomationJump>,
    /// In-flight jobs without a terminal jump (pure mix/scene/wait sequences).
    pub(super) active_automation_job: Option<ActiveAutomationJob>,
    /// Per-cue fire count for this playback session (cue id → times fired).
    /// Session state only (never persisted); reset on stop and on seeking before
    /// a cue. Enforces `AutomationCue.max_runs` so loops can be bounded.
    pub(super) automation_run_counts: HashMap<String, u32>,
    /// In-progress volume/pan ramps from SetTrackMix actions with ramp_seconds.
    pub(super) active_mix_ramps: Vec<ActiveMixRamp>,
    /// Mix scenes engaged and the mix from before them (plan live-scenes).
    /// Live state like the vamp: never persisted, dropped with the session.
    pub(super) scene_latches: SceneLatches,
    /// The song the engaged scenes were last resolved against; when the
    /// playhead lands in another, they move there (D11, paso 06).
    pub(super) scene_song_region: Option<String>,
    /// Output port the timeline's MIDI tracks send to. Held here rather than
    /// threaded through `sync_position`, which has dozens of call sites; the
    /// manager is internally synchronised and cheap to clone as an `Arc`.
    /// `None` until `DesktopState` wires it at startup.
    pub(super) midi_output: Option<Arc<MidiOutputManager>>,
    /// `None` until `DesktopState` wires it, as `midi_output`.
    pub(super) runtime_waker: Option<RuntimeWaker>,
    /// Position the MIDI tracks have already been emitted up to. Events fire
    /// when they fall in `(midi_cursor_seconds, position]`.
    pub(super) midi_cursor_seconds: f64,
    /// Notes currently sounding, so their note-offs survive a jump.
    pub(super) active_midi_notes: Vec<ActiveMidiNote>,
    /// In-progress controller sweeps from `ControlCurve` events.
    pub(super) active_midi_curves: Vec<ActiveMidiCurve>,
    /// Where MIDI clips with a lead time start, given the pending jump (plan
    /// lead-time). Idle while no clip has a lead.
    pub(super) midi_lead_planner: libretracks_core::lead_plan::LeadPlanner,
    /// Lyrics sync (plan lyrics-sync): the MIDI thread's side of it.
    pub(crate) lyrics: lyrics_runtime::LyricsRuntime,
    /// Same for automation cues with a lead, which fire their actions from a
    /// walk of their own instead of the single armed-cue slot.
    pub(super) automation_lead_planner: libretracks_core::lead_plan::LeadPlanner,
    /// Position that walk has fired up to; actions fire in `(cursor, now]`.
    pub(super) automation_lead_cursor: f64,
    pub(super) project_revision: u64,
    /// Bumped when automation changes a track's mute/solo/volume/pan in the
    /// model. Separate from `project_revision` on purpose: automation is
    /// playback state, not an edit (no autosave, no undo), but the UI still
    /// has to refetch the mix or it keeps showing the pre-automation buttons.
    pub(super) mix_revision: u64,
    /// «Fade out y parar» in progress (see `fade_stop`).
    pub(super) fade_stop: Option<fade_stop::FadeStop>,
    /// «Fade in y reproducir» left the tracks ramping up from silence: every
    /// way out of playback puts the gain back at 1 (see `fade_stop`).
    pub(super) fade_in: bool,
    /// The fade out of a programmed jump (song/marker jump with "fade_out")
    /// already pulled the master down. If the jump never lands (cancelled,
    /// replaced, seek, stop) the gain has to go back to 1.
    pub(super) pending_jump_fade_started: bool,
    /// Lo que organizó la plantilla en el último drop de stems, para el
    /// toast. El comando lo recoge (`take`) y lo emite como evento.
    pub(crate) last_template_drop: Option<song_templates::TemplateDropSummary>,
    pub(super) undo_stack: Vec<history::HistoryEntry>,
    pub(super) redo_stack: Vec<history::HistoryEntry>,
    pub(super) live_history_anchor: Option<Song>,
    pub(super) transpose_history_group: Option<TransposeHistoryGroup>,
    pub(super) waveform_cache: WaveformMemoryCache,
    pub(super) perf_metrics: DesktopPerformanceMetrics,
    /// macOS security-scoped access to the open session's folder, held for as
    /// long as that session is loaded.
    ///
    /// Playback streams audio off disk as the playhead advances, so folder
    /// access must outlive the *load*, not end with it — otherwise every later
    /// read trips TCC and macOS prompts mid-playback. Replaced (and the old one
    /// dropped, releasing the grant) when another session is opened. `None` on
    /// every non-macOS target, where nothing gates folder reads.
    pub(super) folder_access: Option<crate::platform::macos_bookmarks::ScopedAccess>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TransposeHistoryTarget {
    Region(String),
    Track(String),
}

#[derive(Debug, Clone)]
pub(super) struct TransposeHistoryGroup {
    target: TransposeHistoryTarget,
    recorded_at: Instant,
}

#[derive(Debug, Clone)]
pub(super) struct PendingAutomationJump {
    pub(super) cue_id: String,
    pub(super) cue_name: String,
    /// View-space time the jump itself fires: cue.at_seconds + Σ pre-jump waits.
    pub(super) execute_at_seconds: f64,
    pub(super) target: AutomationJumpTarget,
    pub(super) mix_scene_id: Option<String>,
    pub(super) fade_out_seconds: Option<f64>,
    pub(super) fade_started: bool,
    /// Non-jump actions of the job, paired with their view-space fire time
    /// (cue.at_seconds + offset). Sorted by time; fired as the playhead crosses
    /// them. `fired_count` is how many have already run this pass.
    pub(super) timed_actions: Vec<(f64, AutomationAction)>,
    pub(super) fired_count: usize,
}

/// An in-flight job that has NO terminal jump (pure mix/scene/wait sequence).
/// Jobs with a jump are tracked via `pending_automation_jump` instead, since the
/// native jump scheduling already drives them.
#[derive(Debug, Clone)]
pub(super) struct ActiveAutomationJob {
    pub(super) cue_id: String,
    pub(super) timed_actions: Vec<(f64, AutomationAction)>,
    pub(super) fired_count: usize,
}

/// A volume/pan ramp in progress for a SetTrackMix action with `ramp_seconds`.
/// The runtime interpolates from the start value to the target across the ramp
/// window (stepped per transport tick), since the native engine only has
/// instantaneous SetTrackGain/SetTrackPan. Session state; cleared on stop/seek.
#[derive(Debug, Clone)]
pub(super) struct ActiveMixRamp {
    pub(super) track_id: String,
    pub(super) start_position_seconds: f64,
    pub(super) duration_seconds: f64,
    pub(super) volume: Option<(f64, f64)>, // (from, to)
    pub(super) pan: Option<(f64, f64)>,    // (from, to)
}

// A sounding MIDI note and an in-progress controller sweep. Defined in
// `libretracks_core::midi_schedule` (where the logic that produces them is
// tested) and re-exported by `midi_runtime` so the session fields below can
// name them without reaching into core here.
use midi_runtime::{ActiveMidiCurve, ActiveMidiNote};

#[derive(Debug, Default)]
pub(super) struct TransportClock {
    anchor_position_seconds: f64,
    anchor_started_at: Option<Instant>,
    last_seek_position_seconds: Option<f64>,
    last_start_position_seconds: Option<f64>,
    last_jump_position_seconds: Option<f64>,
    /// Copy of the anchor published outside the session lock, for the video
    /// runtime (it ticks at 100 Hz and must not compete for that lock).
    mirror: Arc<Mutex<TransportClockMirror>>,
}

/// The transport clock as the video runtime reads it: where it was anchored,
/// since when it runs, and a generation bumped on every discontinuity (start,
/// seek, jump, pause, stop) — but not on the small drift re-anchors.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct TransportClockMirror {
    pub anchor_position_seconds: f64,
    pub anchor_started_at: Option<Instant>,
    pub generation: u64,
    /// Next scheduled jump (marker, song or automation cue): when and where,
    /// in view seconds. Lets the video preload the landing frame.
    pub upcoming_jump: Option<(f64, f64)>,
    /// Active vamp (start, end) in view seconds: its end jumps to its start.
    pub vamp: Option<(f64, f64)>,
}

impl TransportClockMirror {
    pub fn running(&self) -> bool {
        self.anchor_started_at.is_some()
    }

    pub fn position_at(&self, now: Instant) -> f64 {
        let elapsed = self
            .anchor_started_at
            .map(|started| now.saturating_duration_since(started).as_secs_f64())
            .unwrap_or(0.0);
        (self.anchor_position_seconds + elapsed).max(0.0)
    }
}

impl Default for DesktopSession {
    fn default() -> Self {
        Self {
            engine: AudioEngine::default(),
            transport_clock: TransportClock::default(),
            song_dir: None,
            song_file_path: None,
            reference: None,
            reference_regions: Vec::new(),
            last_drift_sample: None,
            last_runtime_pitch: None,
            last_source_readiness: None,
            last_transport_runtime_sync_at: None,
            last_transport_pitch_sync_at: None,
            last_native_scheduled_jump_executed_count: 0,
            last_native_song_end_pause_count: 0,
            song_gap_vamp_holding: false,
            scheduled_native_vamp_loop: None,
            released_vamp: None,
            automation: AutomationDocument::default(),
            intents: redundancy::IntentBus::default(),
            pending_automation_jump: None,
            active_automation_job: None,
            automation_run_counts: HashMap::new(),
            active_mix_ramps: Vec::new(),
            scene_latches: SceneLatches::default(),
            scene_song_region: None,
            midi_output: None,
            runtime_waker: None,
            midi_cursor_seconds: 0.0,
            active_midi_notes: Vec::new(),
            active_midi_curves: Vec::new(),
            midi_lead_planner: Default::default(),
            lyrics: Default::default(),
            automation_lead_planner: Default::default(),
            automation_lead_cursor: 0.0,
            project_revision: 0,
            mix_revision: 0,
            fade_stop: None,
            fade_in: false,
            pending_jump_fade_started: false,
            last_template_drop: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            live_history_anchor: None,
            transpose_history_group: None,
            waveform_cache: WaveformMemoryCache::default(),
            perf_metrics: DesktopPerformanceMetrics::default(),
            folder_access: None,
        }
    }
}

impl WaveformGenerationQueue {
    pub fn enqueue(
        &self,
        app: AppHandle,
        song_dir: PathBuf,
        waveform_key: String,
    ) -> Result<(), DesktopError> {
        let job_key = waveform_job_key(&song_dir, &waveform_key);
        {
            let mut in_flight = self
                .in_flight
                .lock()
                .map_err(|_| DesktopError::StatePoisoned)?;
            if !in_flight.insert(job_key.clone()) {
                return Ok(());
            }
        }

        if self
            .sender
            .send(WaveformTask::Generate(WaveformJob {
                app,
                song_dir,
                waveform_key,
            }))
            .is_err()
        {
            if let Ok(mut in_flight) = self.in_flight.lock() {
                in_flight.remove(&job_key);
            }
            return Err(DesktopError::AudioCommand(
                "waveform generation worker is not available".into(),
            ));
        }

        Ok(())
    }

    /// Whether a prime pass for `song_dir` is worth building. Lets the caller
    /// skip cloning the whole Song (not free for a 25-stem session, and done
    /// under the session lock) when priming is already queued, running, or
    /// finished for this song.
    ///
    /// Cheap: one mutex over two small sets, no I/O.
    pub fn needs_prime(&self, song_dir: Option<&Path>) -> bool {
        let Some(song_dir) = song_dir else {
            return false;
        };
        let key = prime_job_key(song_dir);
        let queued = self
            .in_flight
            .lock()
            .map(|set| set.contains(&key))
            .unwrap_or(true);
        if queued {
            return false;
        }
        self.primed
            .lock()
            .map(|set| !set.contains(&key))
            .unwrap_or(true)
    }

    /// Queue a "prime the cache from the engine's same-pass peaks" pass for the
    /// whole song. Deduplicated per song dir: the frontend polls every ~600 ms
    /// while waveforms are missing, and without this every poll would queue
    /// another full pass behind the one already running.
    ///
    /// Errors are swallowed: priming is an optimisation, and its failure just
    /// means the normal per-key generation path does the work instead.
    pub fn enqueue_prime(&self, app: AppHandle, song_dir: PathBuf, song: Song) {
        let job_key = prime_job_key(&song_dir);
        {
            let Ok(mut in_flight) = self.in_flight.lock() else {
                return;
            };
            if !in_flight.insert(job_key.clone()) {
                return;
            }
        }

        if self
            .sender
            .send(WaveformTask::Prime {
                app,
                song_dir,
                song: Box::new(song),
            })
            .is_err()
        {
            if let Ok(mut in_flight) = self.in_flight.lock() {
                in_flight.remove(&job_key);
            }
        }
    }

    /// Number of jobs currently enqueued / in flight. Test-only: lets tests
    /// assert that a cache miss enqueued background work instead of decoding.
    #[cfg(test)]
    pub(crate) fn pending_count(&self) -> usize {
        self.in_flight.lock().map(|set| set.len()).unwrap_or(0)
    }
}

/// Waveform worker threads, scaled to the machine by the engine's own thread
/// policy (`WorkerRole::Waveform`) rather than a second rule that could drift
/// from it.
///
/// This queue used to run ONE worker, so waveforms were analysed strictly one
/// after another: 25 stems at ~260 ms each are ~7 s of sequential work, and the
/// last clip only started once the 24 before it had finished — which is what
/// made a multitrack import look stuck.
///
/// `LIBRETRACKS_WAVEFORM_WORKERS` overrides it for A/B testing.
fn waveform_worker_count() -> usize {
    if let Ok(raw) = std::env::var("LIBRETRACKS_WAVEFORM_WORKERS") {
        if let Ok(count) = raw.trim().parse::<usize>() {
            return count.clamp(1, 8);
        }
    }
    lt_audio_engine_v2::recommended_worker_threads(lt_audio_engine_v2::WorkerRole::Waveform)
}

impl Default for WaveformGenerationQueue {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel::<WaveformTask>();
        let in_flight = Arc::new(Mutex::new(HashSet::new()));
        let primed = Arc::new(Mutex::new(HashSet::new()));
        let audio: Arc<Mutex<Option<Arc<AudioController>>>> = Arc::new(Mutex::new(None));
        // Shared across workers: mpsc has a single consumer, so the receiver is
        // handed round under a mutex. Each worker holds it only long enough to
        // take one task, never across the analysis itself.
        let receiver = Arc::new(Mutex::new(receiver));

        let queue = Self {
            sender,
            in_flight,
            primed,
            audio,
        };

        for _ in 0..waveform_worker_count() {
            // A clone of the queue itself, because a Prime task queues the
            // per-source jobs it finds (and so needs the same dedup bookkeeping
            // any other caller uses). It also keeps a sender alive, so the
            // workers park on recv() for the life of the process rather than
            // exiting the moment the app drops its handle.
            let worker_queue = queue.clone();
            let worker_in_flight = Arc::clone(&queue.in_flight);
            let worker_primed = Arc::clone(&queue.primed);
            let worker_audio = Arc::clone(&queue.audio);
            let worker_receiver = Arc::clone(&receiver);
            thread::spawn(move || loop {
                let task = {
                    let Ok(receiver) = worker_receiver.lock() else {
                        return;
                    };
                    match receiver.recv() {
                        Ok(task) => task,
                        // Sender dropped: the app is shutting down.
                        Err(_) => return,
                    }
                };
                let audio = worker_audio.lock().ok().and_then(|g| g.clone());
                match task {
                    WaveformTask::Generate(job) => {
                        let job_key = waveform_job_key(&job.song_dir, &job.waveform_key);
                        process_waveform_job(job, audio.as_deref());
                        if let Ok(mut in_flight) = worker_in_flight.lock() {
                            in_flight.remove(&job_key);
                        }
                    }
                    WaveformTask::Prime {
                        app,
                        song_dir,
                        song,
                    } => {
                        // Dispatches one job per uncached source so the pool
                        // analyses them in parallel, each publishing as it
                        // finishes instead of all of them at the very end.
                        prime_waveforms_from_engine_peaks(
                            &app,
                            &song_dir,
                            &song,
                            &worker_queue,
                        );
                        let key = prime_job_key(&song_dir);
                        // Mark done BEFORE clearing in_flight: needs_prime()
                        // checks in_flight first, so this ordering leaves no
                        // window where the pass looks neither queued nor done
                        // and a redundant one slips through.
                        if let Ok(mut primed) = worker_primed.lock() {
                            primed.insert(key.clone());
                        }
                        if let Ok(mut in_flight) = worker_in_flight.lock() {
                            in_flight.remove(&key);
                        }
                    }
                }
            });
        }

        queue
    }
}

impl WaveformGenerationQueue {
    /// Give the worker the engine handle so it can reuse same-pass peaks
    /// (source_peaks) instead of re-decoding. Called once after DesktopState
    /// builds the shared AudioController.
    pub fn set_audio(&self, audio: Arc<AudioController>) {
        // Android's onTrimMemory arrives over JNI with no Tauri context, so the
        // controller has to be reachable without an AppHandle.
        #[cfg(target_os = "android")]
        crate::audio::engine::register_global_controller(&audio);

        if let Ok(mut slot) = self.audio.lock() {
            *slot = Some(audio);
        }
    }
}

#[cfg(test)]
impl WaveformGenerationQueue {
    /// Build a queue WITHOUT a draining worker, so enqueued jobs stay in
    /// `in_flight` for tests to inspect (otherwise the real worker removes the
    /// key as soon as it runs, racing the assertion). The receiver is leaked to
    /// keep the channel open.
    pub(crate) fn new_for_test() -> Self {
        let (sender, receiver) = mpsc::channel::<WaveformTask>();
        std::mem::forget(receiver);
        Self {
            sender,
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            primed: Arc::new(Mutex::new(HashSet::new())),
            audio: Arc::new(Mutex::new(None)),
        }
    }
}

/// Read where the user wants each song's tracks (the `song_track_layout`
/// setting). Falls back to the historical merging behaviour when the settings
/// store is unavailable (e.g. very early startup) so an import never silently
/// changes shape because a read failed.
pub(crate) fn song_import_track_mode(app: &AppHandle) -> SongImportTrackMode {
    app.try_state::<crate::infra::settings::AppSettingsStore>()
        .and_then(|store| store.current().ok())
        .map(|settings| settings.track_layout())
        .unwrap_or(SongImportTrackMode::MergeIntoExisting)
}

/// Con plantilla por defecto, las pistas de la canción que `imported` añadió a
/// `before` (la sesión antes de importar) se ordenan como si se hubieran
/// soltado sus stems. La canción nueva es la región que no estaba antes.
pub(super) fn organise_imported_with_template(
    before: &Song,
    imported: &mut Song,
    track_mode: SongImportTrackMode,
    audio: &AudioController,
) -> Result<(), DesktopError> {
    let previous_regions: HashSet<&str> = before.regions.iter().map(|r| r.id.as_str()).collect();
    let Some(region_id) = imported
        .regions
        .iter()
        .find(|region| !previous_regions.contains(region.id.as_str()))
        .map(|region| region.id.clone())
    else {
        return Ok(());
    };
    let previous_tracks: HashSet<String> = before.tracks.iter().map(|t| t.id.clone()).collect();
    song_templates::organise_imported_song(
        imported,
        &previous_tracks,
        &region_id,
        track_mode,
        audio,
    )?;
    Ok(())
}

fn waveform_job_key(song_dir: &Path, waveform_key: &str) -> String {
    format!("{}\n{waveform_key}", song_dir.to_string_lossy())
}

/// Dedup key for a whole-song prime pass. The `\u{0}prime` suffix cannot
/// collide with a waveform key (those are file paths).
fn prime_job_key(song_dir: &Path) -> String {
    format!("{}\u{0}prime", song_dir.to_string_lossy())
}

pub(super) fn unique_waveform_keys(song: &Song) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut keys = Vec::new();
    for clip in &song.clips {
        let key = waveform_key_for_file_path(&clip.file_path);
        if seen.insert(key.clone()) {
            keys.push(key);
        }
    }
    keys
}

/// Buckets a progress summary is downsampled to before crossing the IPC
/// boundary. The full-resolution base LOD of a 5-minute stem is ~52 000 buckets
/// — about 1 MB of base64 per event, many times a second, per file being
/// analysed. A coarse level is all the progressive paint needs (the final
/// `waveform:ready` carries the real resolution moments later): 512 buckets is
/// already about one per pixel of a full-width clip, and it keeps each event to
/// a few KB regardless of how long the file is.
const WAVEFORM_PROGRESS_BUCKETS: usize = 512;

/// Build a partial summary from the peaks analysed so far.
///
/// The summary always spans the WHOLE source, zero-filled past
/// `analyzed_frames`: the renderer maps peaks onto a clip by ratio over the
/// array length, so a short array would be stretched across the full clip and
/// draw the wrong shape. The zero tail reads as silence, and the returned
/// `analyzed_seconds` tells the renderer where the real data stops so it can
/// mark the rest as still-analysing.
///
/// Returns None when the decoder has not reported enough to place the peaks
/// (no sample rate, or an unknown total duration).
fn progress_summary_from_peaks(
    progress: &lt_audio_engine_v2::SourcePeaksProgress,
    source_path: &Path,
) -> Option<(WaveformSummary, f64)> {
    let sample_rate = progress.sample_rate;
    let total_frames = u64::try_from(progress.total_frames.max(0)).unwrap_or(0);
    if sample_rate == 0 || total_frames == 0 || progress.min_peaks.is_empty() {
        return None;
    }

    let spanned = downsample_peaks_over_span(
        &progress.min_peaks,
        &progress.max_peaks,
        &progress.min_peaks_right,
        &progress.max_peaks_right,
        progress.resolution_frames.max(1),
        total_frames,
        WAVEFORM_PROGRESS_BUCKETS,
    )?;

    let summary = waveform_summary_from_channel_peaks(
        sample_rate,
        total_frames,
        spanned.resolution_frames,
        spanned.min_peaks,
        spanned.max_peaks,
        spanned.min_peaks_right,
        spanned.max_peaks_right,
        source_path,
    )
    .ok()?;
    let analyzed_seconds = progress.analyzed_frames.max(0) as f64 / f64::from(sample_rate);
    Some((summary, analyzed_seconds))
}

/// Emit one `waveform:progress` event for the peaks analysed so far. Failure is
/// silent by design: progress is cosmetic, and the finished `waveform:ready`
/// always follows.
fn emit_waveform_progress(
    app: &AppHandle,
    song_dir: &Path,
    waveform_key: &str,
    source_path: &Path,
    progress: &lt_audio_engine_v2::SourcePeaksProgress,
) {
    let Some((summary, analyzed_seconds)) = progress_summary_from_peaks(progress, source_path)
    else {
        return;
    };
    if crate::infra::waveform_diag::is_enabled() {
        crate::infra::waveform_diag::log(format!(
            "      progress({waveform_key}) {analyzed_seconds:.2}s / {:.2}s",
            summary.duration_seconds
        ));
    }
    let _ = app.emit(
        WAVEFORM_PROGRESS_EVENT,
        WaveformProgressEvent {
            song_dir: song_dir.to_string_lossy().replace('\\', "/"),
            waveform_key: waveform_key.to_string(),
            analyzed_seconds,
            duration_seconds: summary.duration_seconds,
            summary: partial_waveform_summary_to_dto(waveform_key, &summary, analyzed_seconds),
        },
    );
}

/// Generate a waveform with the native decoder stack (FFmpeg/libav for
/// compressed formats, native fast paths where available) and write it to the
/// global on-disk cache. This is independent of playback session state, so it
/// is safe to call from the background waveform worker.
fn generate_native_waveform(
    song_dir: &Path,
    waveform_key: &str,
    progress_app: Option<&AppHandle>,
) -> Result<WaveformSummary, DesktopError> {
    let source_path = resolve_audio_file_path(song_dir, waveform_key);
    let source_path_string = source_path.to_string_lossy().to_string();
    // With an AppHandle the analysis reports partial peaks as it reads, so the
    // clip paints in pieces instead of sitting on "analyzing" until the whole
    // file is done. Without one (tests, paths with no UI to notify) it is the
    // same single-pass analysis as before.
    let peaks = match progress_app {
        Some(app) => {
            let mut on_progress = |progress: lt_audio_engine_v2::SourcePeaksProgress| {
                emit_waveform_progress(app, song_dir, waveform_key, &source_path, &progress);
            };
            lt_audio_engine_v2::file_peaks_progressive(
                &source_path_string,
                ENGINE_WAVEFORM_RESOLUTION_FRAMES,
                &mut on_progress,
            )
        }
        None => {
            lt_audio_engine_v2::file_peaks(&source_path_string, ENGINE_WAVEFORM_RESOLUTION_FRAMES)
        }
    }
    .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
    let duration_frames = u64::try_from(peaks.duration_frames.max(0)).unwrap_or(0);
    let summary = waveform_summary_from_channel_peaks(
        peaks.sample_rate,
        duration_frames,
        peaks.resolution_frames,
        peaks.min_peaks,
        peaks.max_peaks,
        peaks.min_peaks_right,
        peaks.max_peaks_right,
        &source_path,
    )?;
    write_global_waveform(&decoding_cache_root(), &source_path, &summary)?;
    Ok(summary)
}

/// Queue one job per source of a song that has no waveform on disk yet.
///
/// This used to analyse all of them here, inline, in the order they appear —
/// one file at a time, publishing nothing until the last one was done. For a
/// 25-stem import that is several seconds during which the timeline shows only
/// "ANALYZING WAVEFORM..." on every clip, which is indistinguishable, while you
/// are waiting, from the app having hung.
///
/// Dispatching instead means the worker pool picks the sources up in parallel,
/// each publishing its own waveform (and its partial peaks along the way) as
/// soon as it has one. The per-source work itself is unchanged and still lives
/// in `process_waveform_job`, which already knows to prefer the peaks the
/// engine's own decode produces over re-reading the file.
///
/// Sources already cached are skipped rather than queued: the frontend asks for
/// those through `get_waveform_summaries`, and re-publishing them here would put
/// a full-resolution summary per clip back over the IPC boundary for nothing.
fn prime_waveforms_from_engine_peaks(
    app: &AppHandle,
    song_dir: &Path,
    song: &Song,
    jobs: &WaveformGenerationQueue,
) {
    use crate::infra::waveform_diag as diag;

    let cache_root = decoding_cache_root();
    let keys = unique_waveform_keys(song);
    let _span = diag::Span::new(format!(
        "    prime_waveforms_from_engine_peaks(sources={})",
        keys.len()
    ));
    let mut cache_hits = 0usize;
    let mut queued = 0usize;

    for key in keys {
        if load_global_waveform(&cache_root, song_dir, Path::new(&key)).is_ok() {
            cache_hits += 1;
            continue;
        }
        if jobs
            .enqueue(app.clone(), song_dir.to_path_buf(), key.clone())
            .is_ok()
        {
            queued += 1;
        }
    }

    if diag::is_enabled() {
        diag::log(format!(
            "    prime summary: {cache_hits} cache hits, {queued} queued for analysis"
        ));
    }
}

/// Build a waveform summary for one source from the engine's same-pass peaks
/// (no re-decode). Returns None if the engine doesn't have the source yet or
/// has no peaks — the caller then falls back to the full decode. Also writes
/// the global cache so subsequent requests hit it.
fn waveform_from_engine_peaks(
    song_dir: &Path,
    waveform_key: &str,
    audio: Option<&AudioController>,
) -> Option<WaveformSummary> {
    let audio = audio?;
    let source_path = resolve_audio_file_path(song_dir, waveform_key);
    let source_id = source_path.to_string_lossy().to_string();
    let peaks = audio.source_peaks(&source_id, ENGINE_WAVEFORM_RESOLUTION_FRAMES)?;
    let duration_frames = u64::try_from(peaks.duration_frames.max(0)).unwrap_or(0);
    if duration_frames == 0 {
        return None;
    }
    // R5: a source still streaming reports its duration but no peaks yet (the
    // same-pass peaks are published atomically at decode end). Treat empty peaks
    // as not-ready so we don't cache a blank/half waveform — the caller polls.
    if peaks.max_peaks.is_empty() {
        return None;
    }
    let summary = waveform_summary_from_channel_peaks(
        peaks.sample_rate,
        duration_frames,
        peaks.resolution_frames,
        peaks.min_peaks,
        peaks.max_peaks,
        peaks.min_peaks_right,
        peaks.max_peaks_right,
        &source_path,
    )
    .ok()?;
    let _ = write_global_waveform(&decoding_cache_root(), &source_path, &summary);
    Some(summary)
}

fn process_waveform_job(job: WaveformJob, audio: Option<&AudioController>) {
    let WaveformJob {
        app,
        song_dir,
        waveform_key,
    } = job;

    // There is ONE worker thread draining this queue, so jobs are strictly
    // sequential: a slow job delays every one behind it. Timing each job shows
    // whether the backlog is a few slow ones or uniformly slow work.
    let _job_span =
        crate::infra::waveform_diag::Span::new(format!("worker job({waveform_key})"));
    crate::infra::waveform_diag::note_job_started();

    // 1) Disk cache. 2) Same-pass peaks from the engine (NO re-decode — the
    // streaming decode already computed them). 3) Full re-decode (file_peaks),
    // the expensive fallback only for sources the engine doesn't have (e.g. a
    // library file not in the session). 4) Symphonia, last resort.
    let cache_root = decoding_cache_root();
    // If the engine has this source (decoding or done) we must NOT re-decode for
    // the waveform — its streaming pass produces the peaks. If they're not ready
    // yet, bail (the frontend re-requests; in_flight is cleared when this job
    // returns, so a later poll retries and eventually hits the engine peaks).
    let engine_has_source = audio
        .map(|a| {
            let id = resolve_audio_file_path(&song_dir, &waveform_key)
                .to_string_lossy()
                .to_string();
            a.source_is_known(&id)
        })
        .unwrap_or(false);

    // When the engine is decoding this source, POLL for its same-pass peaks
    // here (this is a background thread) instead of bailing — otherwise the
    // frontend's one-shot "analyzing" request never gets a waveform and spins
    // forever. The streaming decode finishes within seconds; cap the wait so a
    // stuck/failed source eventually falls through to the file_peaks path.
    // Only wait for peaks the engine will actually produce. A source streamed in
    // place (a WAV already at the device rate) never decodes, so it has no
    // same-pass peaks and never will — polling for them is pure delay before the
    // full decode below runs anyway. A field log showed all 25 stems of a WAV
    // multitrack burning the whole poll budget and then decoding regardless:
    // ~10 s of dead waiting, and 10 s of CPU contending with playback.
    //
    // The waveform still gets generated either way; only the wait disappears.
    let engine_will_publish = engine_has_source
        && audio
            .map(|a| {
                let id = resolve_audio_file_path(&song_dir, &waveform_key)
                    .to_string_lossy()
                    .to_string();
                a.source_will_publish_peaks(&id)
            })
            .unwrap_or(false);

    let engine_peaks = if engine_will_publish {
        // A decoding source publishes its peaks at the end of the decode, so
        // waiting briefly here is worth it: it saves a second full pass over
        // the file. The cap keeps a stuck decode from stalling the queue.
        let poll_span = crate::infra::waveform_diag::Span::slow_only(
            format!("  worker poll for engine peaks({waveform_key})"),
            200,
        );
        let mut got = waveform_from_engine_peaks(&song_dir, &waveform_key, audio);
        const POLL_MS: u64 = 100;
        // Was 120_000. That ceiling assumed a streaming decode was in flight and
        // would publish its same-pass peaks "within seconds". A native WAV takes
        // try_install_native_file, which registers the source WITHOUT decoding,
        // so its peaks arrive only when something else computes them — measured
        // waits of 9.2 s and 9.3 s, and in the worst case the full two minutes.
        //
        // Falling through to generate_native_waveform costs ~260 ms per stem
        // (bench_waveform_peaks), so waiting longer than that is never a win:
        // cap the wait and let the fallback do the work.
        const MAX_WAIT_MS: u64 = 400;
        // Measure ELAPSED time, not the sum of the sleeps. Each iteration also
        // calls waveform_from_engine_peaks, which takes the engine state lock —
        // cheap when idle, but contended on a busy machine. Counting only sleeps
        // made the cap meaningless there: a field log from a 4-core PC showed
        // polls of 887-1218 ms against a nominal 400 ms budget, because the four
        // lock acquisitions cost more than the four sleeps.
        let poll_started = Instant::now();
        while got.is_none() && (poll_started.elapsed().as_millis() as u64) < MAX_WAIT_MS {
            // Stop early if the source vanished (session changed / removed).
            let still_known = audio
                .map(|a| {
                    let id = resolve_audio_file_path(&song_dir, &waveform_key)
                        .to_string_lossy()
                        .to_string();
                    a.source_is_known(&id)
                })
                .unwrap_or(false);
            if !still_known {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(POLL_MS));
            got = waveform_from_engine_peaks(&song_dir, &waveform_key, audio);
        }
        let waited_ms = poll_started.elapsed().as_millis() as u64;
        drop(poll_span);
        if crate::infra::waveform_diag::is_enabled() && got.is_none() && waited_ms > 0 {
            crate::infra::waveform_diag::log(format!(
                "  !! gave up after {waited_ms}ms polling for engine peaks({waveform_key}) \
                 — engine knows the source but never produced peaks"
            ));
        }
        got
    } else {
        // The engine will NEVER hand over peaks for this source: it streams the
        // file in place (a native WAV at the device rate) or reinstalled a PCM
        // cache, so no decode runs and nothing computes them as a side effect.
        //
        // Asking `source_peaks` anyway does not fail — it goes and analyses the
        // whole file itself, in one blocking call, and returns a finished
        // result. That is the same work `generate_native_waveform` does below,
        // except done silently: the waveform can only appear complete or not at
        // all. It is exactly why a native-WAV multitrack still showed a static
        // "analyzing" label and then snapped to a full waveform.
        //
        // So don't ask. Let the progressive path do the work and report partial
        // peaks while it reads.
        None
    };

    let summary = match load_global_waveform(&cache_root, &song_dir, Path::new(&waveform_key)) {
        Ok(summary) => Some(summary),
        Err(_) if engine_peaks.is_some() => engine_peaks,
        Err(cache_error) => match {
            // A full read of the file just to draw its waveform (~260 ms per
            // 200 MB stem, measured). This is also the ONLY route that reports
            // partial peaks as it goes, so the clip paints in pieces — every
            // other route can only produce a finished waveform.
            let _span = crate::infra::waveform_diag::Span::new(format!(
                "  generate_native_waveform({waveform_key}) FULL DECODE (progressive)"
            ));
            generate_native_waveform(&song_dir, &waveform_key, Some(&app))
        } {
            Ok(summary) => Some(summary),
            Err(native_error) => {
                match load_or_generate_global_waveform(
                    &cache_root,
                    &song_dir,
                    Path::new(&waveform_key),
                ) {
                    Ok(summary) => Some(summary),
                    Err(symphonia_error) => {
                        eprintln!(
                            "[libretracks-waveform] failed to generate waveform for {}: \
                             cache={cache_error} native={native_error} symphonia={symphonia_error}",
                            waveform_key
                        );
                        None
                    }
                }
            }
        },
    };

    if let Some(summary) = summary {
        let dto = waveform_summary_to_dto(&waveform_key, &summary);
        emit_waveform_ready(&app, &song_dir, &waveform_key, dto);
    }
}

fn emit_waveform_ready(
    app: &AppHandle,
    song_dir: &Path,
    waveform_key: &str,
    summary: WaveformSummaryDto,
) {
    let payload = WaveformReadyEvent {
        song_dir: song_dir.to_string_lossy().replace('\\', "/"),
        waveform_key: waveform_key.to_string(),
        summary,
    };
    if let Err(error) = app.emit(WAVEFORM_READY_EVENT, payload) {
        eprintln!("[libretracks-waveform] failed to emit waveform ready event: {error}");
    }
}

impl TransportClock {
    fn current_position(&self, playback_state: PlaybackState) -> f64 {
        let unclamped_position = if playback_state == PlaybackState::Playing {
            self.anchor_position_seconds + self.elapsed_since_anchor()
        } else {
            self.anchor_position_seconds
        };

        unclamped_position.max(0.0)
    }

    fn elapsed_since_anchor(&self) -> f64 {
        self.anchor_started_at
            .map(|started_at| started_at.elapsed().as_secs_f64())
            .unwrap_or(0.0)
    }

    /// Publish the anchor to the mirror; `discontinuity` bumps its generation.
    fn publish(&self, discontinuity: bool) {
        if let Ok(mut mirror) = self.mirror.lock() {
            mirror.anchor_position_seconds = self.anchor_position_seconds;
            mirror.anchor_started_at = self.anchor_started_at;
            if discontinuity {
                mirror.generation = mirror.generation.wrapping_add(1);
            }
        }
    }

    pub(super) fn mirror(&self) -> Arc<Mutex<TransportClockMirror>> {
        Arc::clone(&self.mirror)
    }

    /// Publish the scheduled jump and vamp (view seconds) for the video.
    pub(super) fn publish_schedule(&self, upcoming_jump: Option<(f64, f64)>, vamp: Option<(f64, f64)>) {
        if let Ok(mut mirror) = self.mirror.lock() {
            mirror.upcoming_jump = upcoming_jump;
            mirror.vamp = vamp;
        }
    }

    fn start_from(&mut self, position_seconds: f64) {
        self.anchor_position_seconds = position_seconds.max(0.0);
        self.anchor_started_at = Some(Instant::now());
        self.last_start_position_seconds = Some(self.anchor_position_seconds);
        self.publish(true);
    }

    fn reanchor_playing(&mut self, position_seconds: f64) {
        self.anchor_position_seconds = position_seconds.max(0.0);
        self.anchor_started_at = Some(Instant::now());
        self.publish(false);
    }

    fn note_jump_while_playing(&mut self, position_seconds: f64) {
        self.last_jump_position_seconds = Some(position_seconds.max(0.0));
        self.reanchor_playing(position_seconds);
        self.publish(true);
    }

    fn pause_at(&mut self, position_seconds: f64) {
        self.anchor_position_seconds = position_seconds.max(0.0);
        self.anchor_started_at = None;
        self.publish(true);
    }

    fn seek_to(&mut self, position_seconds: f64) {
        self.anchor_position_seconds = position_seconds.max(0.0);
        self.anchor_started_at = None;
        self.last_seek_position_seconds = Some(self.anchor_position_seconds);
        self.publish(true);
    }

    fn seek_while_playing(&mut self, position_seconds: f64) {
        self.anchor_position_seconds = position_seconds.max(0.0);
        self.anchor_started_at = Some(Instant::now());
        self.last_seek_position_seconds = Some(self.anchor_position_seconds);
        self.publish(true);
    }

    fn stop(&mut self) {
        self.anchor_position_seconds = 0.0;
        self.anchor_started_at = None;
        self.publish(true);
    }

    fn summary(&self) -> TransportClockSummary {
        TransportClockSummary {
            anchor_position_seconds: self.anchor_position_seconds,
            playback_rate: 1.0,
            running: self.anchor_started_at.is_some(),
            last_seek_position_seconds: self.last_seek_position_seconds,
            last_start_position_seconds: self.last_start_position_seconds,
            last_jump_position_seconds: self.last_jump_position_seconds,
        }
    }
}

fn timeline_seconds_to_view(song: Option<&Song>, seconds: f64) -> f64 {
    song.map(|song| warp_timeline_seconds_at(song, seconds))
        .unwrap_or(seconds)
}

fn timeline_playback_rate_to_view(song: Option<&Song>, source_seconds: f64) -> f64 {
    let Some(song) = song else {
        return 1.0;
    };

    if !source_seconds.is_finite() {
        return 1.0;
    }

    let active_region = song
        .regions
        .iter()
        .filter(|region| {
            region.start_seconds.is_finite()
                && region.end_seconds.is_finite()
                && source_seconds >= region.start_seconds
                && source_seconds < region.end_seconds
        })
        .max_by(|left, right| {
            left.start_seconds
                .partial_cmp(&right.start_seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

    let Some(region) = active_region else {
        return 1.0;
    };

    let ratio = if region.warp_enabled {
        region_warp_ratio_in_song(region, song)
    } else if region.transpose_semitones != 0 {
        semitones_to_pitch_scale(region.transpose_semitones)
    } else {
        1.0
    };

    if ratio.is_finite() && ratio > 0.0 {
        1.0 / ratio
    } else {
        1.0
    }
}

fn optional_timeline_seconds_to_view(song: Option<&Song>, seconds: Option<f64>) -> Option<f64> {
    seconds.map(|seconds| timeline_seconds_to_view(song, seconds))
}

fn transport_clock_summary_to_view(
    song: Option<&Song>,
    summary: TransportClockSummary,
) -> TransportClockSummary {
    let source_anchor_position_seconds = summary.anchor_position_seconds;
    TransportClockSummary {
        anchor_position_seconds: timeline_seconds_to_view(song, source_anchor_position_seconds),
        playback_rate: timeline_playback_rate_to_view(song, source_anchor_position_seconds),
        running: summary.running,
        last_seek_position_seconds: optional_timeline_seconds_to_view(
            song,
            summary.last_seek_position_seconds,
        ),
        last_start_position_seconds: optional_timeline_seconds_to_view(
            song,
            summary.last_start_position_seconds,
        ),
        last_jump_position_seconds: optional_timeline_seconds_to_view(
            song,
            summary.last_jump_position_seconds,
        ),
    }
}

fn transport_drift_summary_to_view(
    song: Option<&Song>,
    sample: TransportDriftSummary,
) -> TransportDriftSummary {
    let transport_position_seconds =
        timeline_seconds_to_view(song, sample.transport_position_seconds);
    let engine_position_seconds = timeline_seconds_to_view(song, sample.engine_position_seconds);
    let runtime_estimated_position_seconds = sample.runtime_estimated_position_seconds;
    let transport_minus_engine_seconds = transport_position_seconds - engine_position_seconds;
    let runtime_minus_transport_seconds = runtime_estimated_position_seconds
        .map(|runtime_position| runtime_position - transport_position_seconds);
    let runtime_minus_engine_seconds = runtime_estimated_position_seconds
        .map(|runtime_position| runtime_position - engine_position_seconds);
    let mut max_observed_delta_seconds = transport_minus_engine_seconds.abs();
    if let Some(delta) = runtime_minus_transport_seconds {
        max_observed_delta_seconds = max_observed_delta_seconds.max(delta.abs());
    }
    if let Some(delta) = runtime_minus_engine_seconds {
        max_observed_delta_seconds = max_observed_delta_seconds.max(delta.abs());
    }

    TransportDriftSummary {
        event: sample.event,
        transport_position_seconds,
        engine_position_seconds,
        runtime_estimated_position_seconds,
        runtime_running: sample.runtime_running,
        transport_minus_engine_seconds,
        runtime_minus_transport_seconds,
        runtime_minus_engine_seconds,
        max_observed_delta_seconds,
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateClipRequest {
    pub track_id: String,
    pub file_path: String,
    pub timeline_start_seconds: f64,
}

/// Drop request from the compact view's song column: an audio file with no
/// associated track. The state layer creates an auto track per file
/// (`auto_created = true`) with the file stem as the track name.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateClipWithAutoTrackRequest {
    pub file_path: String,
    pub timeline_start_seconds: f64,
}

/// Drop request when dragging library assets onto the timeline: each asset
/// becomes a persistent audio track (`auto_created = false`) with the given
/// `track_name`, plus a clip pointing at it. Unlike the per-asset
/// create_track + create_clip loop this once was, the whole batch is one
/// `persist_song_update` / `LoadSession` — so dropping N assets onto a song
/// that already holds M clips costs one rebuild, not N rebuilds of a song that
/// grows M..M+N (which made the *second* batch drop visibly progressive).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAudioTrackWithClipRequest {
    pub track_name: String,
    pub file_path: String,
    pub timeline_start_seconds: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipMoveRequest {
    pub clip_id: String,
    pub timeline_start_seconds: f64,
    /// Optional destination track. When present, the clip is reassigned to
    /// this track as part of the same move (dragging a clip vertically onto
    /// another lane). `None` keeps the clip on its current track. The target
    /// must exist and must not be a folder track.
    #[serde(default)]
    pub target_track_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct DesktopPerformanceMetrics {
    copy_millis: u128,
    wav_analysis_millis: u128,
    waveform_write_millis: u128,
    song_save_millis: u128,
    transport_snapshot_build_millis: u128,
    song_view_build_millis: u128,
    waveform_cache_hits: u64,
    waveform_cache_misses: u64,
    transport_snapshot_bytes: usize,
    song_view_bytes: usize,
    last_react_render_millis: f64,
    /// Last `song_view_with_options`: building the view, and serializing it
    /// only to count its bytes (network sessions bench, plan song-patches/01).
    song_view_build_micros: u128,
    song_view_count_micros: u128,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WaveformMemoryCache {
    song_dir: Option<PathBuf>,
    entries: HashMap<String, CachedWaveformSummary>,
}

#[derive(Debug, Clone)]
struct CachedWaveformSummary {
    token: WaveformCacheToken,
    summary: WaveformSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WaveformCacheToken {
    audio_size: u64,
    audio_modified_millis: u128,
    waveform_size: u64,
    waveform_modified_millis: u128,
}

/// Qué hay que hacer con el motor cuando cambian los ajustes de audio.
///
/// Pura a propósito. La parte cara de `update_audio_settings` no es decidir si
/// reabrir el dispositivo, sino el `return` temprano de "esto no le importa al
/// motor": un ajuste que no aparezca aquí se persiste en disco y sólo llega al
/// motor en el siguiente arranque, que es exactamente lo que le pasó al
/// interruptor de multinúcleo. Y ese camino no se puede probar a través de
/// `AudioController`, porque tocarlo abre un dispositivo de audio real.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AudioSettingsChangePlan {
    /// Hay que mandar los ajustes al motor (`apply_settings`).
    pub apply: bool,
    /// Además hay que reabrir el stream. Caro: segundos en DirectSound, y corta
    /// el audio, así que sólo para lo que de verdad toca el dispositivo.
    pub rebuild_stream: bool,
}

pub(crate) fn plan_audio_settings_change(
    previous: &AppSettings,
    next: &AppSettings,
) -> AudioSettingsChangePlan {
    let device_changed = previous.selected_output_device != next.selected_output_device
        || previous.selected_audio_backend != next.selected_audio_backend
        || previous.selected_output_device_id != next.selected_output_device_id
        || previous.selected_output_device_name != next.selected_output_device_name
        || previous.output_sample_rate != next.output_sample_rate
        || previous.output_buffer_size != next.output_buffer_size
        || previous.output_sample_format != next.output_sample_format
        || previous.output_channel_mapping != next.output_channel_mapping
        || previous.low_latency_output != next.low_latency_output;
    let output_channels_changed = previous.enabled_output_channels != next.enabled_output_channels;

    // El pool de render se cambia entre bloques, sin reabrir nada: va en `apply`
    // pero NUNCA en `rebuild_stream`, o tocar el interruptor cortaría el audio.
    let render_threads_changed =
        previous.audio_single_thread_render != next.audio_single_thread_render;

    // Which outputs the Master and Monitor buses use: the mixer reorders its
    // channels between blocks, the open device stays as it is.
    let bus_outputs_changed = previous.master_output != next.master_output
        || previous.monitor_output != next.monitor_output;

    let midi_changed = previous.selected_midi_device != next.selected_midi_device;
    let metronome_changed = previous.metronome_enabled != next.metronome_enabled
        || (previous.metronome_volume - next.metronome_volume).abs() > f64::EPSILON
        || previous.metronome_output != next.metronome_output
        || previous.metronome_accent_enabled != next.metronome_accent_enabled
        || previous.metronome_compound_accents != next.metronome_compound_accents
        || previous.metronome_accent_preset != next.metronome_accent_preset
        || previous.metronome_beat_preset != next.metronome_beat_preset
        || (previous.metronome_accent_pitch - next.metronome_accent_pitch).abs() > f32::EPSILON
        || (previous.metronome_beat_pitch - next.metronome_beat_pitch).abs() > f32::EPSILON
        || previous.metronome_subdivision != next.metronome_subdivision
        || previous.metronome_subdivision_preset != next.metronome_subdivision_preset
        || (previous.metronome_subdivision_pitch - next.metronome_subdivision_pitch).abs()
            > f32::EPSILON
        || (previous.metronome_subdivision_gain - next.metronome_subdivision_gain).abs()
            > f32::EPSILON;
    let voice_guide_changed = previous.voice_guide_enabled != next.voice_guide_enabled
        || previous.voice_guide_output != next.voice_guide_output
        || (previous.voice_guide_volume - next.voice_guide_volume).abs() > f64::EPSILON
        || previous.voice_guide_lead_bars != next.voice_guide_lead_bars
        || previous.voice_guide_count_in_enabled != next.voice_guide_count_in_enabled
        || previous.voice_guide_count_style != next.voice_guide_count_style
        || previous.voice_guide_jumps_only != next.voice_guide_jumps_only;

    // Pure mixer flags (pause at song end, vamp between songs, meter point),
    // flipped between blocks: go to the engine, never reopen the stream.
    let pause_at_song_end_changed = previous.pause_at_song_end != next.pause_at_song_end
        || previous.vamp_between_songs != next.vamp_between_songs
        || previous.track_meter_mode != next.track_meter_mode
        || previous.crossfade_short_mode != next.crossfade_short_mode;

    AudioSettingsChangePlan {
        apply: device_changed
            || output_channels_changed
            || render_threads_changed
            || bus_outputs_changed
            || pause_at_song_end_changed
            || midi_changed
            || metronome_changed
            || voice_guide_changed,
        rebuild_stream: device_changed || output_channels_changed,
    }
}

impl DesktopSession {
    /// Import a set of already-picked audio files into the library, emitting
    /// progress events as it goes. The native file dialog is opened by the
    /// caller on the main thread; this runs on a worker thread so the heavy
    /// decode/persist work does not block the macOS run loop and freeze the
    /// window (see `start_import_library_assets_from_dialog`).
    #[cfg_attr(not(test), allow(dead_code))]
    fn import_audio_files_into_current_song(
        &mut self,
        files: &[PathBuf],
        audio: &AudioController,
        mut on_progress: impl FnMut(u8, String),
    ) -> Result<TransportSnapshot, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let updated_song = append_wav_files_to_song(&song_dir, &song, files, &mut on_progress)?;
        self.record_import_metrics(&updated_song.metrics);
        self.persist_song_update(
            updated_song.song,
            audio,
            AudioChangeImpact::StructureRebuild,
            true,
        )?;
        Ok(self.snapshot())
    }

    pub fn song_view(&mut self) -> Result<Option<SongView>, DesktopError> {
        self.song_view_with_options(true)
    }

    /// Build the song view with optional inclusion of waveforms. Waveform LODs
    /// encoded as base64 dominate the SongView payload (~27 MB for 33 clips of
    /// multitrack church audio); skipping them when the caller doesn't need a
    /// fresh copy collapses the IPC round-trip from ~4s to ~50ms for mutations
    /// that don't touch clip audio (transpose, gain, mute, solo, region rename
    /// — none of these change the peaks). The frontend keeps the previously
    /// hydrated waveforms in its local cache.
    /// Microseconds the last song view took to build, and to serialize once
    /// only to count its bytes.
    pub(crate) fn last_song_view_micros(&self) -> (u128, u128) {
        (
            self.perf_metrics.song_view_build_micros,
            self.perf_metrics.song_view_count_micros,
        )
    }

    pub fn song_view_with_options(
        &mut self,
        include_waveforms: bool,
    ) -> Result<Option<SongView>, DesktopError> {
        let started_at = Instant::now();
        let song_view = self.engine.song().map(|song| {
            let mut view = song_to_view(
                song,
                &self.automation,
                &self.automation_run_counts,
                &self.waveform_cache,
                self.project_revision,
                self.song_dir.as_deref(),
                include_waveforms,
            );
            view.reference = self.reference.clone();
            view.reference_regions = self.reference_regions.clone();
            view
        });
        let build_micros = started_at.elapsed().as_micros();
        let build_ms = build_micros / 1000;
        let serialize_started = Instant::now();
        // Serializing only to count bytes is a full extra pass over the view
        // (and over ~27 MB of peaks when the UI asks with waveforms), and the
        // caller serializes it again anyway. Only the debug log reads it.
        let debug_log = jump_debug_logging_enabled();
        let bytes = if debug_log {
            song_view
                .as_ref()
                .map(|view| to_vec(view).map(|bytes| bytes.len()))
                .transpose()
                .map_err(|error| DesktopError::AudioCommand(error.to_string()))?
                .unwrap_or(0)
        } else {
            0
        };
        let count_micros = serialize_started.elapsed().as_micros();
        let serialize_ms = count_micros / 1000;
        self.perf_metrics.song_view_build_micros = build_micros;
        self.perf_metrics.song_view_count_micros = count_micros;
        self.perf_metrics.song_view_build_millis = build_ms;
        self.perf_metrics.song_view_bytes = bytes;
        if debug_log {
            eprintln!(
                "[SONG_VIEW_PERF] build_ms={} serialize_ms={} bytes={} include_wfs={} clips={} tracks={} regions={}",
                build_ms,
                serialize_ms,
                bytes,
                include_waveforms,
                song_view.as_ref().map(|v| v.clips.len()).unwrap_or(0),
                song_view.as_ref().map(|v| v.tracks.len()).unwrap_or(0),
                song_view.as_ref().map(|v| v.regions.len()).unwrap_or(0),
            );
        }
        Ok(song_view)
    }

    pub fn load_waveforms(
        &mut self,
        waveform_keys: &[String],
        waveform_jobs: &WaveformGenerationQueue,
        app: &AppHandle,
        audio: &AudioController,
    ) -> Result<Vec<WaveformSummaryDto>, DesktopError> {
        // Priming the global cache from the engine's same-pass peaks used to run
        // HERE, inline. It is not free: on a cold cache source_peaks() reads and
        // analyses each source (~640 ms per 200 MB stem, measured), and this runs
        // under the session lock held by get_waveform_summaries. With a 25-stem
        // multitrack that froze the UI for 10.9 s on the first request
        // (LIBRETRACKS_WAVEFORM_DIAG log: prime_waveforms_from_engine_peaks took
        // 10879ms, session lock HELD 10893ms) — exactly what the comment in
        // load_waveforms_internal warns against two lines below.
        //
        // The work still has to happen, so it moves to the background queue: the
        // lookup below misses, the frontend re-requests (it already polls), and
        // by then the primed cache hits. Requests stay in the tens of ms.
        // Cloning the Song to hand it to the worker is not free for a 25-stem
        // session, and this runs under the session lock on EVERY request — the
        // frontend polls every ~600 ms. Skip it once priming is already queued
        // or done: enqueue_prime would drop the clone on the floor anyway.
        if waveform_jobs.needs_prime(self.song_dir.as_deref()) {
            let _span = crate::infra::waveform_diag::Span::slow_only("    clone song for prime", 20);
            if let Some(song) = self.engine.song().cloned() {
                if let Some(song_dir) = self.song_dir.clone() {
                    waveform_jobs.enqueue_prime(app.clone(), song_dir, song);
                }
            }
        }
        self.load_waveforms_internal(waveform_keys, Some((waveform_jobs, app)), Some(audio))
    }

    fn load_waveforms_internal(
        &mut self,
        waveform_keys: &[String],
        background_generation: Option<(&WaveformGenerationQueue, &AppHandle)>,
        audio: Option<&AudioController>,
    ) -> Result<Vec<WaveformSummaryDto>, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let valid_waveform_keys = self
            .engine
            .song()
            .ok_or(DesktopError::NoSongLoaded)?
            .clips
            .iter()
            .map(|clip| waveform_key_for_file_path(&clip.file_path))
            .collect::<std::collections::HashSet<_>>();
        let mut summaries = Vec::new();

        for waveform_key in waveform_keys {
            if !valid_waveform_keys.contains(waveform_key) {
                continue;
            }

            // Read-only cache lookup ONLY. On a cache miss we NEVER decode here
            // (that held the session lock for seconds and froze the UI).
            // Timed because ~245 ms still shows up under the lock after moving
            // the prime pass off it, and a "read-only cache lookup" should not
            // cost that: reading a .ltpeaks is tens of KB of disk plus a parse.
            let _lookup = crate::infra::waveform_diag::Span::slow_only(
                format!("      cache lookup({waveform_key})"),
                20,
            );
            match self.load_waveform_summary_cached(&song_dir, waveform_key, false) {
                Ok(summary) => summaries.push(waveform_summary_to_dto(waveform_key, summary)),
                Err(DesktopError::Project(ProjectError::Io(_)))
                | Err(DesktopError::Project(ProjectError::InvalidWaveformSummary(_))) => {
                    // If the engine is/will be decoding this source, its
                    // streaming pass produces the peaks (same single decode) —
                    // do NOT enqueue a redundant full re-decode. The frontend
                    // re-requests; once the source finishes, prime_waveforms_
                    // from_engine_peaks (top of load_waveforms) writes the cache
                    // and the retry HITs. Only enqueue the heavy file_peaks path
                    // when the engine won't produce peaks (source not loaded,
                    // e.g. a library file not in the session).
                    let source_id = resolve_audio_file_path(&song_dir, waveform_key)
                        .to_string_lossy()
                        .to_string();
                    let engine_will_decode = audio
                        .map(|a| a.source_is_known(&source_id))
                        .unwrap_or(false);
                    if !engine_will_decode {
                        if let Some((waveform_jobs, app)) = background_generation {
                            waveform_jobs.enqueue(
                                app.clone(),
                                song_dir.clone(),
                                waveform_key.clone(),
                            )?;
                        }
                    }
                }
                Err(error) => return Err(error),
            }
        }

        Ok(summaries)
    }

    pub fn load_library_waveforms(
        &mut self,
        file_paths: &[String],
        waveform_jobs: &WaveformGenerationQueue,
        app: &AppHandle,
    ) -> Result<Vec<WaveformSummaryDto>, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let valid_library_paths = collect_library_file_paths(&song_dir, self.engine.song())?
            .into_iter()
            .collect::<std::collections::HashSet<_>>();
        let mut summaries = Vec::new();

        for file_path in file_paths {
            let normalized_path = normalize_library_file_path(file_path);
            if !valid_library_paths.contains(&normalized_path) {
                continue;
            }

            // Read-only cache lookup ONLY. Cache miss => enqueue to the
            // background worker (never decode under the session lock — that was
            // the post-import freeze). The frontend paints late waveforms via
            // WAVEFORM_READY_EVENT.
            match self.load_waveform_summary_cached(&song_dir, &normalized_path, false) {
                Ok(summary) => summaries.push(waveform_summary_to_dto(&normalized_path, summary)),
                Err(DesktopError::Project(ProjectError::Io(_)))
                | Err(DesktopError::Project(ProjectError::InvalidWaveformSummary(_))) => {
                    waveform_jobs.enqueue(
                        app.clone(),
                        song_dir.clone(),
                        normalized_path.clone(),
                    )?;
                }
                Err(error) => return Err(error),
            }
        }

        Ok(summaries)
    }

    pub fn performance_snapshot(&self) -> DesktopPerformanceSnapshot {
        DesktopPerformanceSnapshot {
            copy_millis: self.perf_metrics.copy_millis,
            wav_analysis_millis: self.perf_metrics.wav_analysis_millis,
            waveform_write_millis: self.perf_metrics.waveform_write_millis,
            song_save_millis: self.perf_metrics.song_save_millis,
            transport_snapshot_build_millis: self.perf_metrics.transport_snapshot_build_millis,
            song_view_build_millis: self.perf_metrics.song_view_build_millis,
            waveform_cache_hits: self.perf_metrics.waveform_cache_hits,
            waveform_cache_misses: self.perf_metrics.waveform_cache_misses,
            transport_snapshot_bytes: self.perf_metrics.transport_snapshot_bytes,
            song_view_bytes: self.perf_metrics.song_view_bytes,
            last_react_render_millis: self.perf_metrics.last_react_render_millis,
            project_revision: self.project_revision,
            cached_waveforms: self.waveform_cache.entries.len(),
        }
    }

    pub fn report_ui_render_metric(&mut self, render_millis: f64) {
        self.perf_metrics.last_react_render_millis = render_millis.max(0.0);
    }

    pub fn update_audio_settings(
        &mut self,
        next_settings: AppSettings,
        audio: &AudioController,
    ) -> Result<AppSettings, DesktopError> {
        let previous_settings = audio.current_settings()?;
        let result = self.update_audio_settings_inner(&previous_settings, next_settings, audio);
        if let Ok(next) = &result {
            if previous_settings.prerendered_pitch != next.prerendered_pitch
                || previous_settings.prerendered_pitch_bridge != next.prerendered_pitch_bridge
            {
                self.on_prerendered_pitch_toggled(audio);
            }
        }
        result
    }

    /// Cambio de tono preparado encendido o apagado: el motor recibe las
    /// pistas otra vez (con el audio preparado o con el original) y, al
    /// apagarlo, se cancela lo que se estuviera preparando.
    fn on_prerendered_pitch_toggled(&mut self, audio: &AudioController) {
        if !crate::audio::pitch_prerender::is_enabled() {
            crate::audio::pitch_prerender::worker().cancel_all();
        }
        if let Some(song) = self.engine.song().cloned() {
            if let Err(error) = audio.refresh_prerendered_clips(&song) {
                eprintln!("[pitch-prerender] refresh after toggle failed: {error}");
            }
        }
    }

    fn update_audio_settings_inner(
        &mut self,
        previous_settings: &AppSettings,
        next_settings: AppSettings,
        audio: &AudioController,
    ) -> Result<AppSettings, DesktopError> {
        let plan = plan_audio_settings_change(previous_settings, &next_settings);
        if !plan.apply {
            // Nothing for the engine to do, but its copy of the settings must
            // still follow: `update_audio_settings` (the command) diffs the
            // MIDI output and the platform MIDI settings against it. Leaving
            // it stale meant that clearing the MIDI output and choosing it
            // again never reopened the port (found on the emulator, plan
            // mobile-midi).
            audio.replace_settings(next_settings.clone())?;
            return Ok(next_settings);
        }

        if plan.rebuild_stream && self.engine.playback_state() == PlaybackState::Playing {
            let _ = audio.stop();
            self.engine.pause()?;
            self.transport_clock
                .pause_at(self.engine.position_seconds());
        }

        audio.apply_settings_with_stream_rebuild(next_settings.clone(), plan.rebuild_stream)?;
        // A device at another sample rate drops what the engine got since its
        // last full load (the song just added, among others): send it all again.
        if plan.rebuild_stream && !audio.has_loaded_session() {
            if let (Some(song_dir), Some(song)) = (self.song_dir.clone(), self.engine.song()) {
                audio.replace_song_buffers(&song_dir, song, "device_sample_rate_change")?;
            }
        }
        // Turning the vamp between songs off silences a holding one in the
        // engine (SetSongGapVamp false).
        if !next_settings.vamp_between_songs {
            self.song_gap_vamp_holding = false;
        }

        Ok(next_settings)
    }

    /// Wake the threads that follow the playhead (MIDI + lyrics, video).
    pub(crate) fn wake_playback_runtimes(&self) {
        if let Some(waker) = &self.runtime_waker {
            waker.wake();
        }
    }

    /// Applies the change without telling redundancy; the public wrapper in
    /// `state/redundancy.rs` calls this and emits the intent.
    pub(super) fn apply_play(&mut self, audio: &AudioController) -> Result<TransportSnapshot, DesktopError> {
        self.cancel_fade_stop(audio)?;
        self.sync_position(audio)?;
        let song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let start_reason = if self.engine.position_seconds() > 0.0 {
            PlaybackStartReason::ResumePlay
        } else {
            PlaybackStartReason::InitialPlay
        };

        let runtime_position_seconds =
            self.runtime_seconds_for_engine_position(self.engine.position_seconds());
        // Baseline for "pause at song end": only pauses taken after this Play
        // count (the mixer's counter survives across plays and reloads).
        self.last_native_song_end_pause_count = audio
            .engine_snapshot()
            .map(|snapshot| snapshot.pitch.mixer_song_end_pause_count)
            .unwrap_or(self.last_native_song_end_pause_count);
        audio.prepare_song_buffers_async(song_dir.clone(), song.clone());
        // The engine's Play ends a holding vamp between songs by itself.
        self.song_gap_vamp_holding = false;
        audio.play(song_dir, song, runtime_position_seconds, start_reason)?;
        self.engine.play()?;
        self.transport_clock
            .start_from(self.engine.position_seconds());
        // Anchor MIDI at the start position so the first tick only fires what
        // lies ahead (what sits right on it included), not everything since
        // the top of the song.
        self.land_midi_cursor(self.engine.position_seconds());
        // Here and not in the commands: Play also comes from the remote, a MIDI
        // controller, a linked device or the redundancy follower. Those left
        // the thread parked after a pause: the landing's slide went out and
        // the lyrics (and timeline MIDI) froze on it.
        self.wake_playback_runtimes();
        self.arm_automation_from_landing(audio, self.engine.position_seconds(), None)?;
        self.capture_transport_drift_sample(
            audio,
            "play",
            self.current_position(),
            self.engine.position_seconds(),
        );

        Ok(self.snapshot_with_runtime_transport(audio))
    }

    /// Applies the change without telling redundancy; the public wrapper in
    /// `state/redundancy.rs` calls this and emits the intent.
    pub(super) fn apply_pause(&mut self, audio: &AudioController) -> Result<TransportSnapshot, DesktopError> {
        self.sync_position(audio)?;
        self.cancel_fade_stop(audio)?;
        self.end_song_gap_vamp(audio)?;

        audio.stop()?;

        self.engine.pause()?;
        self.transport_clock
            .pause_at(self.engine.position_seconds());
        // Release sounding notes; the cursor stays put so resuming continues
        // from here rather than replaying the section.
        self.release_all_midi_notes();

        Ok(self.snapshot())
    }

    /// Applies the change without telling redundancy; the public wrapper in
    /// `state/redundancy.rs` calls this and emits the intent.
    pub(super) fn apply_stop(&mut self, audio: &AudioController) -> Result<TransportSnapshot, DesktopError> {
        self.end_song_gap_vamp(audio)?;
        audio.stop()?;
        // After the audio stops, so lifting the gain back to 1 is never heard.
        self.cancel_fade_stop(audio)?;

        self.engine.stop()?;
        self.transport_clock.stop();
        self.pending_automation_jump = None;
        self.active_automation_job = None;
        // A ramp cut short lands where it was going, as the model says.
        self.finish_mix_ramps(audio)?;
        // A fresh session: every cue can fire its full quota again.
        self.reset_automation_run_counts(None);
        // Full panic rather than just note-offs: on stop the show device should
        // be left silent even if something was started before a reload.
        self.panic_midi();
        self.midi_cursor_seconds = self.engine.position_seconds().max(0.0);
        self.midi_lead_planner.reset();
        self.automation_lead_planner.reset();
        self.automation_lead_cursor = self.engine.position_seconds().max(0.0);
        self.lyrics_stopped();
        self.cancel_native_scheduled_jumps(audio)?;

        Ok(self.snapshot())
    }

    /// Applies the change without telling redundancy; the public wrapper in
    /// `state/redundancy.rs` calls this and emits the intent.
    pub(super) fn apply_seek(
        &mut self,
        position_seconds: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        // The frontend passes the playhead position in view-time. The engine
        // operates in source-time, so map back before seeking (otherwise a
        // click after a stretched region lands on a different stored sample
        // than the user pointed at).
        let position_seconds = self
            .engine
            .song()
            .map(|song| source_seconds_at_view(song, position_seconds))
            .unwrap_or(position_seconds);
        let was_playing = self.engine.playback_state() == PlaybackState::Playing;
        self.engine.seek(position_seconds)?;
        self.settle_vamp_after_landing(position_seconds, audio)?;
        // A programmed jump survives the seek; its fade out starts again when
        // the playhead reaches its window, so the master must not stay down.
        self.restore_gain_after_abandoned_jump_fade(audio)?;
        // Seeking before a cue makes it eligible to fire its full quota again.
        self.reset_automation_run_counts(Some(self.engine.position_seconds()));
        // A seek cancels any in-progress ramps (their timeline anchor is
        // stale); each lands on its final value rather than mid-way.
        self.finish_mix_ramps(audio)?;
        self.follow_mix_scenes_to_active_song(audio)?;
        // Re-anchor MIDI at the new position and release anything sounding, so
        // a seek mid-note can't leave a hanging note on the show device.
        self.land_midi_cursor(self.engine.position_seconds());
        if was_playing {
            self.reposition_audio(audio, PlaybackStartReason::Seek)?;
            self.transport_clock
                .seek_while_playing(self.engine.position_seconds());
            self.arm_automation_from_landing(audio, self.engine.position_seconds(), None)?;
            self.capture_transport_drift_sample(
                audio,
                "seek",
                self.current_position(),
                self.engine.position_seconds(),
            );
            return Ok(self.snapshot());
        }

        self.transport_clock.seek_to(self.engine.position_seconds());
        self.pending_automation_jump = None;
        self.active_automation_job = None;
        self.cancel_native_scheduled_jumps(audio)?;
        self.capture_transport_drift_sample(
            audio,
            "seek",
            self.current_position(),
            self.engine.position_seconds(),
        );

        Ok(self.snapshot())
    }

    pub fn on_timeline_hover_or_drag(
        &mut self,
        position_seconds: f64,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        audio.on_timeline_hover_or_drag(song_dir, song, position_seconds.max(0.0))
    }

    /// Applies the change without telling redundancy; the public wrapper in
    /// `state/redundancy.rs` calls this and emits the intent.
    pub(super) fn apply_schedule_marker_jump(
        &mut self,
        target_marker_id: &str,
        trigger: JumpTrigger,
        transition: TransitionType,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.sync_position(audio)?;
        self.restore_gain_after_abandoned_jump_fade(audio)?;
        let was_playing = self.engine.playback_state() == PlaybackState::Playing;
        self.pending_automation_jump = None;
        self.active_automation_job = None;
        let source_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        let scheduled_jump = self.engine.schedule_marker_jump_with_song(
            &source_song,
            target_marker_id,
            trigger.clone(),
            transition.clone(),
        )?;

        if trigger == JumpTrigger::Immediate && transition == TransitionType::Instant {
            // Timing breakdown for "the jump is not instant". Everything here
            // runs before the command returns, and the transport does not move
            // until reposition_audio's seek has completed inside the engine, so
            // this brackets what the user waits through after the click.
            let jump_t0 = std::time::Instant::now();
            self.cancel_native_scheduled_jumps(audio)?;
            let t_cancel = jump_t0.elapsed();
            if was_playing {
                audio.start_master_fade(1.0, 0.0)?;
                let t_fade = jump_t0.elapsed();
                self.reposition_audio(audio, PlaybackStartReason::ImmediateJump)?;
                if jump_debug_logging_enabled() {
                    eprintln!(
                        "[LT_JUMP_DEBUG][rust-command] marker_jump_breakdown cancel_ms={:.2} fade_ms={:.2} reposition_ms={:.2} total_ms={:.2}",
                        t_cancel.as_secs_f64() * 1000.0,
                        (t_fade - t_cancel).as_secs_f64() * 1000.0,
                        (jump_t0.elapsed() - t_fade).as_secs_f64() * 1000.0,
                        jump_t0.elapsed().as_secs_f64() * 1000.0,
                    );
                }
                self.transport_clock
                    .note_jump_while_playing(self.engine.position_seconds());
            } else {
                self.transport_clock.seek_to(self.engine.position_seconds());
            }
            self.capture_transport_drift_sample(
                audio,
                "jump",
                self.current_position(),
                self.engine.position_seconds(),
            );
            // Nothing else re-arms automation and MIDI after an immediate
            // jump: without this a jump back left the cues it plays through
            // again unarmed, and MIDI stayed silent until the playhead got
            // back to where the jump started.
            self.land_after_user_jump(audio, self.engine.position_seconds())?;
        } else if matches!(
            transition,
            TransitionType::Instant | TransitionType::FadeOut { .. }
        ) {
            if let Some(pending_jump) = scheduled_jump {
                self.last_native_scheduled_jump_executed_count = audio
                    .engine_snapshot()
                    .map(|snapshot| snapshot.pitch.mixer_scheduled_jump_executed_count)
                    .unwrap_or(self.last_native_scheduled_jump_executed_count);
                if jump_debug_logging_enabled() {
                    eprintln!(
                        "[LT_JUMP_DEBUG][state] marker_pending target_marker={target_marker_id} transition={transition:?} execute_at_seconds={:.9} current_position={:.9} native_count_baseline={}",
                    pending_jump.execute_at_seconds,
                    self.engine.position_seconds(),
                    self.last_native_scheduled_jump_executed_count
                );
                }
                self.schedule_native_marker_jump(audio, &source_song, &pending_jump)?;
            } else {
                self.cancel_native_scheduled_jumps(audio)?;
            }
        } else {
            self.cancel_native_scheduled_jumps(audio)?;
        }
        if !(trigger == JumpTrigger::Immediate && transition == TransitionType::Instant) {
            // Scheduling cleared the armed cue: arm again so the cues before
            // the programmed jump still fire while it waits.
            self.schedule_next_automation_jump(audio)?;
        }
        self.start_immediate_jump_fade(was_playing, &trigger, &transition, audio)?;

        Ok(self.snapshot())
    }

    /// Applies the change without telling redundancy; the public wrapper in
    /// `state/redundancy.rs` calls this and emits the intent.
    pub(super) fn apply_schedule_region_jump(
        &mut self,
        target_region_id: &str,
        trigger: JumpTrigger,
        transition: TransitionType,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.sync_position(audio)?;
        self.restore_gain_after_abandoned_jump_fade(audio)?;
        let was_playing = self.engine.playback_state() == PlaybackState::Playing;
        self.pending_automation_jump = None;
        self.active_automation_job = None;
        let source_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        let scheduled_jump = self.engine.schedule_region_jump_with_song(
            &source_song,
            target_region_id,
            trigger.clone(),
            transition.clone(),
        )?;

        if trigger == JumpTrigger::Immediate && transition == TransitionType::Instant {
            self.cancel_native_scheduled_jumps(audio)?;
            if was_playing {
                audio.start_master_fade(1.0, 0.0)?;
                self.reposition_audio(audio, PlaybackStartReason::ImmediateJump)?;
                self.transport_clock
                    .note_jump_while_playing(self.engine.position_seconds());
            } else {
                self.transport_clock.seek_to(self.engine.position_seconds());
            }
            self.capture_transport_drift_sample(
                audio,
                "jump",
                self.current_position(),
                self.engine.position_seconds(),
            );
            // Nothing else re-arms automation and MIDI after an immediate
            // jump: without this a jump back left the cues it plays through
            // again unarmed, and MIDI stayed silent until the playhead got
            // back to where the jump started.
            self.land_after_user_jump(audio, self.engine.position_seconds())?;
        } else if trigger == JumpTrigger::RegionEnd
            && matches!(
                transition,
                TransitionType::Instant | TransitionType::FadeOut { .. }
            )
        {
            if let Some(pending_jump) = scheduled_jump {
                self.last_native_scheduled_jump_executed_count = audio
                    .engine_snapshot()
                    .map(|snapshot| snapshot.pitch.mixer_scheduled_jump_executed_count)
                    .unwrap_or(self.last_native_scheduled_jump_executed_count);
                if jump_debug_logging_enabled() {
                    eprintln!(
                        "[LT_JUMP_DEBUG][state] region_end_pending target_region={target_region_id} transition={transition:?} execute_at_seconds={:.9} current_position={:.9} native_count_baseline={}",
                        pending_jump.execute_at_seconds,
                        self.engine.position_seconds(),
                        self.last_native_scheduled_jump_executed_count
                    );
                }
                audio.schedule_region_end_jump(
                    &pending_jump.target_marker_id,
                    target_region_id,
                    matches!(pending_jump.transition, TransitionType::FadeOut { .. }),
                )?;
            } else {
                self.cancel_native_scheduled_jumps(audio)?;
            }
        } else if matches!(
            transition,
            TransitionType::Instant | TransitionType::FadeOut { .. }
        ) {
            if let Some(pending_jump) = scheduled_jump {
                self.last_native_scheduled_jump_executed_count = audio
                    .engine_snapshot()
                    .map(|snapshot| snapshot.pitch.mixer_scheduled_jump_executed_count)
                    .unwrap_or(self.last_native_scheduled_jump_executed_count);
                if jump_debug_logging_enabled() {
                    eprintln!(
                        "[LT_JUMP_DEBUG][state] region_pending target_region={target_region_id} trigger={trigger:?} transition={transition:?} execute_at_seconds={:.9} current_position={:.9} native_count_baseline={}",
                        pending_jump.execute_at_seconds,
                        self.engine.position_seconds(),
                        self.last_native_scheduled_jump_executed_count
                    );
                }
                self.schedule_native_region_jump(audio, &source_song, &pending_jump)?;
            } else {
                self.cancel_native_scheduled_jumps(audio)?;
            }
        } else if scheduled_jump.is_none() {
            self.cancel_native_scheduled_jumps(audio)?;
        }
        if !(trigger == JumpTrigger::Immediate && transition == TransitionType::Instant) {
            // Scheduling cleared the armed cue: arm again so the cues before
            // the programmed jump still fire while it waits.
            self.schedule_next_automation_jump(audio)?;
        }

        self.start_immediate_jump_fade(was_playing, &trigger, &transition, audio)?;

        Ok(self.snapshot())
    }

    /// Applies the change without telling redundancy; the public wrapper in
    /// `state/redundancy.rs` calls this and emits the intent.
    pub(super) fn apply_cancel_marker_jump(
        &mut self,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.sync_position(audio)?;
        self.engine.cancel_section_jump();
        self.restore_gain_after_abandoned_jump_fade(audio)?;
        self.pending_automation_jump = None;
        self.active_automation_job = None;
        self.cancel_native_scheduled_jumps(audio)?;
        // With the programmed jump gone the cues ahead run whole again.
        self.schedule_next_automation_jump(audio)?;
        Ok(self.snapshot())
    }

    /// Applies the change without telling redundancy; the public wrapper in
    /// `state/redundancy.rs` calls this and emits the intent.
    pub(super) fn apply_toggle_vamp(
        &mut self,
        mode: VampMode,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.sync_position(audio)?;
        self.engine.cancel_section_jump();
        self.restore_gain_after_abandoned_jump_fade(audio)?;
        self.pending_automation_jump = None;
        self.active_automation_job = None;
        self.cancel_native_scheduled_jumps(audio)?;
        let previous_vamp = self.engine.active_vamp().cloned();
        self.released_vamp = match self.engine.toggle_vamp(mode)? {
            Some(_) => None,
            None => previous_vamp,
        };
        if self.engine.playback_state() == PlaybackState::Playing {
            if let (Some(source_song), Some(active_vamp)) = (
                self.engine.song().cloned(),
                self.engine.active_vamp().cloned(),
            ) {
                self.schedule_native_vamp_jump(audio, &source_song, &active_vamp)?;
            }
        }
        // Both ways: with the vamp on, the cues before its end still fire;
        // with it off, the next cue ahead has to be armed again or automation
        // stays silent until the next seek.
        self.schedule_next_automation_jump(audio)?;
        Ok(self.snapshot())
    }

    pub fn import_song_package(
        &mut self,
        package_path: &str,
        insert_at_seconds: f64,
        audio: &AudioController,
        track_mode: SongImportTrackMode,
    ) -> Result<SongPackageImportResponse, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let mut imported = import_song_package_into_project(
            &song_dir,
            &song,
            Path::new(package_path),
            insert_at_seconds,
            track_mode,
        )?;
        organise_imported_with_template(&song, &mut imported.song, track_mode, audio)?;
        // Self-contained packages carry their audio: copy it into this project's
        // audio/ folder and re-point the imported clips before anything else
        // touches the source paths.
        place_bundled_audio_and_repoint(&song_dir, &mut imported.song, &imported.bundled_audio)?;
        video_library::place_bundled_videos_and_register(
            &song_dir,
            &mut imported.song,
            &imported.bundled_audio,
            &imported.video_library_meta,
        )?;
        let mut library_assets = list_library_assets(&song_dir, Some(&imported.song))?;
        merge_package_library_meta(
            &song_dir,
            &mut library_assets,
            &imported.library_meta,
            Some(&imported.package_title),
        )?;
        write_library_manifest_assets(&song_dir, &library_assets)?;
        self.persist_song_update(
            imported.song,
            audio,
            AudioChangeImpact::StructureRebuild,
            true,
        )?;
        let loaded_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        self.prime_waveform_cache(&song_dir, &loaded_song)?;
        audio.wait_until_sources_ready(Duration::from_secs(120))?;
        // Read-only cache population (migrates any global/legacy .ltpeaks). Misses
        // are generated on demand by the frontend's normal waveform requests
        // post-import, so no background enqueue / AppHandle is needed here.
        let _ = self.populate_waveform_cache_readonly(&song_dir, &loaded_song);
        let runtime_position_seconds =
            self.runtime_seconds_for_engine_position(self.current_position());
        if let Err(error) = audio.prepare_playback_at(loaded_song, runtime_position_seconds) {
            eprintln!(
                "[libretracks-import] prepare_playback_at failed after package import: {error}"
            );
        }
        Ok(SongPackageImportResponse {
            snapshot: self.snapshot(),
            library_assets,
        })
    }

    // Same as `import_song_package` but skips the blocking source-ready wait
    // and waveform/playback prep — the caller (the dialog flow) drives those
    // through `wait_for_project_audio_preparation` so the loading bar can show
    // per-source progress instead of freezing on a generic "syncing" overlay.
    pub(super) fn import_song_package_no_wait(
        &mut self,
        app: &AppHandle,
        extracted: ExtractedSongPackage,
        insert_at_seconds: f64,
        audio: &AudioController,
    ) -> Result<SongPackageImportResponse, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        // "Importar canción" passes the playhead. Inside an existing song the
        // new region would overlap it and the engine rejects the whole
        // session ("regions are out of order or overlap") after the package
        // was unzipped for nothing; a user building a setlist song by song
        // hits it on the second import, with the playhead still on the first.
        // Same rule as a dropped Reaper/Ableton project: where it fits, else
        // after the setlist.
        let insert_at_seconds =
            self.resolve_external_insert_seconds(insert_at_seconds, extracted.region_span_seconds());
        // The package is already decompressed (see `extract_song_package`, run
        // off the lock by the caller, which owns the 7..40% progress band);
        // merging it into the song is fast, so this phase owns 42..50%.
        let track_mode = song_import_track_mode(app);
        // Un paquete de referencia bloquea SU canción, no la sesión (plan
        // reference-mode): se anota qué regiones había para ver cuál llega.
        let package_reference = extracted.reference().cloned();
        let regions_before: Vec<String> = song.regions.iter().map(|r| r.id.clone()).collect();
        let mut imported =
            merge_extracted_song_package(&song, extracted, insert_at_seconds, track_mode)?;
        organise_imported_with_template(&song, &mut imported.song, track_mode, audio)?;
        emit_project_load_progress(app, 42, "Copiando audio del paquete...".into(), 0, 0, 0, 0);
        place_bundled_audio_and_repoint(&song_dir, &mut imported.song, &imported.bundled_audio)?;
        video_library::place_bundled_videos_and_register(
            &song_dir,
            &mut imported.song,
            &imported.bundled_audio,
            &imported.video_library_meta,
        )?;
        emit_project_load_progress(
            app,
            45,
            "Actualizando libreria de la sesion...".into(),
            0,
            0,
            0,
            0,
        );
        let mut library_assets = list_library_assets(&song_dir, Some(&imported.song))?;
        merge_package_library_meta(
            &song_dir,
            &mut library_assets,
            &imported.library_meta,
            Some(&imported.package_title),
        )?;
        write_library_manifest_assets(&song_dir, &library_assets)?;
        emit_project_load_progress(
            app,
            47,
            "Aplicando cambios al proyecto...".into(),
            0,
            0,
            0,
            0,
        );
        // A song that arrives with an arrangement applied is rebuilt from its
        // original, so the timeline is exactly build(original, blocks) (the
        // edit guard's invariant) even if the import renamed ids or dropped
        // redundant tempo markers. Its cues come with it.
        let mut cues = self.automation.cues.clone();
        let rebuilt = song_structure::rebuild_applied_structures(
            &mut imported.song,
            &mut cues,
            &song.regions.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        )?;
        let automation = rebuilt.then(|| {
            let mut automation = self.automation.clone();
            automation.cues = cues;
            automation
        });
        self.persist_song_and_automation(
            imported.song,
            automation,
            audio,
            AudioChangeImpact::StructureRebuild,
            true,
            UpdatePhase::Commit,
        )?;
        let loaded_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        if let Some(reference) = package_reference {
            let new_regions = loaded_song
                .regions
                .iter()
                .filter(|region| !regions_before.contains(&region.id))
                .map(|region| libretracks_project::reference::ReferenceRegion {
                    region_id: region.id.clone(),
                    source_title: reference.source_title.clone(),
                    rendered_at: reference.rendered_at.clone(),
                });
            self.reference_regions.extend(new_regions);
            libretracks_project::reference::write_reference_regions(&song_dir, &self.reference_regions)?;
        }
        emit_project_load_progress(app, 50, "Preparando formas de onda...".into(), 0, 0, 0, 0);
        self.prime_waveform_cache(&song_dir, &loaded_song)?;
        Ok(SongPackageImportResponse {
            snapshot: self.snapshot(),
            library_assets,
        })
    }

    pub fn snapshot_with_sync(
        &mut self,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let now = Instant::now();
        let playback_is_running = self.engine.playback_state() == PlaybackState::Playing;
        let sync_interval = if playback_is_running {
            TRANSPORT_RUNTIME_SYNC_INTERVAL
        } else {
            TRANSPORT_PITCH_SYNC_INTERVAL
        };
        let should_sync_runtime = self
            .last_transport_runtime_sync_at
            .map(|last_sync| now.duration_since(last_sync) >= sync_interval)
            .unwrap_or(true);
        let should_sync_pitch = self
            .last_transport_pitch_sync_at
            .map(|last_sync| now.duration_since(last_sync) >= TRANSPORT_PITCH_SYNC_INTERVAL)
            .unwrap_or(true);

        if should_sync_runtime {
            self.sync_position(audio)?;
            self.last_transport_runtime_sync_at = Some(now);
        }

        if should_sync_pitch {
            let (pitch, source) = audio.pitch_and_source_summary();
            self.last_runtime_pitch = Some(pitch);
            self.last_source_readiness = Some(source);
            self.last_transport_pitch_sync_at = Some(now);
        }

        if playback_is_running {
            return Ok(self.snapshot_with_runtime_transport(audio));
        }

        Ok(self.snapshot())
    }

    /// La canción para una edición POSICIONAL (mover, recortar, reordenar,
    /// borrar, aplicar arreglo…): con los crossfades en forma de fichero (las
    /// regiones pegadas, sin solapes), que es lo que esos editores saben
    /// tratar. `persist_song_update_internal` vuelve a expandir los que
    /// sigan valiendo. Sin crossfades es la misma que `engine.song()`.
    pub(super) fn structural_song(&self) -> Result<Song, DesktopError> {
        let song = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        Ok(if song.regions.iter().any(|region| region.crossfade_seconds.is_some()) {
            libretracks_core::crossfade::collapse_crossfades(song)
        } else {
            song.clone()
        })
    }

    pub(super) fn persist_song_update(
        &mut self,
        song: Song,
        audio: &AudioController,
        impact: AudioChangeImpact,
        bump_revision: bool,
    ) -> Result<(), DesktopError> {
        self.persist_song_update_internal(
            song,
            audio,
            impact,
            true,
            bump_revision,
            UpdatePhase::Commit,
        )
    }

    pub(super) fn persist_song_update_internal(
        &mut self,
        mut song: Song,
        audio: &AudioController,
        impact: AudioChangeImpact,
        record_history: bool,
        bump_revision: bool,
        phase: UpdatePhase,
    ) -> Result<(), DesktopError> {
        // Crossfades (plan crossfade, paso 03): una edición posicional trabajó
        // sobre la forma de fichero (`structural_song`) o sobre la de trabajo;
        // aquí se quitan los crossfades que invalidó y se expanden el resto.
        // Sin crossfades es un no-op.
        if let Some(previous) = self.engine.song() {
            libretracks_core::crossfade::reconcile_crossfades(previous, &mut song);
        }
        // Antes de tocar nada: una edición que rompa una canción con arreglo
        // aplicado se rechaza sin persistir (ver `structure_guard`).
        if let Some(previous) = self.engine.song() {
            structure_guard::reconcile_song_structures(previous, &mut song)?;
            // Sesión de referencia: solo MIDI y cues (ver `reference_guard`).
            // Un `Option::is_none` en las sesiones normales.
            if self.reference.is_some() {
                reference_guard::check(previous, &song)?;
            } else if !self.reference_regions.is_empty() {
                reference_guard::check_regions(&self.reference_regions, previous, &song)?;
            }
        }
        self.sync_position(audio)?;

        if record_history {
            self.push_history_entry();
            self.redo_stack.clear();
        }

        let playback_state = self.engine.playback_state();
        let position_seconds = self.current_position();
        let pending_jump = self.engine.pending_marker_jump().cloned();
        // Validates a song dir is set (NoSongLoaded otherwise). No longer used
        // directly here since structural edits go through the incremental upsert
        // instead of replace_song_buffers(&song_dir, ...).
        let _song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;

        // MixerOnly: C++ already has the correct state via a realtime command.
        // Just update the Rust model; skip LoadSession and audio restart entirely.
        // We still seek + reschedule any pending marker jump since engine.load_song clears engine
        // state and pending jumps compute execute_at_seconds relative to the seek position.
        if impact == AudioChangeImpact::MixerOnly {
            self.engine.load_song(song)?;
            self.lyrics_song_changed();
            // load_song resets playback_state to Stopped — restore it so snapshot()
            // returns the correct state and the UI doesn't briefly show "detenido".
            match playback_state {
                PlaybackState::Playing => {
                    let _ = self.engine.play();
                }
                PlaybackState::Paused => {
                    let _ = self.engine.pause();
                }
                _ => {}
            }
            if bump_revision {
                self.project_revision = self.project_revision.saturating_add(1);
            }
            self.engine.seek(position_seconds)?;
            if let Some(pending_jump) = pending_jump {
                let loaded_song = self
                    .engine
                    .song()
                    .cloned()
                    .ok_or(DesktopError::NoSongLoaded)?;
                self.reschedule_pending_jump_after_song_update(audio, &loaded_song, pending_jump)?;
            }
            self.refresh_prerendered_after_update(audio, phase);
            return Ok(());
        }

        match impact {
            AudioChangeImpact::TimelineWindow if playback_state != PlaybackState::Playing => {
                // Timeline-only edits with already-known sources can stay Rust-side while idle.
                // The native engine will receive the current song on the next Play/Seek.
            }
            AudioChangeImpact::TimelineWindow | AudioChangeImpact::StructureRebuild => {
                if playback_state == PlaybackState::Playing {
                    if impact == AudioChangeImpact::TimelineWindow {
                        // The engine defers its warp hard-retime while a gesture
                        // is still in progress, because doing it per tick of a
                        // drag buzzes. That decision belongs to the caller, which
                        // is the only thing that knows whether more updates are
                        // coming for the same gesture.
                        //
                        // This used to be `!record_history`, i.e. inferred from
                        // whether an undo entry was being written. Those are
                        // different questions, and three callers answered the
                        // wrong one: undo/redo, the MIDI clip commit, and the
                        // warp toggle all skip history for their own reasons and
                        // were therefore taken for drags in progress. For the
                        // warp toggle that was the bug behind "the click
                        // desyncs the moment I turn warp on": the session and
                        // the transport moved to the warped geometry while the
                        // voices were left on the old mapping, and nothing came
                        // afterwards to correct them.
                        audio.update_live_timeline_window(
                            &song,
                            phase == UpdatePhase::Preview,
                        )?;
                    } else {
                        // Structural edits (add/remove/move tracks & clips,
                        // import audio) go through the INCREMENTAL upsert command
                        // instead of a full LoadSession: the engine mutates the
                        // live session in place and decodes only new sources,
                        // preserving already-playing tracks. A full
                        // replace_song_buffers here clears + re-decodes every
                        // source and reassigns the session in cold pages, which
                        // stalled the audio callback for 100-400ms (see
                        // docs/HANDOFF_import_while_playing_glitches.md).
                        audio.upsert_song_tracks(&song)?;
                    }
                } else if impact == AudioChangeImpact::StructureRebuild
                    && audio.has_loaded_session()
                {
                    // Not playing but a session is already loaded: use the
                    // INCREMENTAL upsert here too. The previous code did a full
                    // LoadSession (sync_song -> ensure_song_loaded) on every
                    // structural edit, which clears() + re-decodes EVERY source —
                    // slow even when stopped, and the reason the FIRST import felt
                    // heavy. The upsert decodes only the new sources in the
                    // background. (Playback is stopped so there's no callback to
                    // stall, but the destructive re-decode is still wasteful.)
                    // Importantly: the import drag-drop runs with the transport
                    // Stopped, so THIS is the branch imports actually take.
                    audio.upsert_song_tracks(&song)?;
                } else {
                    // No session loaded yet (cold project) — do the initial full
                    // load so the engine has something to upsert into next time.
                    // sync_song is cheap when the signature hasn't changed (early
                    // return in ensure_song_loaded).
                    audio.sync_song(song.clone())?;
                }
            }
            AudioChangeImpact::TransportOnly => {
                // Tempo and meter changes must reach the native session immediately so the
                // metronome follows the new grid in realtime, even before audio warp exists.
                audio.update_live_song_timing(&song)?;
            }
            AudioChangeImpact::MixerOnly => {}
        }

        self.perf_metrics.song_save_millis = 0;
        self.engine.load_song(song)?;
        self.lyrics_song_changed();
        if bump_revision {
            self.project_revision = self.project_revision.saturating_add(1);
        }
        self.prune_waveform_cache_for_current_song();

        let restored_position = position_seconds;
        self.engine.seek(restored_position)?;

        let loaded_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        if let Some(pending_jump) = pending_jump {
            self.reschedule_pending_jump_after_song_update(audio, &loaded_song, pending_jump)?;
        }

        match playback_state {
            PlaybackState::Playing => {
                self.engine.play()?;
                match impact {
                    AudioChangeImpact::MixerOnly | AudioChangeImpact::TransportOnly => {
                        self.transport_clock
                            .reanchor_playing(self.engine.position_seconds());
                    }
                    // TimelineWindow / StructureRebuild already pushed the edit
                    // to the LIVE C++ session (update_live_timeline_window /
                    // upsert_song_tracks above) without disturbing its clock —
                    // the audio thread keeps playing seamlessly. We must NOT
                    // reposition_audio here: that sends a SeekAbsolute to the
                    // engine at `restored_position`, the playhead captured BEFORE
                    // the edit. By now the audio has advanced past it, so the
                    // seek drags the clock BACKWARD (and triggers the seek-fade /
                    // voice re-prime) — heard as the playback "rewinding" a few
                    // times per edit (worse in debug, where the gap is bigger).
                    // Instead, read the engine's ACTUAL live playhead and anchor
                    // both the Rust model and clock to it so they stay in sync. A
                    // real seek still goes through reposition_audio on the
                    // seek/jump paths.
                    AudioChangeImpact::TimelineWindow | AudioChangeImpact::StructureRebuild => {
                        let live_position = self
                            .runtime_transport_position(audio)
                            .map(|(pos, _)| pos)
                            .unwrap_or(restored_position);
                        self.engine
                            .sync_position_preserving_transport_state(live_position)?;
                        self.transport_clock.reanchor_playing(live_position);
                    }
                }
            }
            PlaybackState::Paused => {
                self.engine.pause()?;
                self.transport_clock
                    .pause_at(self.engine.position_seconds());
            }
            PlaybackState::Stopped | PlaybackState::Empty => {
                self.transport_clock
                    .pause_at(self.engine.position_seconds());
            }
        }

        self.refresh_prerendered_after_update(audio, phase);
        Ok(())
    }

    /// Cambio de tono preparado: tras una edición confirmada, el motor pasa
    /// al audio preparado que ya esté en disco y se encola el que falte. Un
    /// cambio de tono con warp ya activo solo manda `SetRegionTranspose`, que
    /// los clips preparados ignoran: sin esto seguirían en el tono anterior.
    /// Un fallo aquí no tumba la edición: lo peor es que suene en directo.
    fn refresh_prerendered_after_update(&mut self, audio: &AudioController, phase: UpdatePhase) {
        if !crate::audio::pitch_prerender::is_enabled() || phase == UpdatePhase::Preview {
            return;
        }
        if let Some(song) = self.engine.song().cloned() {
            if let Err(error) = audio.refresh_prerendered_clips(&song) {
                eprintln!("[pitch-prerender] refresh after edit failed: {error}");
            }
        }
    }

    pub fn transport_position_seconds(&self) -> f64 {
        self.current_position()
    }

    /// Where to drop the NEXT imported project so it sits after the current
    /// setlist with a one-bar breathing gap between songs (regions are whole
    /// songs and may not overlap — the engine rejects that). Returns 0 when
    /// nothing is loaded so the first import starts at the top. The one-bar
    /// spacing mirrors how `create_empty_song` separates appended songs, landing
    /// on a real grid downbeat instead of butting the next song flush against the
    /// previous one.
    pub fn setlist_end_seconds(&self) -> f64 {
        let Some(song) = self.engine.song() else {
            return 0.0;
        };
        let last_end = song
            .regions
            .iter()
            .map(|region| region.end_seconds)
            .fold(0.0_f64, f64::max);
        if last_end <= 0.0 {
            return 0.0;
        }
        // One bar of silence at the tempo in effect at the end of the setlist,
        // snapped to the next downbeat so the new song starts on the grid.
        let gap_target = last_end + bar_seconds_at(song, last_end);
        next_downbeat_after_in_song(song, gap_target)
    }

    /// Where to drop an imported external project that wants to land at
    /// `desired_seconds` (e.g. the X position of a timeline drop). A whole
    /// imported project becomes one or more songs (regions), and the engine
    /// rejects overlapping songs — so if `[desired, desired + project_duration]`
    /// would intersect any existing region, fall back to appending after the
    /// current setlist (`setlist_end_seconds`). With no song / no regions the
    /// desired position is used as-is (clamped to >= 0).
    pub(super) fn resolve_external_insert_seconds(
        &self,
        desired_seconds: f64,
        project_duration_seconds: f64,
    ) -> f64 {
        let desired = desired_seconds.max(0.0);
        let Some(song) = self.engine.song() else {
            return desired;
        };
        let desired_end = desired + project_duration_seconds.max(0.0);
        let overlaps = song.regions.iter().any(|region| {
            // Half-open ranges; touching at an edge is fine (no overlap).
            desired < region.end_seconds - 0.0001 && desired_end > region.start_seconds + 0.0001
        });
        if overlaps {
            self.setlist_end_seconds()
        } else {
            desired
        }
    }

    pub(crate) fn current_position(&self) -> f64 {
        self.transport_clock
            .current_position(self.engine.playback_state())
    }

    fn runtime_transport_position(&self, audio: &AudioController) -> Option<(f64, bool)> {
        if self.engine.playback_state() != PlaybackState::Playing {
            return None;
        }

        let source_song = self.engine.song()?;
        let snapshot = audio.engine_snapshot().ok()?;
        if !matches!(
            snapshot.playback_state,
            lt_audio_engine_v2::PlaybackState::Playing
        ) {
            return None;
        }

        Some((
            source_seconds_at_view(source_song, snapshot.current_seconds.max(0.0)),
            !snapshot.transport_pending_start,
        ))
    }

    pub(super) fn runtime_seconds_for_engine_position(&self, position_seconds: f64) -> f64 {
        self.engine
            .song()
            .map(|song| warp_timeline_seconds_at(song, position_seconds))
            .unwrap_or(position_seconds)
    }

    pub(super) fn sync_position(&mut self, audio: &AudioController) -> Result<(), DesktopError> {
        let result = self.sync_playing_position(audio);
        // After the position moved, whatever moved it (playback, a jump, a
        // cue): an engaged scene follows the song under the playhead.
        self.follow_mix_scenes_to_active_song(audio)?;
        result
    }

    fn sync_playing_position(&mut self, audio: &AudioController) -> Result<(), DesktopError> {
        if self.engine.playback_state() != PlaybackState::Playing {
            return Ok(());
        }

        // Emit the MIDI tracks' events crossed by this tick BEFORE the early
        // returns below. Nested inside the runtime-position branch it never ran
        // for a vamp or an armed jump — and it also depended on the native
        // engine reporting Playing, which MIDI has no reason to wait for.
        self.advance_midi_playback()?;

        if self.finish_fade_stop_if_due(audio)? {
            return Ok(());
        }

        if self.sync_native_scheduled_jump_if_needed(audio)? {
            return Ok(());
        }

        if self.sync_native_song_end_pause_if_needed(audio)? {
            return Ok(());
        }

        if let Some((runtime_source_position, _running)) = self.runtime_transport_position(audio) {
            self.engine
                .sync_position_preserving_transport_state(runtime_source_position)?;
            self.transport_clock
                .reanchor_playing(runtime_source_position);
            if let (Some(source_song), Some(active_vamp)) = (
                self.engine.song().cloned(),
                self.engine.active_vamp().cloned(),
            ) {
                // Re-arm only if the loop changed (the guard inside makes this a
                // no-op otherwise). Unconditionally rescheduling here used to
                // cancel and re-enqueue the wrap on every tick, which is what
                // made vamp wraps miss their sample-exact trigger frame.
                self.schedule_native_vamp_jump(audio, &source_song, &active_vamp)?;
                // The cues before the vamp's end are armed without their jump
                // (see schedule_next_automation_jump); their mix actions still
                // fire as the playhead crosses them.
                self.advance_automation_job_actions(audio)?;
                self.advance_mix_ramps(audio)?;
                return Ok(());
            }
            if self.engine.pending_marker_jump().is_some() {
                // Same as the vamp: the cues before the programmed jump are
                // armed without their own jump and still fire on time.
                self.advance_automation_job_actions(audio)?;
                self.advance_mix_ramps(audio)?;
                // The native mixer lands the jump but knows nothing of its
                // fade out: without this a "next marker + fade out" song jump
                // cut dry (only the legacy fallback below faded).
                self.start_pending_jump_fade_if_due(audio)?;
                return Ok(());
            }
            // Fire any job pre-jump mix actions whose effective time the
            // playhead has reached (runs for both jump-jobs and pure jobs).
            self.advance_automation_job_actions(audio)?;
            // Step any in-progress volume/pan ramps.
            self.advance_mix_ramps(audio)?;
            self.start_pending_automation_fade_if_due(audio)?;
            if self.pending_automation_jump.is_some() {
                return Ok(());
            }
        }

        let elapsed = self.transport_clock.elapsed_since_anchor();
        let previous_position = self.engine.position_seconds();
        let wrapped_vamp_start = self.engine.active_vamp().and_then(|active_vamp| {
            (previous_position + elapsed >= active_vamp.end_seconds)
                .then_some(active_vamp.start_seconds)
        });
        let wrapped_by_vamp = wrapped_vamp_start.is_some();
        let source_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let (mut advanced_position, jump_executed) = self
            .engine
            .advance_transport_with_song(&source_song, elapsed)?;

        if let Some(duration_seconds) = self.engine.take_pending_fade_out_request() {
            audio.start_master_fade(0.0, duration_seconds)?;
            self.transport_clock.reanchor_playing(advanced_position);
            return Ok(());
        }
        self.start_pending_automation_fade_if_due(audio)?;

        if let Some(duration_seconds) = self.engine.pending_fade_duration_seconds() {
            if self
                .engine
                .pending_fade_elapsed_seconds()
                .is_some_and(|elapsed_seconds| elapsed_seconds >= duration_seconds)
            {
                if let Some(target_position) = self
                    .engine
                    .complete_pending_fade_jump_with_song(&source_song)?
                {
                    self.reposition_audio(audio, PlaybackStartReason::TransportResync)?;
                    self.pending_jump_fade_started = false;
                    audio.start_master_fade(1.0, duration_seconds)?;
                    self.transport_clock
                        .note_jump_while_playing(target_position);
                    // A jump is a discontinuity: re-anchor MIDI at the landing
                    // point so events between here and there don't all fire.
                    self.land_after_user_jump(audio, target_position)?;
                    self.capture_transport_drift_sample(
                        audio,
                        "jump",
                        target_position,
                        target_position,
                    );
                    return Ok(());
                }
            }

            self.transport_clock.reanchor_playing(advanced_position);
            return Ok(());
        }

        if wrapped_by_vamp && !jump_executed {
            if let Some(vamp_start_seconds) = wrapped_vamp_start {
                if jump_debug_logging_enabled() {
                    eprintln!(
                        "[LT_JUMP_DEBUG][state] vamp_wrap_quantized previous={:.9} computed={:.9} quantized={:.9}",
                        previous_position,
                        advanced_position,
                        vamp_start_seconds
                    );
                }
                self.engine.seek(vamp_start_seconds)?;
                advanced_position = vamp_start_seconds;
                // Fallback wrap: the playhead was moved behind the native
                // scheduler's back, so whatever is armed now points at a
                // trigger frame we already passed. Drop the guard so the next
                // tick re-arms the loop from the new position.
                self.scheduled_native_vamp_loop = None;
                self.active_automation_job = None;
                self.arm_automation_from_landing(audio, vamp_start_seconds, None)?;
            }
        }

        if jump_executed || wrapped_by_vamp {
            self.reposition_audio(audio, PlaybackStartReason::TransportResync)?;
            self.transport_clock
                .note_jump_while_playing(advanced_position);
            // Same as the faded-jump path: re-anchor rather than replay the
            // span the playhead skipped over (or looped back across).
            if jump_executed {
                self.land_after_user_jump(audio, advanced_position)?;
            } else {
                self.land_midi_cursor(advanced_position);
            }
            self.capture_transport_drift_sample(
                audio,
                "jump",
                advanced_position,
                advanced_position,
            );
        } else {
            self.transport_clock.reanchor_playing(advanced_position);
        }

        Ok(())
    }

    /// Mirror a pause the native mixer took by itself at a song end ("pause at
    /// song end"). The audio already stopped on the exact frame; here the Rust
    /// transport lands on that same frame and goes to Paused, the same state a
    /// manual pause leaves, so Play resumes with the next song.
    fn sync_native_song_end_pause_if_needed(
        &mut self,
        audio: &AudioController,
    ) -> Result<bool, DesktopError> {
        let snapshot = match audio.engine_snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) => return Ok(false),
        };
        let pause_count = snapshot.pitch.mixer_song_end_pause_count;
        if pause_count <= self.last_native_song_end_pause_count {
            return Ok(false);
        }
        self.last_native_song_end_pause_count = pause_count;
        if matches!(
            snapshot.playback_state,
            lt_audio_engine_v2::PlaybackState::Playing
        ) {
            return Ok(false);
        }

        let source_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let position_seconds =
            source_seconds_at_view(&source_song, snapshot.current_seconds.max(0.0));
        self.engine
            .sync_position_preserving_transport_state(position_seconds)?;
        // Engine Stop, not EndSongGapVamp: with the vamp between songs on, the
        // click keeps going over this pause until the user plays or stops.
        audio.stop()?;
        self.engine.pause()?;
        self.transport_clock.pause_at(position_seconds);
        self.release_all_midi_notes();
        self.song_gap_vamp_holding = snapshot.pitch.mixer_song_gap_vamp_active;
        Ok(true)
    }

    fn end_song_gap_vamp(&mut self, audio: &AudioController) -> Result<(), DesktopError> {
        if self.song_gap_vamp_holding {
            audio.end_song_gap_vamp()?;
            self.song_gap_vamp_holding = false;
        }
        Ok(())
    }

    fn sync_native_scheduled_jump_if_needed(
        &mut self,
        audio: &AudioController,
    ) -> Result<bool, DesktopError> {
        let snapshot = match audio.engine_snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) => return Ok(false),
        };
        let executed_count = snapshot.pitch.mixer_scheduled_jump_executed_count;
        if executed_count <= self.last_native_scheduled_jump_executed_count {
            return Ok(false);
        }

        if jump_debug_logging_enabled() {
            eprintln!(
                "[LT_JUMP_DEBUG][state] native_count_advanced previous_count={} executed_count={} rust_position={:.9}",
                self.last_native_scheduled_jump_executed_count,
                executed_count,
                self.engine.position_seconds()
            );
        }
        self.last_native_scheduled_jump_executed_count = executed_count;

        let Some(pending_jump) = self.engine.pending_marker_jump().cloned() else {
            if let Some(active_vamp) = self.engine.active_vamp().cloned() {
                let source_song = self
                    .engine
                    .song()
                    .cloned()
                    .ok_or(DesktopError::NoSongLoaded)?;
                let runtime_source_position =
                    source_seconds_at_view(&source_song, snapshot.current_seconds.max(0.0));
                if jump_debug_logging_enabled() {
                    eprintln!(
                        "[LT_JUMP_DEBUG][state] native_vamp_jump_completed runtime={:.9} vamp_start={:.9} vamp_end={:.9}",
                        runtime_source_position,
                        active_vamp.start_seconds,
                        active_vamp.end_seconds
                    );
                }
                self.engine
                    .sync_position_preserving_transport_state(runtime_source_position)?;
                self.transport_clock
                    .note_jump_while_playing(runtime_source_position);
                self.capture_transport_drift_sample(
                    audio,
                    "native_vamp_jump",
                    runtime_source_position,
                    runtime_source_position,
                );
                // The wrap consumed the scheduled jump, so the loop has to be
                // re-armed for the next pass even though its bounds are
                // unchanged. Clear the guard first or the reschedule no-ops and
                // the vamp only ever loops once.
                self.scheduled_native_vamp_loop = None;
                self.schedule_native_vamp_jump(audio, &source_song, &active_vamp)?;
                // The playhead is back at the vamp's start: arm the cues
                // inside the loop again for this pass.
                self.active_automation_job = None;
                let landing_seconds = active_vamp.start_seconds.min(runtime_source_position);
                self.land_midi_cursor(landing_seconds);
                self.arm_automation_from_landing(audio, landing_seconds, None)?;
                return Ok(true);
            }

            if let Some(pending_automation) = self.pending_automation_jump.take() {
                let source_song = self
                    .engine
                    .song()
                    .cloned()
                    .ok_or(DesktopError::NoSongLoaded)?;
                // Reanchor to the engine's actual post-jump position. (Using the
                // computed target instead broke the second jump of a looping cue
                // because the imposed position drifted from where the native
                // engine really landed, desyncing the next jump's scheduling.)
                let runtime_source_position =
                    source_seconds_at_view(&source_song, snapshot.current_seconds.max(0.0));
                self.engine
                    .sync_position_preserving_transport_state(runtime_source_position)?;
                self.transport_clock
                    .note_jump_while_playing(runtime_source_position);
                self.capture_transport_drift_sample(
                    audio,
                    "automation_jump",
                    runtime_source_position,
                    runtime_source_position,
                );
                if let Some(duration_seconds) = pending_automation.fade_out_seconds {
                    audio.start_master_fade(1.0, duration_seconds)?;
                }
                if let Some(scene_id) = pending_automation.mix_scene_id.as_deref() {
                    // The jump's mix scene applies instantly as the culmination.
                    self.apply_mix_scene_runtime(scene_id, 0.0, audio)?;
                }
                // Count this firing before re-arming so a cue at its run limit is
                // not immediately re-scheduled (which would loop forever).
                self.record_automation_cue_run(&pending_automation.cue_id);
                // What sits on the jump's target (a cue, a lyrics MIDI event on
                // that marker) fires as if the playhead had played into it.
                let landing_seconds =
                    automation_target_source_seconds(&source_song, &pending_automation.target)
                        .map(|target| target.min(runtime_source_position))
                        .unwrap_or(runtime_source_position);
                self.land_midi_cursor(landing_seconds);
                self.arm_automation_from_landing(
                    audio,
                    landing_seconds,
                    Some(&pending_automation.cue_id),
                )?;
                return Ok(true);
            }

            if jump_debug_logging_enabled() {
                eprintln!("[LT_JUMP_DEBUG][state] native_count_without_pending_jump");
            }
            return Ok(false);
        };
        let fade_in_duration_seconds = match pending_jump.transition {
            TransitionType::Instant => None,
            TransitionType::FadeOut { duration_seconds } => Some(duration_seconds),
        };

        let source_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let Some(target_position) = self
            .engine
            .complete_pending_native_jump_with_song(&source_song)?
        else {
            if jump_debug_logging_enabled() {
                eprintln!(
                    "[LT_JUMP_DEBUG][state] native_count_complete_returned_none pending_target={} execute_at_seconds={:.9}",
                    pending_jump.target_marker_id,
                    pending_jump.execute_at_seconds
                );
            }
            return Ok(false);
        };
        if jump_debug_logging_enabled() {
            eprintln!(
                "[LT_JUMP_DEBUG][state] native_jump_completed target_position={target_position:.9} pending_execute_at_seconds={:.9}",
                pending_jump.execute_at_seconds
            );
        }
        self.pending_jump_fade_started = false;
        if let Some(duration_seconds) = fade_in_duration_seconds {
            audio.start_master_fade(1.0, duration_seconds)?;
        }
        let runtime_source_position =
            source_seconds_at_view(&source_song, snapshot.current_seconds.max(0.0));
        self.engine
            .sync_position_preserving_transport_state(runtime_source_position)?;
        self.transport_clock
            .note_jump_while_playing(runtime_source_position);
        self.capture_transport_drift_sample(
            audio,
            "native_jump",
            runtime_source_position,
            runtime_source_position,
        );
        self.land_after_user_jump(audio, target_position.min(runtime_source_position))?;
        Ok(true)
    }

    fn capture_transport_drift_sample(
        &mut self,
        audio: &AudioController,
        event: &str,
        transport_position_seconds: f64,
        engine_position_seconds: f64,
    ) {
        let runtime_snapshot = audio.debug_snapshot().ok();
        let runtime_estimated_position_seconds = runtime_snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.playhead.estimated_position_seconds);
        let runtime_running = runtime_snapshot
            .as_ref()
            .map(|snapshot| snapshot.playhead.running)
            .unwrap_or(false);
        let transport_minus_engine_seconds = transport_position_seconds - engine_position_seconds;
        let runtime_minus_transport_seconds = runtime_estimated_position_seconds
            .map(|runtime_position| runtime_position - transport_position_seconds);
        let runtime_minus_engine_seconds = runtime_estimated_position_seconds
            .map(|runtime_position| runtime_position - engine_position_seconds);
        let mut max_observed_delta_seconds = transport_minus_engine_seconds.abs();
        if let Some(delta) = runtime_minus_transport_seconds {
            max_observed_delta_seconds = max_observed_delta_seconds.max(delta.abs());
        }
        if let Some(delta) = runtime_minus_engine_seconds {
            max_observed_delta_seconds = max_observed_delta_seconds.max(delta.abs());
        }

        self.last_drift_sample = Some(TransportDriftSummary {
            event: event.to_string(),
            transport_position_seconds,
            engine_position_seconds,
            runtime_estimated_position_seconds,
            runtime_running,
            transport_minus_engine_seconds,
            runtime_minus_transport_seconds,
            runtime_minus_engine_seconds,
            max_observed_delta_seconds,
        });
    }

    fn snapshot_with_runtime_transport(&mut self, audio: &AudioController) -> TransportSnapshot {
        self.snapshot_with_transport_override(self.runtime_transport_position(audio))
    }

    pub(super) fn snapshot(&mut self) -> TransportSnapshot {
        self.snapshot_with_transport_override(None)
    }

    fn snapshot_with_transport_override(
        &mut self,
        runtime_transport: Option<(f64, bool)>,
    ) -> TransportSnapshot {
        let started_at = Instant::now();
        // Borrowed, not cloned: this runs on every transport poll (4-10 Hz)
        // under the session lock, and a 10-song session is thousands of clips.
        let source_song = self.engine.song();
        let raw_position_seconds = runtime_transport
            .map(|(position_seconds, _)| position_seconds)
            .unwrap_or_else(|| self.current_position());
        let mut transport_clock = self.transport_clock.summary();
        if let Some((position_seconds, running)) = runtime_transport {
            transport_clock.anchor_position_seconds = position_seconds;
            transport_clock.running = running;
        }
        let position_seconds = timeline_seconds_to_view(source_song, raw_position_seconds);
        let transport_clock =
            transport_clock_summary_to_view(source_song, transport_clock);
        // Only the musical position reads it, and that only needs the timing.
        let transport_song = source_song.map(song_timing_for_transport);
        let snapshot = TransportSnapshot {
            playback_state: playback_state_label(self.engine.playback_state()).to_string(),
            position_seconds,
            current_marker: source_song.and_then(|song| {
                song.marker_at(raw_position_seconds)
                    .map(|marker| marker_to_warped_summary(song, &marker))
            }),
            pending_marker_jump: self.engine.pending_marker_jump().map(|pending_jump| {
                source_song
                    .map(|song| pending_jump_to_warped_summary(song, pending_jump))
                    .unwrap_or_else(|| pending_jump_to_summary(pending_jump))
            }),
            pending_automation_cue: self.pending_automation_jump.as_ref().and_then(|pending| {
                source_song
                    .map(|song| PendingAutomationCueSummary {
                        cue_id: pending.cue_id.clone(),
                        cue_name: pending.cue_name.clone(),
                        execute_at_seconds: warp_timeline_seconds_at(
                            song,
                            pending.execute_at_seconds,
                        ),
                        target_seconds: automation_target_source_seconds(song, &pending.target)
                            .map(|seconds| warp_timeline_seconds_at(song, seconds))
                            .unwrap_or(0.0),
                        target: automation_jump_target_to_summary(song, &pending.target),
                    })
            }),
            active_vamp: self.engine.active_vamp().map(|active_vamp| {
                source_song
                    .map(|song| active_vamp_to_warped_summary(song, active_vamp))
                    .unwrap_or_else(|| active_vamp_to_summary(active_vamp))
            }),
            automation_cues: source_song
                .map(|song| {
                    automation_cues_to_summary(
                        song,
                        &self.automation.cues,
                        &self.automation_run_counts,
                    )
                })
                .unwrap_or_default(),
            mix_scenes: mix_scenes_to_summary(&self.automation.mix_scenes),
            automation_track: if self.automation.track_present {
                Some(crate::models::view::AutomationTrackSummary {
                    after_track_id: self.automation.track_after_id.clone(),
                    enabled: self.automation.track_enabled,
                })
            } else {
                None
            },
            musical_position: transport_song
                .as_ref()
                .map(|song| musical_position_summary(song, position_seconds))
                .unwrap_or_else(empty_musical_position_summary),
            transport_clock,
            pitch: self.last_runtime_pitch.clone().unwrap_or_default(),
            sources: self.last_source_readiness.clone().unwrap_or_default(),
            last_drift_sample: self
                .last_drift_sample
                .clone()
                .map(|sample| transport_drift_summary_to_view(source_song, sample)),
            project_revision: self.project_revision,
            mix_revision: self.mix_revision,
            active_mix_scene_ids: self.scene_latches.engaged_ids(),
            fading_to_stop: self.is_fading_to_stop(),
            song_gap_vamp: self.song_gap_vamp_holding,
            song_dir: self
                .song_dir
                .as_ref()
                .map(|value| value.display().to_string()),
            song_file_path: self
                .song_file_path
                .as_ref()
                .map(|value| value.display().to_string())
                .or_else(|| {
                    self.song_dir
                        .as_ref()
                        .map(|song_dir| song_dir.join(SONG_FILE_NAME).display().to_string())
                }),
            is_native_runtime: true,
        };
        self.transport_clock.publish_schedule(
            snapshot
                .pending_marker_jump
                .as_ref()
                .and_then(|jump| jump.target_seconds.map(|target| (jump.execute_at_seconds, target)))
                .or_else(|| {
                    snapshot
                        .pending_automation_cue
                        .as_ref()
                        .map(|cue| (cue.execute_at_seconds, cue.target_seconds))
                }),
            snapshot
                .active_vamp
                .as_ref()
                .map(|vamp| (vamp.start_seconds, vamp.end_seconds)),
        );
        self.perf_metrics.transport_snapshot_build_millis = started_at.elapsed().as_millis();
        // Same as the song view: a serialization only to count bytes, under
        // the session lock and on every poll. Nobody reads it outside the
        // debug log, so it is only paid there.
        if jump_debug_logging_enabled() {
            self.perf_metrics.transport_snapshot_bytes = to_vec(&snapshot)
                .map(|bytes| bytes.len())
                .unwrap_or_default();
        }
        snapshot
    }

    pub(super) fn record_import_metrics(&mut self, metrics: &ImportOperationMetrics) {
        self.perf_metrics.copy_millis = metrics.copy_millis;
        self.perf_metrics.wav_analysis_millis = metrics.wav_analysis_millis;
        self.perf_metrics.waveform_write_millis = metrics.waveform_write_millis;
        self.perf_metrics.song_save_millis = metrics.song_save_millis;
    }

    pub(super) fn current_song_file_path(&self) -> Result<PathBuf, DesktopError> {
        if let Some(song_file_path) = self.song_file_path.clone() {
            return Ok(song_file_path);
        }

        self.song_dir
            .as_ref()
            .map(|song_dir| song_dir.join(SONG_FILE_NAME))
            .ok_or(DesktopError::NoSongLoaded)
    }

    pub(super) fn prime_waveform_cache(
        &mut self,
        song_dir: &Path,
        _song: &Song,
    ) -> Result<(), DesktopError> {
        // We used to eagerly load every .peaks file off disk here during
        // load_song_from_path, then load them AGAIN in
        // ensure_project_waveforms_ready after sources finished decoding —
        // 2× syscalls per file with no functional benefit. Now we just reset
        // the cache; the real load happens once, in parallel, post-sources.
        self.waveform_cache.reset(song_dir);
        Ok(())
    }

    /// Populate the in-memory waveform cache from the per-file global cache
    /// (migrating any project-local/packaged `.ltpeaks` in). READ-ONLY: never
    /// analyses audio, so it stays cheap under the session lock. Returns the keys
    /// that had no cache yet (misses) so the caller can decide how to generate
    /// them — on the project-open path that means enqueueing background jobs.
    pub(super) fn populate_waveform_cache_readonly(
        &mut self,
        song_dir: &Path,
        song: &Song,
    ) -> Vec<String> {
        self.waveform_cache.reset_if_song_changed(song_dir);
        let keys = unique_waveform_keys(song);
        let cache_root = decoding_cache_root();
        let parallel_results: Vec<(String, Option<(WaveformCacheToken, WaveformSummary)>)> = keys
            .par_iter()
            .map(|key| {
                let summary = load_global_waveform(&cache_root, song_dir, Path::new(key)).ok();
                let token = build_waveform_cache_token(song_dir, key).ok();
                let entry = match (token, summary) {
                    (Some(t), Some(s)) => Some((t, s)),
                    _ => None,
                };
                (key.clone(), entry)
            })
            .collect();

        let mut misses = Vec::new();
        for (key, entry) in parallel_results {
            if let Some((token, summary)) = entry {
                self.perf_metrics.waveform_cache_hits += 1;
                self.waveform_cache
                    .entries
                    .insert(key, CachedWaveformSummary { token, summary });
            } else {
                self.perf_metrics.waveform_cache_misses += 1;
                misses.push(key);
            }
        }
        misses
    }

    /// Project-open waveform readiness. Reads the global cache (cheap), then for
    /// any miss enqueues generation on the BACKGROUND worker (which does not hold
    /// the session lock). The worker emits WAVEFORM_READY_EVENT and the frontend
    /// paints each waveform as it lands. Waveforms are purely visual — playback
    /// readiness is handled separately by prepare_playback_at + prearm — so this
    /// never blocks the open on audio analysis and the UI stays responsive.
    pub(super) fn ensure_project_waveforms_ready(
        &mut self,
        app: &AppHandle,
        song_dir: &Path,
        song: &Song,
    ) -> Result<(), DesktopError> {
        let misses = self.populate_waveform_cache_readonly(song_dir, song);
        let desktop_state = app.state::<DesktopState>();
        let jobs = &desktop_state.waveform_jobs;
        for key in misses {
            // Best-effort: a full/unavailable worker must not fail the open.
            let _ = jobs.enqueue(app.clone(), song_dir.to_path_buf(), key);
        }
        Ok(())
    }

    fn prune_waveform_cache_for_current_song(&mut self) {
        let Some(song_dir) = self.song_dir.as_ref() else {
            self.waveform_cache.entries.clear();
            return;
        };
        if self.waveform_cache.song_dir.as_deref() != Some(song_dir.as_path()) {
            self.waveform_cache.reset(song_dir);
        }

        let Some(song) = self.engine.song() else {
            self.waveform_cache.entries.clear();
            return;
        };

        let valid_keys = song
            .clips
            .iter()
            .map(|clip| waveform_key_for_file_path(&clip.file_path))
            .collect::<std::collections::HashSet<_>>();
        self.waveform_cache
            .entries
            .retain(|key, _| valid_keys.contains(key));
    }

    fn load_waveform_summary_cached(
        &mut self,
        song_dir: &Path,
        waveform_key: &str,
        allow_regenerate: bool,
    ) -> Result<&WaveformSummary, DesktopError> {
        self.waveform_cache.reset_if_song_changed(song_dir);
        if let Ok(token) = build_waveform_cache_token(song_dir, waveform_key) {
            if self
                .waveform_cache
                .entries
                .get(waveform_key)
                .is_some_and(|entry| entry.token == token)
            {
                self.perf_metrics.waveform_cache_hits += 1;
                return Ok(&self
                    .waveform_cache
                    .entries
                    .get(waveform_key)
                    .expect("waveform cache entry should exist")
                    .summary);
            }
        }

        self.perf_metrics.waveform_cache_misses += 1;
        let cache_root = decoding_cache_root();
        let key_path = Path::new(waveform_key);
        let summary = if allow_regenerate {
            // Read the global cache (migrating a project-local one), analysing the
            // source as a last resort.
            load_or_generate_global_waveform(&cache_root, song_dir, key_path)?
        } else {
            // Read-only: never analyse here so the caller can fall back to native
            // engine peaks for sources symphonia can't decode.
            load_global_waveform(&cache_root, song_dir, key_path)?
        };
        let refreshed_token = build_waveform_cache_token(song_dir, waveform_key)?;

        self.waveform_cache.entries.insert(
            waveform_key.to_string(),
            CachedWaveformSummary {
                token: refreshed_token,
                summary,
            },
        );

        Ok(&self
            .waveform_cache
            .entries
            .get(waveform_key)
            .expect("waveform cache entry should exist")
            .summary)
    }

    fn reposition_audio(
        &mut self,
        audio: &AudioController,
        reason: PlaybackStartReason,
    ) -> Result<(), DesktopError> {
        let song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let runtime_position_seconds =
            self.runtime_seconds_for_engine_position(self.engine.position_seconds());
        audio.seek(song, runtime_position_seconds, reason)?;
        Ok(())
    }

    // restart_audio() was removed: structural edits now route through the
    // incremental upsert (persist_song_update -> upsert_song_tracks +
    // reposition_audio), so nothing needs the destructive
    // replace_song_buffers (full LoadSession) + restart path anymore. Opening a
    // project still uses load_song_from_path, which is where a full rebuild
    // belongs. Keeping restart_audio around would leave the clear()+re-decode
    // stall one careless call away. See
    // docs/HANDOFF_import_while_playing_glitches.md.
}

/// Taxonomy of runtime update kinds. Documents what a given operation does to the C++ runtime.
///
/// This is the canonical classification for the ownership contract:
/// - **RealtimeBridgeOnly**: sent from a Category A Tauri command — no model mutation, no undo.
/// - **CommitWithTargetedCommand**: pointer-up / commit path — model + one Category A command.
/// - **PitchRuntimeUpdate**: transpose change — model + one Category B pitch command.
/// - **StructuralSessionReload**: source/track CRUD — model + full `LoadSession` rebuild.
///
/// Used for diagnostics comments and future assertion points. Not stored at runtime.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeUpdateKind {
    /// Category A: bridge-only. No Rust model mutation, no undo entry, no LoadSession.
    /// Examples: slider drag, mute/solo toggle during drag, metronome toggle.
    RealtimeBridgeOnly,
    /// Category B (commit): Rust model updated + one targeted Category A command to C++.
    /// Examples: pointer-up on volume/pan/mute/solo, track name commit.
    CommitWithTargetedCommand,
    /// Category B (pitch): Rust model updated + SetRegionTranspose/SetSongTranspose to C++.
    /// May trigger C++ pitch stream rebuild but NOT a full LoadSession.
    PitchRuntimeUpdate,
    /// Category C: Rust model updated + full `LoadSession` (source/track/clip CRUD).
    /// Examples: add track, delete clip, move clip to different source.
    StructuralSessionReload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AudioChangeImpact {
    /// Gain/pan/mute/solo/transpose_enabled changed. C++ already received a realtime command.
    /// No LoadSession needed — skip replace_song_buffers and restart_audio entirely.
    MixerOnly,
    /// Marker/region/BPM/tempo changes that don't move clips. No source reload needed.
    TransportOnly,
    /// Clips moved or resized. If playing, re-send LoadSession to update render windows.
    TimelineWindow,
    /// Sources added/removed, tracks added/deleted. Always triggers full source reload.
    StructureRebuild,
}

/// Whether a song update is the final word on an edit, or one frame of a
/// gesture that is still happening.
///
/// The engine treats these differently: on a `Preview` it leaves Bungee voices
/// whose clip mapping moved exactly where they are, because re-anchoring them
/// on every tick of a drag is audible as a buzz; on a `Commit` it repositions
/// them once, cleanly.
///
/// This used to be inferred from whether the update wrote an undo entry, which
/// is a different question with a different answer. Undo/redo, the MIDI clip
/// commit and the warp toggle all skip history deliberately and were therefore
/// all mistaken for drags in progress — so the voices were never repositioned
/// and the engine was left holding the pre-edit mapping for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UpdatePhase {
    /// More updates are coming for this same gesture.
    Preview,
    /// The edit is settled.
    Commit,
}

pub(super) fn build_empty_song(song_id: String, title: String) -> Song {
    Song {
        id: song_id,
        title,
        artist: None,
        key: None,
        bpm: 120.0,
        time_signature: "4/4".into(),
        duration_seconds: 60.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![],
        tracks: vec![],
        clips: vec![],
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![],
    }
}

/// Reduce a full session `Song` to a reusable template: keep the organizational
/// structure (tracks, folder hierarchy via `parent_track_id`, routing via
/// `audio_to`, names, colors, kinds) and drop everything song-specific (clips,
/// regions, markers, tempo map and per-track mix). The result is what gets
/// serialized into a portable `.lttemplate` file.
pub(super) fn strip_song_to_template(mut song: Song) -> Song {
    // Before regions and clips go: what the song templates added to a session
    // is told apart by them.
    keep_one_song_of_template_tracks(&mut song);
    song.title = "Plantilla".into();
    song.artist = None;
    song.key = None;
    song.bpm = 120.0;
    song.time_signature = "4/4".into();
    song.duration_seconds = 60.0;
    song.tempo_markers.clear();
    song.time_signature_markers.clear();
    song.regions.clear();
    song.clips.clear();
    // MIDI clips are song content, not structure: the MIDI track survives (so
    // its name/routing is part of the template) but its messages do not.
    song.midi_clips.clear();
    // Same for video: the video track is structure, the clips are content.
    song.video_clips.clear();
    song.section_markers.clear();

    for track in song.tracks.iter_mut() {
        // Structure/routing survive, and so do pan and T: where a part sits in
        // the stereo image and whether it follows the transposition (the
        // click and the guide must not) belong to the part, not to one song.
        // Level and mute/solo are the mix of the night: back to defaults.
        track.volume = 1.0;
        track.muted = false;
        track.solo = false;
        // Auto-created tracks vanish once empty; a template has no clips, so
        // pin every track as explicit to preserve the whole layout.
        track.auto_created = false;
        // A template has no songs, so a track can't belong to one. The match
        // aliases stay: they are layout, and the reason a template is useful
        // when stems are dropped.
        track.song_region_id = None;
    }

    song
}

/// A session laid out by a song template in a per-song track mode holds one
/// copy of the template per song, and in «carpeta por canción» each copy sits
/// in a folder named after its song. Saved as is, the template would carry
/// every copy and the folder, and the next song would get «Song B > Song A >
/// Drums». So:
/// - only the tracks of the first song that has any survive (plus the shared
///   ones), and that song's folder is unwrapped: its tracks go to the root and
///   what summed through it goes back to the master;
/// - the stem lanes go too (audio tracks without aliases that hold audio
///   inside an alias folder, or made for a song): the template recreates them
///   from the stem names on every drop.
///
/// Only for a session the song templates laid out, i.e. one with match
/// aliases. Without them a session template keeps every track, of every song,
/// as it always did.
fn keep_one_song_of_template_tracks(song: &mut Song) {
    if !song.tracks.iter().any(|track| !track.match_aliases.is_empty()) {
        return;
    }
    let mut regions: Vec<&SongRegion> = song.regions.iter().collect();
    regions.sort_by(|left, right| left.start_seconds.total_cmp(&right.start_seconds));
    let owned: HashSet<&str> = song
        .tracks
        .iter()
        .filter_map(|track| track.song_region_id.as_deref())
        .collect();
    let kept_song = regions
        .iter()
        .find(|region| owned.contains(region.id.as_str()))
        .map(|region| (region.id.clone(), region.name.clone()))
        .or_else(|| {
            song.tracks
                .iter()
                .find_map(|track| track.song_region_id.clone())
                .map(|id| (id, String::new()))
        });

    if let Some((kept_id, kept_name)) = kept_song {
        // Other songs' tracks, and anything hanging from them.
        let mut removed: HashSet<String> = song
            .tracks
            .iter()
            .filter(|track| {
                track
                    .song_region_id
                    .as_deref()
                    .is_some_and(|id| id != kept_id)
            })
            .map(|track| track.id.clone())
            .collect();
        loop {
            let before = removed.len();
            for track in &song.tracks {
                if track
                    .parent_track_id
                    .as_ref()
                    .is_some_and(|parent| removed.contains(parent))
                {
                    removed.insert(track.id.clone());
                }
            }
            if removed.len() == before {
                break;
            }
        }
        song.tracks.retain(|track| !removed.contains(&track.id));

        let song_folder = song
            .tracks
            .iter()
            .find(|track| {
                track.kind == TrackKind::Folder
                    && track.parent_track_id.is_none()
                    && track.match_aliases.is_empty()
                    && track.song_region_id.as_deref() == Some(kept_id.as_str())
                    && track.name == kept_name
            })
            .map(|track| track.id.clone());
        if let Some(folder_id) = song_folder {
            song.tracks.retain(|track| track.id != folder_id);
            for track in &mut song.tracks {
                if track.parent_track_id.as_deref() == Some(folder_id.as_str()) {
                    track.parent_track_id = None;
                    if track.audio_to.trim().eq_ignore_ascii_case("inherit") {
                        track.audio_to = "master".to_string();
                    }
                }
            }
        }
    }

    let with_audio: HashSet<&str> = song
        .clips
        .iter()
        .map(|clip| clip.track_id.as_str())
        .collect();
    let alias_folders: HashSet<&str> = song
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Folder && !track.match_aliases.is_empty())
        .map(|track| track.id.as_str())
        .collect();
    let lanes: HashSet<String> = song
        .tracks
        .iter()
        .filter(|track| {
            track.kind == TrackKind::Audio
                && track.match_aliases.is_empty()
                && with_audio.contains(track.id.as_str())
                && (track.song_region_id.is_some()
                    || track
                        .parent_track_id
                        .as_deref()
                        .is_some_and(|parent| alias_folders.contains(parent)))
        })
        .map(|track| track.id.clone())
        .collect();
    song.tracks.retain(|track| !lanes.contains(&track.id));
}

/// Turn a loaded `.lttemplate` document into the seed `Song` for a fresh
/// project: re-apply the template stripping (defensively, in case the file was
/// hand-edited or carried residue) and stamp it with a new id and the project
/// title chosen at creation time.
pub(super) fn build_template_song(template: Song, song_id: String, title: String) -> Song {
    let mut song = strip_song_to_template(template);
    song.id = song_id;
    song.title = title;
    song
}

pub(crate) fn emit_library_import_progress(app: &AppHandle, percent: u8, message: String) {
    let payload = LibraryImportProgressEvent { percent, message };

    if let Err(error) = app.emit(LIBRARY_IMPORT_PROGRESS_EVENT, payload) {
        eprintln!("[libretracks-library] failed to emit import progress: {error}");
    }
}

/// Emit a project-load progress update carrying only a percent + message (the
/// source/cache counters stay 0). Used by the off-lock package decompression
/// phase to drive the same progress overlay as the rest of the import.
pub(crate) fn emit_project_load_message(app: &AppHandle, percent: u8, message: String) {
    emit_project_load_progress(app, percent, message, 0, 0, 0, 0);
}

pub(super) fn emit_project_load_progress(
    app: &AppHandle,
    percent: u8,
    message: String,
    sources_ready: usize,
    sources_total: usize,
    ram_cache_mb: usize,
    disk_cache_mb: usize,
) {
    let emitted_at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let payload = ProjectLoadProgressEvent {
        percent: percent.min(100),
        message,
        sources_ready,
        sources_total,
        ram_cache_mb,
        disk_cache_mb,
        emitted_at_unix_ms,
    };

    if let Some(state) = app.try_state::<DesktopState>() {
        if let Ok(mut progress) = state.project_load_progress.lock() {
            *progress = Some(payload.clone());
        }
    }

    if let Err(error) = app.emit(PROJECT_LOAD_PROGRESS_EVENT, payload) {
        eprintln!("[libretracks-project] failed to emit load progress: {error}");
    }
}

/// Absolute path of the external volume the user chose for new sessions, or
/// `None` for "whatever Android calls primary". Android only.
#[cfg(target_os = "android")]
pub(crate) fn selected_session_volume(app: &AppHandle) -> Option<String> {
    app.try_state::<crate::infra::settings::AppSettingsStore>()
        .and_then(|store| store.current().ok())
        .and_then(|settings| settings.session_storage_volume)
}

pub(super) fn project_root(app: &AppHandle) -> PathBuf {
    // Android keeps session data in the app-specific EXTERNAL files dir. It is
    // still the app's own sandbox, so it costs no permission — which matters,
    // because Play will not grant a DAW all-files access. Falls through to the
    // internal dir when no external location is available, and sessions already
    // written elsewhere stay reachable via [`legacy_project_roots`].
    //
    // Which external volume is a user setting on devices with more than one
    // (a microSD slot). `selected_external_files_dir` re-checks availability on
    // every call, so a card pulled out degrades to the primary volume instead
    // of leaving the app pointing at a path that is no longer there.
    #[cfg(target_os = "android")]
    {
        let selected = selected_session_volume(app);
        if let Some(external) =
            crate::platform::android_storage::selected_external_files_dir(selected.as_deref())
        {
            return external;
        }
    }
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("LibreTracks"))
}

pub(super) fn automation_target_source_seconds(
    song: &Song,
    target: &AutomationJumpTarget,
) -> Result<f64, DesktopError> {
    match target {
        AutomationJumpTarget::Marker { marker_id } => song
            .section_markers
            .iter()
            .find(|marker| marker.id == *marker_id)
            .map(|marker| marker.start_seconds)
            .ok_or_else(|| DesktopError::SectionNotFound(marker_id.clone())),
        AutomationJumpTarget::Region { region_id } => song
            .regions
            .iter()
            .find(|region| region.id == *region_id)
            .map(|region| region.start_seconds)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.clone())),
        AutomationJumpTarget::Frame { seconds } if seconds.is_finite() && *seconds >= 0.0 => {
            Ok(*seconds)
        }
        AutomationJumpTarget::Frame { .. } => Err(DesktopError::AudioCommand(
            "automation frame target must be a finite, non-negative number".into(),
        )),
    }
}

/// Sounds of `lt::SoundPreset` (and `METRONOME_SOUND_PRESETS` in the shared
/// models): sine … clickTrack. A cue naming one past the end would play nothing.
const METRONOME_SOUND_PRESET_COUNT: i32 = 8;

/// Longest vamp, in bars, a cue may start.
const MAX_VAMP_CUE_BARS: u32 = 64;

pub(super) fn validate_automation_cue(
    song: &Song,
    automation: &AutomationDocument,
    cue: &AutomationCue,
) -> Result<(), DesktopError> {
    if cue.id.trim().is_empty() {
        return Err(DesktopError::AudioCommand(
            "automation cue id is required".into(),
        ));
    }
    if !cue.at_seconds.is_finite() || cue.at_seconds < 0.0 {
        return Err(DesktopError::AudioCommand(
            "automation cue time must be a finite, non-negative number".into(),
        ));
    }
    if cue.max_runs == Some(0) {
        return Err(DesktopError::AudioCommand(
            "automation cue max runs must be at least 1 (omit for unlimited)".into(),
        ));
    }
    if cue.actions.is_empty() {
        return Err(DesktopError::AudioCommand(
            "automation cue must have at least one action".into(),
        ));
    }

    let track_exists = |track_id: &str| song.tracks.iter().any(|track| track.id == track_id);
    let scene_exists = |scene_id: &str| automation.mix_scenes.iter().any(|s| s.id == scene_id);

    let mut jump_count = 0usize;
    let last_index = cue.actions.len() - 1;
    for (index, action) in cue.actions.iter().enumerate() {
        match action {
            AutomationAction::Jump {
                target,
                transition,
                mix_scene_id,
            } => {
                jump_count += 1;
                // The jump must be the terminal action (it's scheduled
                // sample-exact as the job's culmination).
                if index != last_index {
                    return Err(DesktopError::AudioCommand(
                        "the jump action must be the last action of the cue".into(),
                    ));
                }
                automation_target_source_seconds(song, target)?;
                if transition.mode == AutomationTransitionMode::FadeOut
                    && transition
                        .duration_seconds
                        .is_some_and(|duration| !duration.is_finite() || duration < 0.0)
                {
                    return Err(DesktopError::AudioCommand(
                        "automation fade duration must be a finite, non-negative number".into(),
                    ));
                }
                if let Some(scene_id) = mix_scene_id {
                    if !scene_exists(scene_id) {
                        return Err(DesktopError::AudioCommand(format!(
                            "mix scene not found: {scene_id}"
                        )));
                    }
                }
            }
            AutomationAction::SetTrackMute { track_id, .. }
            | AutomationAction::SetTrackSolo { track_id, .. }
            | AutomationAction::SetTrackEqEnabled { track_id, .. } => {
                if !track_exists(track_id) {
                    return Err(DesktopError::AudioCommand(format!(
                        "track not found: {track_id}"
                    )));
                }
            }
            AutomationAction::SetTrackMix {
                track_id,
                volume,
                pan,
                ramp_seconds,
            } => {
                if !track_exists(track_id) {
                    return Err(DesktopError::AudioCommand(format!(
                        "track not found: {track_id}"
                    )));
                }
                for (value, label) in [(volume, "volume"), (pan, "pan")] {
                    if value.is_some_and(|v| !v.is_finite()) {
                        return Err(DesktopError::AudioCommand(format!(
                            "automation {label} must be a finite number"
                        )));
                    }
                }
                if ramp_seconds.is_some_and(|r| !r.is_finite() || r < 0.0) {
                    return Err(DesktopError::AudioCommand(
                        "automation ramp must be a finite, non-negative number".into(),
                    ));
                }
            }
            AutomationAction::SetTrackEq {
                track_id,
                ramp_seconds,
                ..
            } => {
                if !track_exists(track_id) {
                    return Err(DesktopError::AudioCommand(format!(
                        "track not found: {track_id}"
                    )));
                }
                if ramp_seconds.is_some_and(|r| !r.is_finite() || r < 0.0) {
                    return Err(DesktopError::AudioCommand(
                        "automation ramp must be a finite, non-negative number".into(),
                    ));
                }
            }
            AutomationAction::SetSongVolume {
                volume,
                ramp_seconds,
            } => {
                if !volume.is_finite() || !(0.0..=10.0).contains(volume) {
                    return Err(DesktopError::AudioCommand(
                        "automation song volume must be between 0 and 10".into(),
                    ));
                }
                if ramp_seconds.is_some_and(|r| !r.is_finite() || r < 0.0) {
                    return Err(DesktopError::AudioCommand(
                        "automation ramp must be a finite, non-negative number".into(),
                    ));
                }
            }
            AutomationAction::ApplyScene {
                scene_id,
                ramp_seconds,
                ..
            } => {
                if !scene_exists(scene_id) {
                    return Err(DesktopError::AudioCommand(format!(
                        "mix scene not found: {scene_id}"
                    )));
                }
                if ramp_seconds.is_some_and(|r| !r.is_finite() || r < 0.0) {
                    return Err(DesktopError::AudioCommand(
                        "automation scene ramp must be a finite, non-negative number".into(),
                    ));
                }
            }
            AutomationAction::SetPad {
                pad_id,
                pad_key,
                volume,
                output,
                fade_in_seconds,
                fade_out_seconds,
                ..
            } => {
                if pad_id.trim().is_empty() {
                    return Err(DesktopError::AudioCommand(
                        "automation pad pack is required".into(),
                    ));
                }
                if !(0..=11).contains(pad_key) {
                    return Err(DesktopError::AudioCommand(
                        "automation pad key must be between 0 and 11".into(),
                    ));
                }
                if !volume.is_finite() || !(0.0..=10.0).contains(volume) {
                    return Err(DesktopError::AudioCommand(
                        "automation pad volume must be between 0 and 10".into(),
                    ));
                }
                if output.trim().is_empty() {
                    return Err(DesktopError::AudioCommand(
                        "automation pad output is required".into(),
                    ));
                }
                for (fade, label) in [(fade_in_seconds, "fade-in"), (fade_out_seconds, "fade-out")]
                {
                    if let Some(seconds) = fade {
                        if !seconds.is_finite() || !(0.0..=30.0).contains(seconds) {
                            return Err(DesktopError::AudioCommand(format!(
                                "automation pad {label} must be between 0 and 30 seconds"
                            )));
                        }
                    }
                }
            }
            AutomationAction::SetMetronome {
                enabled,
                accent_enabled,
                accent_preset,
                beat_preset,
                subdivision,
                subdivision_preset,
                output,
            } => {
                if enabled.is_none()
                    && accent_enabled.is_none()
                    && accent_preset.is_none()
                    && beat_preset.is_none()
                    && subdivision.is_none()
                    && subdivision_preset.is_none()
                    && output.is_none()
                {
                    return Err(DesktopError::AudioCommand(
                        "automation click action must change at least one setting".into(),
                    ));
                }
                for (preset, label) in [
                    (accent_preset, "accent"),
                    (beat_preset, "beat"),
                    (subdivision_preset, "subdivision"),
                ] {
                    if preset.is_some_and(|p| !(0..METRONOME_SOUND_PRESET_COUNT).contains(&p)) {
                        return Err(DesktopError::AudioCommand(format!(
                            "automation click {label} sound is not a known preset"
                        )));
                    }
                }
                if subdivision.is_some_and(|s| !(1..=4).contains(&s)) {
                    return Err(DesktopError::AudioCommand(
                        "automation click subdivision must be between 1 and 4".into(),
                    ));
                }
                if output.as_ref().is_some_and(|o| o.trim().is_empty()) {
                    return Err(DesktopError::AudioCommand(
                        "automation click output must not be empty".into(),
                    ));
                }
            }
            AutomationAction::SetVoiceGuide {
                enabled,
                language,
                output,
                lead_bars,
                count_in_enabled,
                count_style,
            } => {
                if enabled.is_none()
                    && language.is_none()
                    && output.is_none()
                    && lead_bars.is_none()
                    && count_in_enabled.is_none()
                    && count_style.is_none()
                {
                    return Err(DesktopError::AudioCommand(
                        "automation voice guide action must change at least one setting".into(),
                    ));
                }
                if language
                    .as_deref()
                    .is_some_and(|lang| !crate::commands::languages::is_language_code(lang))
                {
                    return Err(DesktopError::AudioCommand(
                        "automation voice guide language is not valid".into(),
                    ));
                }
                if lead_bars.is_some_and(|bars| !(1..=2).contains(&bars)) {
                    return Err(DesktopError::AudioCommand(
                        "automation voice guide lead-in must be 1 or 2 bars".into(),
                    ));
                }
                if output.as_ref().is_some_and(|o| o.trim().is_empty()) {
                    return Err(DesktopError::AudioCommand(
                        "automation voice guide output must not be empty".into(),
                    ));
                }
            }
            AutomationAction::StartVamp { bars } => {
                if cue.jump_action().is_some() {
                    return Err(DesktopError::AudioCommand(
                        "a cue cannot start the vamp and jump away".into(),
                    ));
                }
                if bars.is_some_and(|bars| !(1..=MAX_VAMP_CUE_BARS).contains(&bars)) {
                    return Err(DesktopError::AudioCommand(format!(
                        "automation vamp bars must be between 1 and {MAX_VAMP_CUE_BARS}"
                    )));
                }
            }
            // From a newer version: kept as it is, there is nothing to check.
            AutomationAction::Unknown(_) => {}
            AutomationAction::Wait { duration_seconds } => {
                if !duration_seconds.is_finite() || *duration_seconds < 0.0 {
                    return Err(DesktopError::AudioCommand(
                        "automation wait must be a finite, non-negative number".into(),
                    ));
                }
            }
        }
    }
    if jump_count > 1 {
        return Err(DesktopError::AudioCommand(
            "a cue may contain at most one jump action".into(),
        ));
    }

    Ok(())
}

pub(super) fn timestamp_suffix() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

/// `track_<millis>`, moved past any id the song already has: two tracks made
/// within the same millisecond (two video extractions committed back to back)
/// would otherwise share an id and the engine rejects the song.
pub(super) fn unique_track_id(tracks: &[libretracks_core::Track]) -> String {
    let mut stamp = timestamp_suffix();
    loop {
        let id = format!("track_{stamp}");
        if !tracks.iter().any(|track| track.id == id) {
            return id;
        }
        stamp += 1;
    }
}

pub(super) fn set_song_tempo_at_source_position(song: &mut Song, start_seconds: f64, bpm: f64) {
    if start_seconds <= 0.0001 {
        song.bpm = bpm;
        return;
    }

    if let Some(existing_marker) = song
        .tempo_markers
        .iter_mut()
        .find(|marker| (marker.start_seconds - start_seconds).abs() < 0.0001)
    {
        existing_marker.bpm = bpm;
    } else {
        song.tempo_markers.push(TempoMarker {
            id: format!("tempo_marker_{}", timestamp_suffix()),
            start_seconds,
            bpm,
            ramp: false,
            source_bpm: None,
        });
        song.tempo_markers.sort_by(|left, right| {
            left.start_seconds
                .partial_cmp(&right.start_seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
}

pub(super) fn validate_time_signature(signature: &str) -> Result<(), DesktopError> {
    let (numerator, denominator) = signature
        .split_once('/')
        .ok_or_else(|| DesktopError::AudioCommand("time signature is invalid".into()))?;
    let numerator = numerator
        .parse::<u32>()
        .map_err(|_| DesktopError::AudioCommand("time signature is invalid".into()))?;
    let denominator = denominator
        .parse::<u32>()
        .map_err(|_| DesktopError::AudioCommand("time signature is invalid".into()))?;
    if numerator == 0 || denominator == 0 {
        return Err(DesktopError::AudioCommand(
            "time signature is invalid".into(),
        ));
    }
    Ok(())
}

fn playback_state_label(state: PlaybackState) -> &'static str {
    match state {
        PlaybackState::Empty => "empty",
        PlaybackState::Stopped => "stopped",
        PlaybackState::Playing => "playing",
        PlaybackState::Paused => "paused",
    }
}

impl WaveformMemoryCache {
    pub(crate) fn summary(&self, waveform_key: &str) -> Option<&WaveformSummary> {
        self.entries.get(waveform_key).map(|cached| &cached.summary)
    }

    /// Si la fuente es estéreo: los picos del canal derecho están vacíos en
    /// las mono. `None` = su onda aún no está en la caché.
    pub(crate) fn is_stereo(&self, waveform_key: &str) -> Option<bool> {
        self.summary(waveform_key)
            .and_then(|summary| summary.primary_lod())
            .map(|lod| !lod.max_peaks_right.is_empty())
    }

    #[cfg(test)]
    pub(crate) fn insert_for_test(&mut self, waveform_key: &str, summary: WaveformSummary) {
        self.entries.insert(
            waveform_key.to_string(),
            CachedWaveformSummary {
                token: WaveformCacheToken {
                    audio_size: 0,
                    audio_modified_millis: 0,
                    waveform_size: 0,
                    waveform_modified_millis: 0,
                },
                summary,
            },
        );
    }

    pub(crate) fn source_duration_seconds(&self, waveform_key: &str) -> Option<f64> {
        self.entries
            .get(waveform_key)
            .map(|cached| cached.summary.duration_seconds)
    }

    fn reset(&mut self, song_dir: &Path) {
        self.song_dir = Some(song_dir.to_path_buf());
        self.entries.clear();
    }

    fn reset_if_song_changed(&mut self, song_dir: &Path) {
        if self.song_dir.as_deref() != Some(song_dir) {
            self.reset(song_dir);
        }
    }

    fn remove(&mut self, song_dir: &Path, waveform_key: &str) {
        if self.song_dir.as_deref() == Some(song_dir) {
            self.entries.remove(waveform_key);
        }
    }
}

fn build_waveform_cache_token(
    song_dir: &Path,
    waveform_key: &str,
) -> Result<WaveformCacheToken, DesktopError> {
    let audio_path = resolve_audio_file_path(song_dir, waveform_key);
    let audio_metadata = fs::metadata(&audio_path)?;
    let waveform_path = global_waveform_file_path(&decoding_cache_root(), &audio_path);
    let waveform_metadata = fs::metadata(&waveform_path)?;

    Ok(WaveformCacheToken {
        audio_size: audio_metadata.len(),
        audio_modified_millis: modified_millis(&audio_metadata)?,
        waveform_size: waveform_metadata.len(),
        waveform_modified_millis: modified_millis(&waveform_metadata)?,
    })
}

/// De la ruta que guarda la sesión a una ruta que se puede abrir.
///
/// Tres formas de entrada, y ésta es la ÚNICA función que las conoce:
///
/// - **relativa** (`audio/voz.wav`) — una copia que la sesión posee; se
///   resuelve contra su carpeta.
/// - **absoluta** — el original del usuario, referenciado; se devuelve tal cual.
///   Es lo que hace escritorio desde siempre, y iOS.
/// - **`content://`** — el original del usuario en Android, referenciado. No es
///   una ruta: se abre por el `ContentResolver` y se devuelve
///   `/proc/self/fd/<n>`, que sí lo es.
///
/// Que la tercera se traduzca AQUÍ es lo que evita tener que enseñar URIs a los
/// 26 llamantes de esta función, a Symphonia y al motor en C++. Para todos
/// ellos sigue siendo una ruta que `open()` acepta. Ver
/// `platform/android_content_uri`.
///
/// Si el `content://` ya no se puede abrir (el usuario revocó el acceso, o
/// borró el fichero) se devuelve el URI como ruta: no existirá, que es
/// exactamente lo que es —un fichero que falta— y lo que el gestor del paso 08
/// sabe tratar.
pub(crate) fn resolve_audio_file_path(song_dir: &Path, file_path: &str) -> PathBuf {
    #[cfg(target_os = "android")]
    if crate::platform::content_uri::is_content_uri(file_path) {
        if let Some(local) = crate::platform::android_content_uri::local_path_for(file_path) {
            return local;
        }
        return PathBuf::from(file_path);
    }

    let path = Path::new(file_path);
    if !path.is_absolute() {
        return song_dir.join(path);
    }
    // iOS: an original referenced from "On my iPhone" lives inside the app's
    // container, whose path changes when an update changes its UUID.
    #[cfg(target_os = "ios")]
    let path = crate::platform::ios_container::current_location(path);
    #[cfg(not(target_os = "ios"))]
    let path = path.to_path_buf();
    path
}

/// Root directory for the on-disk caches (PCM `.rf64` and per-file waveform
/// `.ltpeaks`), honouring the configurable decoding-cache folder. The engine
/// reports `<cache_root>/source-cache`; we take its parent so the waveform
/// cache lives alongside it under the same configurable root. Falls back to the
/// engine value verbatim (then to a temp dir) if the parent can't be derived.
pub(crate) fn decoding_cache_root() -> PathBuf {
    let engine_dir = lt_audio_engine_v2::decoding_cache_dir();
    if !engine_dir.is_empty() {
        let path = PathBuf::from(&engine_dir);
        // engine_dir is `<root>/source-cache`; the root is its parent.
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                return parent.to_path_buf();
            }
        }
        return path;
    }
    std::env::temp_dir().join("LibreTracks")
}

fn modified_millis(metadata: &fs::Metadata) -> Result<u128, DesktopError> {
    Ok(metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis())
}

pub(crate) fn slugify(value: &str) -> String {
    let mut slug = String::new();
    let mut last_was_dash = false;

    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            last_was_dash = false;
        } else if !last_was_dash {
            slug.push('-');
            last_was_dash = true;
        }
    }

    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "song".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Default directory the "Crear proyecto" save dialog opens to:
/// `<app_data>/songs`. Exposed so the command layer can build it before
/// spawning the worker thread (the dialog must run on the main thread).
pub(crate) fn create_song_default_directory(app: &AppHandle) -> PathBuf {
    project_root(app).join("songs")
}

/// Directories that hold sessions this device wrote somewhere other than the
/// current [`project_root`].
///
/// Only Android has any, for two reasons that stack:
///
/// - it used to keep sessions under the internal `app_data_dir()`, and
/// - since the storage volume became a setting, the sessions the user made
///   before switching are sitting on the *other* volume.
///
/// Either way the files are fine; what would break is the landing screen,
/// where they would simply vanish. Listing every root is free; copying
/// gigabytes between volumes on the very phones this is meant to help is not.
fn legacy_project_roots(app: &AppHandle) -> Vec<PathBuf> {
    #[cfg(target_os = "android")]
    {
        let current = project_root(app);
        let mut roots: Vec<PathBuf> = Vec::new();

        let internal = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("LibreTracks"));
        if internal != current {
            roots.push(internal);
        }
        for volume in crate::platform::android_storage::external_files_dirs() {
            if volume != current && !roots.contains(&volume) {
                roots.push(volume);
            }
        }
        roots
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Vec::new()
    }
}

/// Summary of a session folder inside the default songs directory, surfaced
/// to the landing screen on platforms without native file dialogs (Android):
/// the user picks from this list instead of an "open file" dialog.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub name: String,
    pub song_file: String,
    pub modified_ms: Option<u64>,
}

/// Folders the landing screen lists sessions from: the current songs directory
/// first, then any legacy root this device used before (Android moved its data
/// once). Also the allow-list for deleting a session: a delete request may only
/// name a folder sitting directly inside one of these.
pub(crate) fn default_session_dirs(app: &AppHandle) -> Vec<PathBuf> {
    let mut dirs = vec![create_song_default_directory(app)];
    dirs.extend(
        legacy_project_roots(app)
            .into_iter()
            .map(|root| root.join("songs")),
    );
    dirs
}

/// List the sessions living in the default songs folder, most recently
/// modified first. Missing folder → empty list (fresh install).
pub(crate) fn list_default_sessions(app: &AppHandle) -> Vec<SessionSummary> {
    let dirs = default_session_dirs(app);

    let mut sessions: Vec<SessionSummary> = Vec::new();
    for dir in &dirs {
        sessions.extend(scan_sessions_in(dir));
    }
    dedupe_sessions_by_name(&mut sessions);
    sessions.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms));
    sessions
}

/// Every session folder directly inside `dir`, unsorted. Missing folder →
/// empty list (a fresh install, or a legacy root this device never used).
fn scan_sessions_in(dir: &Path) -> Vec<SessionSummary> {
    match fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|entry| {
                let folder = entry.path();
                if !folder.is_dir() {
                    return None;
                }
                let song_file = fs::read_dir(&folder)
                    .ok()?
                    .flatten()
                    .map(|entry| entry.path())
                    .find(|path| {
                        path.extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("ltsession"))
                    })?;
                // La demo tiene su propio boton en la pantalla de inicio. En
                // Android esta lista es un escaneo de la carpeta, no los
                // recientes, asi que el filtro de `rememberRecentSession` no
                // llega aqui: sin esto sale dos veces, y con papelera.
                if crate::commands::demo::is_demo_session_file(&song_file) {
                    return None;
                }
                let name = folder.file_name()?.to_str()?.to_string();
                let modified_ms = song_file
                    .metadata()
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as u64);
                Some(SessionSummary {
                    name,
                    song_file: song_file.to_string_lossy().into_owned(),
                    modified_ms,
                })
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Drop later entries repeating an earlier name, so a session that exists in
/// both the current and a legacy root is listed once. Earlier wins, and the
/// caller passes the current root first.
fn dedupe_sessions_by_name(sessions: &mut Vec<SessionSummary>) {
    let mut seen: HashSet<String> = HashSet::new();
    sessions.retain(|session| seen.insert(session.name.to_lowercase()));
}

/// Which folder a "delete this session" request actually refers to.
///
/// The webview hands us the `.ltsession` path it was listing; a session is the
/// FOLDER around it (project file, `audio/`, `cache/`), so that folder is what
/// gets removed. This resolves it and refuses everything that is not one — the
/// command deletes recursively, so every assumption is checked here rather
/// than at the call site:
///
/// - the path must be an existing `.ltsession` file,
/// - `allowed_roots`, when non-empty, is where the folder MUST live (directly
///   inside one of them). Android passes its songs directories: sessions there
///   are app-owned, and a stale or hand-edited path should never be able to
///   point the recursive delete somewhere else. iOS and desktop pass none —
///   sessions live wherever the user put them — and rely on the checks above
///   plus the confirmation dialog,
/// - and the folder may never BE one of those roots (a stray `.ltsession`
///   sitting loose in the songs directory would otherwise take every session
///   on the device with it).
pub(crate) fn resolve_session_dir_to_delete(
    song_file: &Path,
    allowed_roots: &[PathBuf],
) -> Result<Option<PathBuf>, String> {
    let is_session_file = song_file
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ltsession"));
    if !is_session_file {
        return Err("Eso no es un archivo de sesion .ltsession.".to_string());
    }
    // Ya no esta: no hay nada que borrar, y eso es EXITO, no un error. La lista
    // de recientes es lo unico que queda de una sesion que se fue, y en iOS se
    // llena de ellas sola —el contenedor de la app cambia de ruta al
    // reinstalar—; fallando aqui, el boton de borrar no conseguia jamas quitar
    // una entrada muerta de la lista.
    if !song_file.is_file() {
        return Ok(None);
    }

    let song_dir = song_file
        .parent()
        .ok_or_else(|| "No se pudo determinar la carpeta de la sesion.".to_string())?
        .to_path_buf();

    if allowed_roots.iter().any(|root| same_dir(root, &song_dir)) {
        return Err("Esa sesion no esta en su propia carpeta; no se puede borrar.".to_string());
    }

    if !allowed_roots.is_empty() {
        let parent = song_dir.parent().map(Path::to_path_buf);
        let inside_a_root = parent
            .as_deref()
            .is_some_and(|parent| allowed_roots.iter().any(|root| same_dir(root, parent)));
        if !inside_a_root {
            return Err(
                "Solo se pueden borrar las sesiones guardadas en LibreTracks.".to_string(),
            );
        }
    }

    Ok(Some(song_dir))
}

/// Path equality that survives `.`/`..`, trailing separators and (on Windows)
/// case and verbatim prefixes. Falls back to a literal comparison when either
/// side cannot be canonicalized — a root that does not exist yet cannot match
/// an existing folder anyway.
pub(crate) fn same_dir(left: &Path, right: &Path) -> bool {
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

/// Default folder where "Save as template" suggests writing `.lttemplate`
/// files and where the landing screen looks for reusable templates. Users can
/// still save/open templates anywhere; this is just the discoverable home.
pub(crate) fn templates_default_directory(app: &AppHandle) -> PathBuf {
    project_root(app).join("templates")
}

/// Summary of a `.lttemplate` file surfaced to the frontend template picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSummary {
    pub name: String,
    pub path: String,
}

/// List the `.lttemplate` files living in the default templates folder, sorted
/// by name. Missing folder → empty list (not an error): a fresh install simply
/// has no templates yet.
pub(crate) fn list_default_templates(app: &AppHandle) -> Vec<TemplateSummary> {
    let dir = templates_default_directory(app);
    let mut templates: Vec<TemplateSummary> = match fs::read_dir(&dir) {
        Ok(entries) => entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let is_template = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lttemplate"));
                if !is_template {
                    return None;
                }
                let name = path.file_stem()?.to_str()?.to_string();
                Some(TemplateSummary {
                    name,
                    path: path.to_string_lossy().into_owned(),
                })
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    templates.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    templates
}

pub(crate) fn default_project_file_name(title: &str) -> String {
    let trimmed = title.trim();
    let fallback = if trimmed.is_empty() {
        "proyecto"
    } else {
        trimmed
    };
    format!("{fallback}.ltsession")
}

/// File name pre-filled in the "create session" save dialog.
pub(crate) fn default_new_session_file_name(audio: &AudioController) -> String {
    default_project_file_name(default_session_name(ui_locale(audio).as_deref()))
}

pub(super) fn copy_project_audio_files(
    source_song_dir: &Path,
    target_song_dir: &Path,
    song: &Song,
    library_file_paths: &[String],
) -> Result<(), DesktopError> {
    fs::create_dir_all(target_song_dir.join("audio"))?;
    fs::create_dir_all(target_song_dir.join("cache").join("waveforms"))?;

    let mut copies: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    let mut copied_relative_paths = std::collections::HashSet::new();
    // Los vídeos van casi siempre por ruta absoluta (se referencian en su
    // sitio); sólo los que vinieron dentro de un paquete son relativos y
    // tienen que viajar con la sesión igual que el audio.
    let clip_file_paths = song
        .clips
        .iter()
        .map(|clip| clip.file_path.as_str())
        .chain(song.video_clips.iter().map(|clip| clip.file_path.as_str()));
    for clip_file_path in clip_file_paths {
        // El audio de FUERA de la sesión no se copia: la sesión nueva lo sigue
        // referenciando igual que la vieja. Con una ruta absoluta esto ya
        // pasaba de chiripa (`join` con una absoluta la sustituye, y origen y
        // destino salían iguales); con un `content://` no, `fs::copy` fallaba
        // y el `?` tumbaba el «Guardar como» entero.
        if crate::platform::content_uri::is_external_audio_path(clip_file_path) {
            continue;
        }
        let relative_path = Path::new(clip_file_path);
        if !copied_relative_paths.insert(relative_path.to_path_buf()) {
            continue;
        }

        let source_path = source_song_dir.join(relative_path);
        let target_path = target_song_dir.join(relative_path);

        if source_path == target_path {
            continue;
        }

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)?;
        }

        copies.push((source_path, target_path));
    }

    for file_path in library_file_paths {
        if crate::platform::content_uri::is_external_audio_path(file_path) {
            continue;
        }
        let relative_path = Path::new(file_path);
        if !copied_relative_paths.insert(relative_path.to_path_buf()) {
            continue;
        }

        let source_path = source_song_dir.join(relative_path);
        if !source_path.exists() {
            continue;
        }

        let target_path = target_song_dir.join(relative_path);
        if source_path == target_path {
            continue;
        }

        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)?;
        }

        copies.push((source_path, target_path));
    }

    // Medido ANTES de copiar nada: un «Guardar como» de una sesión de varios
    // GB se quedaba a medias con el «No space left on device» del sistema.
    let total_bytes: u64 = copies
        .iter()
        .map(|(source, _)| fs::metadata(source).map(|metadata| metadata.len()).unwrap_or(0))
        .fold(0, u64::saturating_add);
    let largest_bytes = copies
        .iter()
        .map(|(source, _)| fs::metadata(source).map(|metadata| metadata.len()).unwrap_or(0))
        .max()
        .unwrap_or(0);
    libretracks_project::ensure_file_fits_volume(target_song_dir, largest_bytes)?;
    libretracks_project::ensure_free_space(target_song_dir, total_bytes, 128 * 1024 * 1024)?;
    for (source_path, target_path) in copies {
        fs::copy(source_path, target_path)?;
    }

    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod video_tests;
#[cfg(test)]
mod charts_tests;
#[cfg(test)]
mod lyrics_tests;
#[cfg(test)]
mod midi_song_ops_tests;
#[cfg(test)]
mod reference_guard_tests;
#[cfg(test)]
mod cue_library_tests;
#[cfg(test)]
mod cue_place_tests;
#[cfg(test)]
mod cue_rules_tests;
#[cfg(test)]
mod song_template_tests;
#[cfg(test)]
mod song_template_corpus_tests;
#[cfg(test)]
mod ruler_markers_tests;
#[cfg(test)]
mod mix_scene_tests;
#[cfg(test)]
mod channel_mode_tests;
#[cfg(test)]
mod guide_track_tests;
#[cfg(test)]
mod track_eq_tests;
