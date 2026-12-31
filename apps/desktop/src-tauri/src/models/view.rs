use base64::{engine::general_purpose::STANDARD, Engine as _};
use libretracks_audio::{ActiveVamp, JumpTrigger, PendingMarkerJump, TransitionType};
use libretracks_core::lead_time::{has_lead, lead_fire_seconds, LeadTime};
use libretracks_core::song_structure::bars_for_view_duration;
use libretracks_core::{
    audible_clip_duration_seconds, warp_timeline_seconds_at, Clip, Marker, MarkerCategory,
    MarkerKind, MidiClip, MidiEvent, Song, SongRegion, SongStructure, TempoMarker,
    TimeSignatureMarker, TrackKind, VideoClip,
};
use libretracks_project::{WaveformLod, WaveformSummary};
use serde::Serialize;
use std::collections::HashSet;

use crate::audio::automation::{
    AutomationAction, AutomationCue, AutomationDocument, AutomationJumpTarget,
    AutomationTransitionMode, MixScene, SceneMode,
};
use crate::infra::error::DesktopError;
use crate::state::WaveformMemoryCache;

const TIMELINE_TIMEBASE_HZ: u32 = 48_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransportSnapshot {
    pub playback_state: String,
    pub position_seconds: f64,
    pub current_marker: Option<MarkerSummary>,
    pub pending_marker_jump: Option<PendingJumpSummary>,
    pub pending_automation_cue: Option<PendingAutomationCueSummary>,
    pub active_vamp: Option<ActiveVampSummary>,
    pub automation_cues: Vec<AutomationCueSummary>,
    pub mix_scenes: Vec<MixSceneSummary>,
    pub automation_track: Option<AutomationTrackSummary>,
    pub musical_position: MusicalPositionSummary,
    pub transport_clock: TransportClockSummary,
    pub pitch: PitchPrepareSummary,
    pub sources: SourceReadinessSummary,
    pub last_drift_sample: Option<TransportDriftSummary>,
    pub project_revision: u64,
    /// See `DesktopSession::mix_revision`: bumps when automation changes the
    /// mix, so the UI knows to refetch the tracks' mute/solo/volume/pan.
    pub mix_revision: u64,
    /// Mix scenes engaged by hand or by a cue, in the order they were engaged
    /// (plan live-scenes, paso 02).
    pub active_mix_scene_ids: Vec<String>,
    /// A «Fade out y parar» is running: the UI lights its button.
    pub fading_to_stop: bool,
    /// The vamp between songs is holding: paused on a song end with the click
    /// still going until Play.
    pub song_gap_vamp: bool,
    pub song_dir: Option<String>,
    pub song_file_path: Option<String>,
    pub is_native_runtime: bool,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PitchPrepareSummary {
    pub pitch_prepare_active: bool,
    pub pitch_prepare_pending: bool,
    pub pitch_prepare_progress: f64,
    pub pitch_proxy_blocks_ready: u64,
    pub pitch_proxy_blocks_missing: u64,
    pub pitch_proxy_blocks_pending: u64,
    pub pitch_jobs_pending: u64,
    pub pitch_jobs_running: u64,
    pub pitch_jobs_completed: u64,
    pub pitch_jobs_failed: u64,
    pub pitch_prepare_status: String,
    pub pitch_prepare_message: String,
    pub active_pitch_render_path: String,
    pub last_pitch_prepare_reason: String,
    pub last_pitch_proxy_error: String,
    pub last_missing_proxy_key: String,
    pub last_missing_proxy_block_index: i64,
}

/// Aggregate readiness of the engine's audio sources (decode + PCM cache
/// preparation). Drives the global "Preparando audio…" indicator in the
/// transport. Progress is REAL — derived from each source's live
/// `progress_percent` reported by the C++ preparation queue — never an
/// indeterminate spinner.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SourceReadinessSummary {
    /// True when every source has reached a terminal state (or there are none).
    pub sources_ready: bool,
    pub sources_total: usize,
    /// Sources decoded/cached and playable (`ready` | `cache_ready`).
    pub sources_ready_count: usize,
    /// Sources still being prepared (`unloaded` | `loading`).
    pub sources_loading_count: usize,
    pub sources_failed_count: usize,
    /// Aggregate 0-100 across all sources (Σ per-source progress / total).
    pub sources_progress_percent: f64,
    pub cache_ram_used_mb: u64,
    pub cache_disk_used_mb: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TransportClockSummary {
    pub anchor_position_seconds: f64,
    pub playback_rate: f64,
    pub running: bool,
    pub last_seek_position_seconds: Option<f64>,
    pub last_start_position_seconds: Option<f64>,
    pub last_jump_position_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TransportDriftSummary {
    pub event: String,
    pub transport_position_seconds: f64,
    pub engine_position_seconds: f64,
    pub runtime_estimated_position_seconds: Option<f64>,
    pub runtime_running: bool,
    pub transport_minus_engine_seconds: f64,
    pub runtime_minus_transport_seconds: Option<f64>,
    pub runtime_minus_engine_seconds: Option<f64>,
    pub max_observed_delta_seconds: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongView {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub key: Option<String>,
    pub bpm: f64,
    pub time_signature: String,
    pub duration_seconds: f64,
    pub tempo_markers: Vec<TempoMarkerSummary>,
    pub time_signature_markers: Vec<TimeSignatureMarkerSummary>,
    pub regions: Vec<SongRegionSummary>,
    pub section_markers: Vec<MarkerSummary>,
    pub clips: Vec<ClipSummary>,
    pub midi_clips: Vec<MidiClipSummary>,
    pub video_clips: Vec<VideoClipSummary>,
    pub tracks: Vec<TrackSummary>,
    pub automation_cues: Vec<AutomationCueSummary>,
    pub mix_scenes: Vec<MixSceneSummary>,
    /// Present (non-null) only when the user has added the automation track to
    /// the timeline. The track is a synthetic UI lane, not a real `Track`.
    pub automation_track: Option<AutomationTrackSummary>,
    pub waveforms: Vec<WaveformSummaryDto>,
    /// Name of the loaded session (the `.ltsession` folder name), surfaced to
    /// the window title and to the remote. `None` when nothing is loaded from
    /// disk yet — a session always lives in a folder, so the folder name is
    /// the user-facing project name.
    pub session_name: Option<String>,
    pub project_revision: u64,
    /// Set when the session came from a reference package (plan
    /// `reference-mode`): the UI shows the read-only banner and disables what
    /// the backend refuses. Filled by the session, not by `song_to_view`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<libretracks_project::reference::ReferenceMeta>,
    /// Canciones de referencia dentro de una sesión normal (se importó un
    /// `.ltpkg` de referencia): solo esas regiones son de solo lectura.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_regions: Vec<libretracks_project::reference::ReferenceRegion>,
}

/// A MIDI clip in view space. `events` are passed through unchanged — the
/// core `MidiEvent` already serializes as camelCase, so there is no separate
/// summary type to keep in step.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MidiClipSummary {
    pub id: String,
    pub track_id: String,
    pub timeline_start_seconds: f64,
    pub name: String,
    pub events: Vec<MidiEvent>,
    pub color: Option<String>,
    /// Lead time as stored (see `libretracks_core::lead_time`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead: Option<LeadTime>,
    /// View-space instant the lead makes it fire in linear playback, for the
    /// timeline's lead tail. `None` without a lead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead_start_seconds: Option<f64>,
}

/// A video clip in view space. `timeline_start_seconds` and
/// `duration_seconds` are warped like an audio clip's so the box lines up with
/// the audio it plays against; `source_start_seconds` and
/// `source_duration_seconds` are the media window in the file's own clock,
/// which is what the thumbnail strip indexes.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VideoClipSummary {
    pub id: String,
    pub track_id: String,
    pub file_path: String,
    pub is_missing: bool,
    pub timeline_start_seconds: f64,
    pub duration_seconds: f64,
    pub source_start_seconds: f64,
    pub source_duration_seconds: f64,
    pub fade_in_seconds: Option<f64>,
    pub fade_out_seconds: Option<f64>,
    /// `"contain" | "cover" | "stretch"`, or `None` to inherit the output's.
    pub fit: Option<String>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTrackSummary {
    /// Id of the audio track the automation lane sits after; `None` = first row.
    pub after_track_id: Option<String>,
    /// Whether the lane runs. Cues stay authored while it is off.
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutomationCueSummary {
    pub id: String,
    pub name: String,
    pub at_seconds: f64,
    pub enabled: bool,
    /// Max times the cue fires per session; `None` = unlimited.
    pub max_runs: Option<u32>,
    /// True when the cue has hit its `max_runs` this session and will be skipped
    /// until reset (stop / seek before it). Runtime-derived, not persisted.
    pub exhausted: bool,
    /// Ordered actions of the job.
    pub actions: Vec<AutomationActionSummary>,
    /// Lead time as stored (see `libretracks_core::lead_time`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead: Option<LeadTime>,
    /// View-space instant the lead makes it fire in linear playback, for the
    /// timeline's lead tail. `None` without a lead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead_start_seconds: Option<f64>,
}

// Internally-tagged enum: rename_all renames the tags but not struct-variant
// fields, so rename per-field to emit camelCase for the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AutomationActionSummary {
    Jump {
        target: AutomationJumpTargetSummary,
        transition: AutomationTransitionSummary,
        #[serde(rename = "mixSceneId", skip_serializing_if = "Option::is_none")]
        mix_scene_id: Option<String>,
    },
    SetTrackMute {
        #[serde(rename = "trackId")]
        track_id: String,
        muted: bool,
    },
    SetTrackSolo {
        #[serde(rename = "trackId")]
        track_id: String,
        solo: bool,
    },
    SetSongVolume {
        volume: f64,
        #[serde(rename = "rampSeconds", skip_serializing_if = "Option::is_none")]
        ramp_seconds: Option<f64>,
    },
    SetTrackMix {
        #[serde(rename = "trackId")]
        track_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        volume: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pan: Option<f64>,
        #[serde(rename = "rampSeconds", skip_serializing_if = "Option::is_none")]
        ramp_seconds: Option<f64>,
    },
    SetTrackEq {
        #[serde(rename = "trackId")]
        track_id: String,
        eq: Option<libretracks_core::TrackEq>,
        #[serde(rename = "rampSeconds", skip_serializing_if = "Option::is_none")]
        ramp_seconds: Option<f64>,
    },
    SetTrackEqEnabled {
        #[serde(rename = "trackId")]
        track_id: String,
        enabled: bool,
    },
    ApplyScene {
        #[serde(rename = "sceneId")]
        scene_id: String,
        #[serde(rename = "rampSeconds", skip_serializing_if = "Option::is_none")]
        ramp_seconds: Option<f64>,
        mode: SceneMode,
    },
    SetPad {
        enabled: bool,
        #[serde(rename = "padId")]
        pad_id: String,
        #[serde(rename = "padKey")]
        pad_key: i32,
        volume: f64,
        output: String,
        #[serde(rename = "fadeInSeconds", skip_serializing_if = "Option::is_none")]
        fade_in_seconds: Option<f64>,
        #[serde(rename = "fadeOutSeconds", skip_serializing_if = "Option::is_none")]
        fade_out_seconds: Option<f64>,
    },
    SetMetronome {
        #[serde(skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(rename = "accentEnabled", skip_serializing_if = "Option::is_none")]
        accent_enabled: Option<bool>,
        #[serde(rename = "accentPreset", skip_serializing_if = "Option::is_none")]
        accent_preset: Option<i32>,
        #[serde(rename = "beatPreset", skip_serializing_if = "Option::is_none")]
        beat_preset: Option<i32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        subdivision: Option<i32>,
        #[serde(rename = "subdivisionPreset", skip_serializing_if = "Option::is_none")]
        subdivision_preset: Option<i32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    SetVoiceGuide {
        #[serde(skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(rename = "leadBars", skip_serializing_if = "Option::is_none")]
        lead_bars: Option<i32>,
        #[serde(rename = "countInEnabled", skip_serializing_if = "Option::is_none")]
        count_in_enabled: Option<bool>,
        #[serde(rename = "countStyle", skip_serializing_if = "Option::is_none")]
        count_style: Option<libretracks_core::VoiceGuideCountStyle>,
    },
    StartVamp {
        #[serde(skip_serializing_if = "Option::is_none")]
        bars: Option<u32>,
    },
    Wait {
        #[serde(rename = "durationSeconds")]
        duration_seconds: f64,
    },
    /// From a newer version, as it came: the UI sends it back untouched.
    #[serde(untagged)]
    Unknown(serde_json::Value),
}

// Internally-tagged enum: rename_all renames the tags but not struct-variant
// fields, so rename per-field to emit camelCase (markerId/regionId) for the TS.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AutomationJumpTargetSummary {
    Marker {
        #[serde(rename = "markerId")]
        marker_id: String,
    },
    Region {
        #[serde(rename = "regionId")]
        region_id: String,
    },
    Frame {
        seconds: f64,
    },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTransitionSummary {
    pub mode: String,
    pub duration_seconds: Option<f64>,
}

/// The UI sees the scene model as is: rules, ramp and all.
pub type MixSceneSummary = MixScene;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PendingAutomationCueSummary {
    pub cue_id: String,
    pub cue_name: String,
    pub execute_at_seconds: f64,
    /// The jump destination in view seconds, so the UI can move the playhead
    /// there the instant it reaches the cue (no waiting for the reanchor).
    pub target_seconds: f64,
    pub target: AutomationJumpTargetSummary,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongRegionSummary {
    pub id: String,
    pub cover_image: Option<String>,
    pub name: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub transpose_semitones: i32,
    pub key: Option<String>,
    pub warp_enabled: bool,
    pub warp_source_bpm: Option<f64>,
    pub master: SongMasterSummary,
    /// Persisted compact-view column width in rem; `None` = use the default.
    pub compact_column_width_rem: Option<f64>,
    /// Partitura PDF de la canción y sus puntos por marca; `None` sin partitura.
    pub chart: Option<libretracks_core::SongChart>,
    /// Estilo de conteo de la voz guía propio de la canción; `None` = el global.
    pub voice_guide_count_style: Option<libretracks_core::VoiceGuideCountStyle>,
    /// Medley al que pertenece la canción (las seguidas con el mismo nombre
    /// suenan de corrido). Se omite si no tiene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub medley: Option<String>,
    /// La canción sigue de corrido en la siguiente (ver
    /// `libretracks_core::medley`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub flows_into_next: bool,
    /// Crossfade con la canción anterior del medley, en segundos (plan
    /// crossfade). Se omite si no tiene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crossfade_seconds: Option<f64>,
    /// Forma del crossfade (curva y cruce). Se omite si es la de por defecto.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crossfade_shape: Option<libretracks_core::crossfade_shape::CrossfadeShape>,
    /// Si alguna pista de guía de la secuencia suena en la canción (ver
    /// `libretracks_core::guide_track`). Con la voz guía en «solo en saltos»
    /// el frontend avisa de las canciones que no la tienen.
    pub has_guide_track: bool,
    /// Cambios de nota dentro de la canción, ordenados; `key` es la inicial.
    pub key_changes: Vec<KeyChangeSummary>,
    /// Cambios de tono AUDIBLES dentro de la canción (segundos de vista). Se
    /// omite si no hay.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pitch_changes: Vec<PitchChangeSummary>,
    /// Loop de batería propio de la canción (plan drum-loops); se omite si no
    /// tiene.
    #[serde(rename = "loop", skip_serializing_if = "Option::is_none")]
    pub drum_loop: Option<libretracks_core::drum_loops::RegionLoop>,
    /// Letra en proyección (plan lyrics-sync); se omite si no tiene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<libretracks_core::RegionLyrics>,
    /// Lo que pinta el editor de arreglos. No lleva la instantánea del
    /// original, que puede ser grande: sólo secciones y arreglos.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structure: Option<SongStructureSummary>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SongStructureSummary {
    pub sections: Vec<StructureSectionSummary>,
    pub arrangements: Vec<ArrangementSummary>,
    pub applied_arrangement_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StructureSectionSummary {
    pub marker_id: String,
    /// Vacío en la sección implícita "Inicio": el nombre lo pone la UI (i18n).
    pub name: String,
    pub kind: MarkerKind,
    pub variant: Option<u8>,
    pub color: Option<String>,
    /// El tramo entre el inicio de la canción y su primera marca de sección.
    pub implicit: bool,
    /// Inicio y fin en VISTA, como si el original estuviera en el timeline
    /// desde el inicio de la región (lo está cuando no hay arreglo aplicado).
    pub start_seconds: f64,
    pub end_seconds: f64,
    /// Duración en compases, con el tempo y el compás que rigen al empezar.
    pub bars: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArrangementSummary {
    pub id: String,
    pub name: String,
    pub blocks: Vec<ArrangementBlockSummary>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArrangementBlockSummary {
    pub id: String,
    pub section_marker_id: String,
    /// El bloque tiene contenido propio (se editó y ya no sigue al original).
    pub edited: bool,
}

/// Respuesta de las órdenes de arreglos: el snapshot de siempre más lo que el
/// usuario debe saber de la captura.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongStructureResult {
    pub snapshot: TransportSnapshot,
    pub warnings: Vec<StructureWarningSummary>,
    pub dropped_blocks: Vec<DroppedArrangementBlocksSummary>,
}

/// Un aviso de captura.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StructureWarningSummary {
    /// `offBeatSection`, `midiClipCrossesSection` o `editedBlockTrimmed`.
    pub kind: String,
    pub marker_id: String,
    pub clip_id: Option<String>,
    /// Para `offBeatSection`: el tiempo fuerte más cercano, en vista, para
    /// ofrecer "ajustar al compás".
    pub suggested_start_seconds: Option<f64>,
}

impl StructureWarningSummary {
    /// Un bloque editado de esta sección pasa del final nuevo de la sección
    /// (se editó el original): lo que sobra se recorta.
    pub(crate) fn edited_block_trimmed(marker_id: &str) -> Self {
        StructureWarningSummary {
            kind: "editedBlockTrimmed".into(),
            marker_id: marker_id.to_string(),
            clip_id: None,
            suggested_start_seconds: None,
        }
    }

    pub(crate) fn off_beat(marker_id: &str, suggested_start_seconds: f64) -> Self {
        StructureWarningSummary {
            kind: "offBeatSection".into(),
            marker_id: marker_id.to_string(),
            clip_id: None,
            suggested_start_seconds: suggested_start_seconds
                .is_finite()
                .then_some(suggested_start_seconds),
        }
    }
}

/// Bloques que una recaptura quitó de un arreglo porque su sección ya no
/// existe ("Se quitó «Puente» de Domingo").
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DroppedArrangementBlocksSummary {
    pub arrangement_id: String,
    pub arrangement_name: String,
    pub section_names: Vec<String>,
    /// De `section_names`, las que tenían un bloque con cambios propios (esos
    /// cambios se pierden).
    pub edited_section_names: Vec<String>,
    /// Se quedó sin bloques y se borró.
    pub arrangement_removed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongMasterSummary {
    pub gain: f64,
    pub fade_in_seconds: f64,
    pub fade_out_seconds: f64,
    /// EQ de máster de la canción (plan track-eq-2, E10).
    pub eq: Option<libretracks_core::TrackEq>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TempoMarkerSummary {
    pub id: String,
    pub start_seconds: f64,
    pub source_start_seconds: f64,
    pub bpm: f64,
    pub ramp: bool,
    /// Tempo de la grabación desde esta marca cuando es un punto de velocidad
    /// (cambia la velocidad del audio). Ausente en las marcas que solo
    /// describen la grabación.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_bpm: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeSignatureMarkerSummary {
    pub id: String,
    pub start_seconds: f64,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackSummary {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub parent_track_id: Option<String>,
    pub depth: usize,
    pub has_children: bool,
    pub volume: f64,
    pub pan: f64,
    pub muted: bool,
    pub solo: bool,
    pub transpose_enabled: bool,
    pub audio_to: String,
    /// Qué canales de la fuente suenan (estéreo, mono, solo L, solo R).
    pub channel_mode: libretracks_core::ChannelMode,
    /// Si tiene algún clip estéreo (o aún sin onda analizada): habilita
    /// «Separar canales L/R».
    pub has_stereo_audio: bool,
    pub color: Option<String>,
    pub auto_created: bool,
    /// MIDI routing, meaningful only on `kind == "midi"` tracks. `midi_port`
    /// of `None` means "use the app-wide output device".
    pub midi_port: Option<String>,
    pub midi_channel: u8,
    /// Whether a midi track sends. A MIDI track has this instead of mute/solo.
    pub midi_enabled: bool,
    /// Whether a folder track is collapsed in the arrangement. View state the
    /// frontend restores on load so a collapsed folder stays collapsed across
    /// sessions; always false on non-folder tracks.
    pub collapsed: bool,
    /// Extra pixels this track's row gets over the global track height, so
    /// the arrangement can keep one track tall among collapsed ones. `None`
    /// = the track just follows the global height.
    pub height_offset: Option<i32>,
    /// Words a dropped stem's file name is matched against to land here.
    pub match_aliases: Vec<String>,
    /// The song this track was created for; `None` = shared by every song.
    pub song_region_id: Option<String>,
    /// Ecualizador de la pista (plan `track-eq`); `None` = nunca ha tenido.
    /// Se omite si no hay, como en el modelo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eq: Option<libretracks_core::TrackEq>,
    /// Lo que el usuario eligió para la guía de la secuencia: `None` = según
    /// el nombre.
    pub guide: Option<bool>,
    /// Si es la guía de la secuencia (lo elegido o, si no, el nombre).
    pub is_guide: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingJumpSummary {
    pub target_marker_id: String,
    pub target_marker_name: String,
    pub target_digit: Option<u8>,
    pub trigger: String,
    pub execute_at_seconds: f64,
    /// Jump destination in view seconds — lets the UI mark where playback lands.
    pub target_seconds: Option<f64>,
    pub transition: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActiveVampSummary {
    pub start_seconds: f64,
    pub end_seconds: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkerSummary {
    pub id: String,
    pub name: String,
    pub start_seconds: f64,
    pub digit: Option<u8>,
    pub kind: MarkerKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<u8>,
    /// User-chosen colour override (Custom markers). `None` → kind palette.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Ruler lane the user dragged this marker into. `None` → the lane its kind
    /// implies, which is how every untouched marker behaves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category_override: Option<MarkerCategory>,
    /// Anuncio personalizado (`kind = custom_cue`): el nombre de su WAV.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cue_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MusicalPositionSummary {
    pub bar_number: u32,
    pub beat_in_bar: u32,
    pub sub_beat: u32,
    pub display: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipSummary {
    pub id: String,
    pub track_id: String,
    pub track_name: String,
    pub file_path: String,
    pub waveform_key: String,
    pub is_missing: bool,
    pub timeline_start_seconds: f64,
    pub source_start_seconds: f64,
    pub source_window_duration_seconds: f64,
    pub source_duration_seconds: f64,
    pub duration_seconds: f64,
    pub gain: f64,
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade_in_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade_out_seconds: Option<f64>,
    /// Punto de control de la curva de cada fade (ausente = recta).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade_in_curve: Option<libretracks_core::FadeCurve>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade_out_curve: Option<libretracks_core::FadeCurve>,
    /// Modo de canal de su pista: la onda pinta solo el canal que suena.
    #[serde(skip_serializing_if = "libretracks_core::ChannelMode::is_stereo")]
    pub channel_mode: libretracks_core::ChannelMode,
    /// Automatización de tempo dentro del clip: trozos de estiramiento
    /// uniforme para que la forma de onda se dibuje donde suena. Ausente
    /// cuando el clip se estira igual de principio a fin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warp_pieces: Option<Vec<ClipWarpPieceSummary>>,
}

/// Ver `libretracks_core::ClipWarpPiece` (segundos, relativos al clip).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipWarpPieceSummary {
    pub view_offset_seconds: f64,
    pub view_length_seconds: f64,
    pub source_offset_seconds: f64,
    pub source_length_seconds: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformLodDto {
    pub resolution_frames: usize,
    pub bucket_count: usize,
    pub min_peaks_base64: String,
    pub max_peaks_base64: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub min_peaks_right_base64: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub max_peaks_right_base64: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformSummaryDto {
    pub waveform_key: String,
    pub version: u32,
    pub duration_seconds: f64,
    pub sample_rate: u32,
    pub lods: Vec<WaveformLodDto>,
    /// How much of the source this summary actually covers, for the partial
    /// summaries pushed by `waveform:progress` while a file is being analysed.
    /// `None` means complete — every finished summary omits it, so a consumer
    /// that ignores the field behaves exactly as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub analyzed_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformWindowDto {
    pub sample_rate: u32,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub bucket_count: usize,
    pub min_peaks_base64: String,
    pub max_peaks_base64: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub min_peaks_right_base64: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub max_peaks_right_base64: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryAssetSummary {
    pub file_name: String,
    pub file_path: String,
    pub duration_seconds: f64,
    pub is_missing: bool,
    pub folder_path: Option<String>,
}

/// One file an import could not read, and why. Reported alongside the files
/// that DID import: a single unreadable file used to abort the whole batch and
/// leave the user with nothing, which is the worst possible outcome when 24 of
/// 25 stems are fine. The reason is the backend error text, already shaped by
/// `formatUserFacingError` on the way to the user.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkippedImport {
    pub file_name: String,
    /// The path the caller asked for. Callers that pair inputs with results by
    /// position need this to drop the same entries from their own list — a
    /// partial import shifts every position after the first skip.
    pub source_path: String,
    pub reason: String,
}

/// What an audio import produced: the assets that went in, and the files that
/// were left out. `skipped` is empty on a clean import.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryImportResult {
    pub assets: Vec<LibraryAssetSummary>,
    pub skipped: Vec<SkippedImport>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongPackageImportResponse {
    pub snapshot: TransportSnapshot,
    pub library_assets: Vec<LibraryAssetSummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopPerformanceSnapshot {
    pub copy_millis: u128,
    pub wav_analysis_millis: u128,
    pub waveform_write_millis: u128,
    pub song_save_millis: u128,
    pub transport_snapshot_build_millis: u128,
    pub song_view_build_millis: u128,
    pub waveform_cache_hits: u64,
    pub waveform_cache_misses: u64,
    pub transport_snapshot_bytes: usize,
    pub song_view_bytes: usize,
    pub last_react_render_millis: f64,
    pub project_revision: u64,
    pub cached_waveforms: usize,
}

/// Current operating-system resource usage, sampled on demand by the desktop
/// `ResourceMonitor`. Surfaced in the top bar's resource meter (Ableton-style)
/// so users — and us during support — can tell at a glance whether a slowdown
/// is LibreTracks itself or the whole machine being saturated.
///
/// CPU values are percentages (0..100). `process_cpu_percent` is normalised
/// across all logical cores so it matches what Task Manager / Activity Monitor
/// reports (sysinfo natively reports per-core, which can exceed 100%). The
/// `process_*` fields aggregate our whole process family — the Rust core plus
/// its WebView2 child processes — not just the core PID, so they reflect the
/// app's real footprint. Disk rates are bytes per second derived between
/// consecutive samples; the first sample reports 0 because there is no baseline
/// yet.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemResourceSnapshot {
    pub process_cpu_percent: f32,
    pub process_memory_bytes: u64,
    pub system_cpu_percent: f32,
    pub system_memory_used_bytes: u64,
    pub system_memory_total_bytes: u64,
    pub disk_read_bytes_per_sec: u64,
    pub disk_write_bytes_per_sec: u64,
    /// Audio-callback load as a percentage of the buffer time budget — the
    /// equivalent of Ableton's transport "CPU meter". >100% means the audio
    /// thread can't keep up and dropouts/crackles occur. `None`/absent until
    /// the engine is running. Sourced from the engine snapshot, not sysinfo.
    pub audio_load_percent: f64,
    /// Buffer underruns counted by the engine since start. Any increase means
    /// audible glitches happened.
    pub audio_underrun_count: i32,
    /// Whether the audio engine is currently running (audio fields are
    /// meaningful only when true).
    pub audio_engine_active: bool,
    /// iOS only: memory the app can still allocate before the system kills it
    /// (`os_proc_available_memory`). 0 = not reported on this platform.
    pub available_memory_bytes: u64,
}

pub(crate) fn song_to_view(
    song: &Song,
    automation: &AutomationDocument,
    automation_run_counts: &std::collections::HashMap<String, u32>,
    waveform_cache: &WaveformMemoryCache,
    project_revision: u64,
    song_dir: Option<&std::path::Path>,
    include_waveforms: bool,
) -> SongView {
    // Waveform LODs base64-encoded dominate the payload size (~27 MB for a
    // multitrack church song). When the caller is responding to a mutation
    // that does not change clip audio (transpose, gain, mute, region rename,
    // …), skipping the waveforms collapses serialize+IPC from ~3s to ~50ms.
    // The frontend's waveform cache remains valid from the previous load.
    let waveforms = if include_waveforms {
        let mut waveform_keys = HashSet::new();
        song.clips
            .iter()
            .filter_map(|clip| {
                let waveform_key = waveform_key_for_file_path(&clip.file_path);
                if !waveform_keys.insert(waveform_key.clone()) {
                    return None;
                }
                waveform_cache
                    .summary(&waveform_key)
                    .map(|summary| waveform_summary_to_dto(&waveform_key, summary))
            })
            .collect()
    } else {
        Vec::new()
    };

    let view_duration_seconds = song
        .clips
        .iter()
        .map(|clip| {
            let track_transpose_enabled = song
                .tracks
                .iter()
                .find(|t| t.id == clip.track_id)
                .map(|t| t.transpose_enabled)
                .unwrap_or(true);
            warp_timeline_seconds_at(song, clip.timeline_start_seconds)
                + audible_clip_duration_seconds(
                    song,
                    clip.timeline_start_seconds,
                    clip.duration_seconds,
                    track_transpose_enabled,
                )
        })
        .fold(
            warp_timeline_seconds_at(song, song.duration_seconds),
            f64::max,
        )
        .max(1.0);

    SongView {
        id: song.id.clone(),
        title: song.title.clone(),
        artist: song.artist.clone(),
        key: song.key.clone(),
        bpm: song.bpm,
        time_signature: song.time_signature.clone(),
        duration_seconds: view_duration_seconds,
        tempo_markers: song
            .tempo_markers
            .iter()
            .map(|marker| tempo_marker_to_warped_summary(song, marker))
            .collect(),
        time_signature_markers: song
            .time_signature_markers
            .iter()
            .map(|marker| time_signature_marker_to_warped_summary(song, marker))
            .collect(),
        regions: song
            .regions
            .iter()
            .map(|region| region_to_summary(song, region))
            .collect(),
        section_markers: song
            .section_markers
            .iter()
            .map(|marker| marker_to_warped_summary(song, marker))
            .collect(),
        clips: song
            .clips
            .iter()
            .map(|clip| clip_to_summary(song, clip, waveform_cache, song_dir))
            .collect(),
        midi_clips: song
            .midi_clips
            .iter()
            .map(|clip| midi_clip_to_summary(song, clip))
            .collect(),
        video_clips: song
            .video_clips
            .iter()
            .map(|clip| video_clip_to_summary(song, clip, song_dir))
            .collect(),
        tracks: song
            .tracks
            .iter()
            .map(|track| TrackSummary {
                id: track.id.clone(),
                name: track.name.clone(),
                kind: track_kind_label(track.kind).to_string(),
                parent_track_id: track.parent_track_id.clone(),
                depth: track_depth(song, &track.id),
                has_children: song
                    .tracks
                    .iter()
                    .any(|child| child.parent_track_id.as_deref() == Some(track.id.as_str())),
                volume: track.volume,
                pan: track.pan,
                muted: track.muted,
                solo: track.solo,
                transpose_enabled: track.transpose_enabled,
                audio_to: track.audio_to.clone(),
                channel_mode: track.channel_mode,
                has_stereo_audio: track.kind == TrackKind::Audio
                    && crate::state::track_has_stereo_audio(song, &track.id, waveform_cache),
                color: track.color.clone(),
                auto_created: track.auto_created,
                midi_port: track.midi_port.clone(),
                midi_channel: track.midi_channel,
                midi_enabled: track.midi_enabled,
                collapsed: track.collapsed,
                height_offset: track.height_offset,
                match_aliases: track.match_aliases.clone(),
                song_region_id: track.song_region_id.clone(),
                eq: track.eq.clone(),
                guide: track.guide,
                is_guide: libretracks_core::guide_track::is_guide_track(track),
            })
            .collect(),
        automation_cues: automation_cues_to_summary(song, &automation.cues, automation_run_counts),
        mix_scenes: mix_scenes_to_summary(&automation.mix_scenes),
        automation_track: if automation.track_present {
            Some(AutomationTrackSummary {
                after_track_id: automation.track_after_id.clone(),
                enabled: automation.track_enabled,
            })
        } else {
            None
        },
        waveforms,
        session_name: song_dir
            .and_then(|dir| dir.file_name())
            .map(|name| name.to_string_lossy().into_owned()),
        project_revision,
        reference: None,
        reference_regions: Vec::new(),
    }
}

pub(crate) fn automation_cues_to_summary(
    song: &Song,
    cues: &[AutomationCue],
    run_counts: &std::collections::HashMap<String, u32>,
) -> Vec<AutomationCueSummary> {
    cues.iter()
        .map(|cue| automation_cue_to_summary(song, cue, run_counts))
        .collect()
}

pub(crate) fn automation_cue_to_summary(
    song: &Song,
    cue: &AutomationCue,
    run_counts: &std::collections::HashMap<String, u32>,
) -> AutomationCueSummary {
    let exhausted = cue
        .max_runs
        .is_some_and(|max| run_counts.get(&cue.id).copied().unwrap_or(0) >= max);
    AutomationCueSummary {
        id: cue.id.clone(),
        name: cue.name.clone(),
        at_seconds: warp_timeline_seconds_at(song, cue.at_seconds),
        enabled: cue.enabled,
        max_runs: cue.max_runs,
        exhausted,
        actions: cue
            .actions
            .iter()
            .map(|action| automation_action_to_summary(song, action))
            .collect(),
        lead: cue.lead,
        lead_start_seconds: lead_start_view_seconds(song, cue.at_seconds, cue.effective_lead()),
    }
}

pub(crate) fn automation_action_to_summary(
    song: &Song,
    action: &AutomationAction,
) -> AutomationActionSummary {
    match action {
        AutomationAction::Jump {
            target,
            transition,
            mix_scene_id,
        } => AutomationActionSummary::Jump {
            target: automation_jump_target_to_summary(song, target),
            transition: AutomationTransitionSummary {
                mode: match transition.mode {
                    AutomationTransitionMode::Instant => "instant".into(),
                    AutomationTransitionMode::FadeOut => "fade_out".into(),
                },
                duration_seconds: transition.duration_seconds,
            },
            mix_scene_id: mix_scene_id.clone(),
        },
        AutomationAction::SetTrackMute { track_id, muted } => {
            AutomationActionSummary::SetTrackMute {
                track_id: track_id.clone(),
                muted: *muted,
            }
        }
        AutomationAction::SetTrackSolo { track_id, solo } => {
            AutomationActionSummary::SetTrackSolo {
                track_id: track_id.clone(),
                solo: *solo,
            }
        }
        AutomationAction::SetTrackMix {
            track_id,
            volume,
            pan,
            ramp_seconds,
        } => AutomationActionSummary::SetTrackMix {
            track_id: track_id.clone(),
            volume: *volume,
            pan: *pan,
            ramp_seconds: *ramp_seconds,
        },
        AutomationAction::SetTrackEq {
            track_id,
            eq,
            ramp_seconds,
        } => AutomationActionSummary::SetTrackEq {
            track_id: track_id.clone(),
            eq: eq.clone(),
            ramp_seconds: *ramp_seconds,
        },
        AutomationAction::SetTrackEqEnabled { track_id, enabled } => {
            AutomationActionSummary::SetTrackEqEnabled {
                track_id: track_id.clone(),
                enabled: *enabled,
            }
        }
        AutomationAction::SetSongVolume {
            volume,
            ramp_seconds,
        } => AutomationActionSummary::SetSongVolume {
            volume: *volume,
            ramp_seconds: *ramp_seconds,
        },
        AutomationAction::ApplyScene {
            scene_id,
            ramp_seconds,
            mode,
        } => AutomationActionSummary::ApplyScene {
            scene_id: scene_id.clone(),
            ramp_seconds: *ramp_seconds,
            mode: *mode,
        },
        AutomationAction::SetPad {
            enabled,
            pad_id,
            pad_key,
            volume,
            output,
            fade_in_seconds,
            fade_out_seconds,
        } => AutomationActionSummary::SetPad {
            enabled: *enabled,
            pad_id: pad_id.clone(),
            pad_key: *pad_key,
            volume: *volume,
            output: output.clone(),
            fade_in_seconds: *fade_in_seconds,
            fade_out_seconds: *fade_out_seconds,
        },
        AutomationAction::SetMetronome {
            enabled,
            accent_enabled,
            accent_preset,
            beat_preset,
            subdivision,
            subdivision_preset,
            output,
        } => AutomationActionSummary::SetMetronome {
            enabled: *enabled,
            accent_enabled: *accent_enabled,
            accent_preset: *accent_preset,
            beat_preset: *beat_preset,
            subdivision: *subdivision,
            subdivision_preset: *subdivision_preset,
            output: output.clone(),
        },
        AutomationAction::SetVoiceGuide {
            enabled,
            language,
            output,
            lead_bars,
            count_in_enabled,
            count_style,
        } => AutomationActionSummary::SetVoiceGuide {
            enabled: *enabled,
            language: language.clone(),
            output: output.clone(),
            lead_bars: *lead_bars,
            count_in_enabled: *count_in_enabled,
            count_style: *count_style,
        },
        AutomationAction::StartVamp { bars } => AutomationActionSummary::StartVamp { bars: *bars },
        AutomationAction::Unknown(raw) => AutomationActionSummary::Unknown(raw.clone()),
        AutomationAction::Wait { duration_seconds } => AutomationActionSummary::Wait {
            duration_seconds: *duration_seconds,
        },
    }
}

pub(crate) fn automation_jump_target_to_summary(
    song: &Song,
    target: &AutomationJumpTarget,
) -> AutomationJumpTargetSummary {
    match target {
        AutomationJumpTarget::Marker { marker_id } => AutomationJumpTargetSummary::Marker {
            marker_id: marker_id.clone(),
        },
        AutomationJumpTarget::Region { region_id } => AutomationJumpTargetSummary::Region {
            region_id: region_id.clone(),
        },
        AutomationJumpTarget::Frame { seconds } => AutomationJumpTargetSummary::Frame {
            seconds: warp_timeline_seconds_at(song, *seconds),
        },
    }
}

pub(crate) fn mix_scenes_to_summary(scenes: &[MixScene]) -> Vec<MixSceneSummary> {
    scenes.to_vec()
}

pub(crate) fn clip_to_summary(
    song: &Song,
    clip: &Clip,
    waveform_cache: &WaveformMemoryCache,
    song_dir: Option<&std::path::Path>,
) -> ClipSummary {
    let track = song.tracks.iter().find(|track| track.id == clip.track_id);
    let track_name = track
        .map(|t| t.name.clone())
        .unwrap_or_else(|| clip.track_id.clone());
    let track_transpose_enabled = track.map(|t| t.transpose_enabled).unwrap_or(true);
    let waveform_key = waveform_key_for_file_path(&clip.file_path);
    let source_duration_seconds = waveform_cache
        .source_duration_seconds(&waveform_key)
        .filter(|duration| *duration > 0.0)
        .unwrap_or(clip.source_start_seconds + clip.duration_seconds);

    ClipSummary {
        id: clip.id.clone(),
        track_id: clip.track_id.clone(),
        track_name,
        file_path: clip.file_path.clone(),
        waveform_key,
        // Por `resolve_audio_file_path` y no con un `join` propio: es la única
        // función que sabe abrir un `content://` de Android. Con la copia que
        // había aquí, todo clip importado por referencia salía rayado como
        // «falta el audio» aunque sonara.
        is_missing: if let Some(dir) = song_dir {
            !crate::state::resolve_audio_file_path(dir, &clip.file_path).exists()
        } else {
            !std::path::Path::new(&clip.file_path).exists()
        },
        timeline_start_seconds: warp_timeline_seconds_at(song, clip.timeline_start_seconds),
        source_start_seconds: clip.source_start_seconds,
        source_window_duration_seconds: clip.duration_seconds,
        source_duration_seconds,
        // Phase-3 visual mapping: warp shrinks/expands by warp ratio, pitch
        // without warp shrinks/expands by pitch_scale (varispeed) on tracks
        // that allow transpose. Region/marker positions deliberately stay on
        // the musical grid — varispeed only changes this clip's audible end.
        duration_seconds: audible_clip_duration_seconds(
            song,
            clip.timeline_start_seconds,
            clip.duration_seconds,
            track_transpose_enabled,
        ),
        gain: clip.gain,
        color: clip.color.clone(),
        fade_in_seconds: clip.fade_in_seconds.filter(|fade| *fade > 0.0),
        fade_out_seconds: clip.fade_out_seconds.filter(|fade| *fade > 0.0),
        fade_in_curve: clip.fade_in_curve,
        fade_out_curve: clip.fade_out_curve,
        channel_mode: track.map(|t| t.channel_mode).unwrap_or_default(),
        warp_pieces: libretracks_core::clip_warp_pieces(
            song,
            clip.timeline_start_seconds,
            clip.duration_seconds,
        )
        .map(|pieces| {
            pieces
                .into_iter()
                .map(|piece| ClipWarpPieceSummary {
                    view_offset_seconds: piece.view_offset,
                    view_length_seconds: piece.view_length,
                    source_offset_seconds: piece.source_offset,
                    source_length_seconds: piece.source_length,
                })
                .collect()
        }),
    }
}

pub(crate) fn video_clip_to_summary(
    song: &Song,
    clip: &VideoClip,
    song_dir: Option<&std::path::Path>,
) -> VideoClipSummary {
    let view_start = warp_timeline_seconds_at(song, clip.timeline_start_seconds);
    let view_end = warp_timeline_seconds_at(song, clip.end_seconds());
    // The same answer the video library gives (a phone's `content://` is not
    // a path on disk, so `exists()` would always call it missing).
    let is_missing = match song_dir {
        Some(dir) => !crate::state::video_source_present(dir, &clip.file_path),
        None => !std::path::Path::new(&clip.file_path).exists(),
    };
    VideoClipSummary {
        id: clip.id.clone(),
        track_id: clip.track_id.clone(),
        file_path: clip.file_path.clone(),
        is_missing,
        timeline_start_seconds: view_start,
        duration_seconds: (view_end - view_start).max(0.0),
        source_start_seconds: clip.source_start_seconds,
        source_duration_seconds: clip.duration_seconds,
        fade_in_seconds: clip.fade_in_seconds,
        fade_out_seconds: clip.fade_out_seconds,
        fit: clip.fit.map(|fit| fit.as_token().to_string()),
        color: clip.color.clone(),
    }
}

/// Map a MIDI clip into view space. Only `timeline_start_seconds` is warped —
/// event offsets stay in wall-clock seconds because they describe how long a
/// note is held or how long a controller sweep takes, which is a property of
/// the receiving device, not of the timeline's musical grid.
pub(crate) fn midi_clip_to_summary(song: &Song, clip: &MidiClip) -> MidiClipSummary {
    MidiClipSummary {
        id: clip.id.clone(),
        track_id: clip.track_id.clone(),
        timeline_start_seconds: warp_timeline_seconds_at(song, clip.timeline_start_seconds),
        name: clip.name.clone(),
        events: clip.events.clone(),
        color: clip.color.clone(),
        lead: clip.lead,
        lead_start_seconds: lead_start_view_seconds(
            song,
            clip.timeline_start_seconds,
            clip.lead.as_ref(),
        ),
    }
}

/// Where an item anchored at `anchor` (source seconds) fires in linear
/// playback, in view seconds; `None` when it has no lead.
fn lead_start_view_seconds(song: &Song, anchor: f64, lead: Option<&LeadTime>) -> Option<f64> {
    has_lead(lead).then(|| warp_timeline_seconds_at(song, lead_fire_seconds(song, anchor, lead)))
}

pub(crate) fn waveform_key_for_file_path(file_path: &str) -> String {
    file_path.replace('\\', "/")
}

pub(crate) fn waveform_summary_to_dto(
    waveform_key: &str,
    summary: &WaveformSummary,
) -> WaveformSummaryDto {
    WaveformSummaryDto {
        waveform_key: waveform_key.to_string(),
        version: summary.version,
        duration_seconds: summary.duration_seconds,
        sample_rate: summary.sample_rate,
        lods: summary.lods.iter().map(waveform_lod_to_dto).collect(),
        analyzed_seconds: None,
    }
}

/// A summary covering only the first `analyzed_seconds` of the source. Used by
/// the progressive waveform events so the renderer can paint the analysed part
/// and leave the rest as placeholder instead of showing nothing at all.
pub(crate) fn partial_waveform_summary_to_dto(
    waveform_key: &str,
    summary: &WaveformSummary,
    analyzed_seconds: f64,
) -> WaveformSummaryDto {
    WaveformSummaryDto {
        analyzed_seconds: Some(analyzed_seconds.max(0.0)),
        ..waveform_summary_to_dto(waveform_key, summary)
    }
}

fn waveform_lod_to_dto(lod: &WaveformLod) -> WaveformLodDto {
    WaveformLodDto {
        resolution_frames: lod.resolution_frames,
        bucket_count: lod.max_peaks.len(),
        min_peaks_base64: encode_peaks_base64(&lod.min_peaks),
        max_peaks_base64: encode_peaks_base64(&lod.max_peaks),
        min_peaks_right_base64: encode_peaks_base64(&lod.min_peaks_right),
        max_peaks_right_base64: encode_peaks_base64(&lod.max_peaks_right),
    }
}

pub(crate) fn encode_peaks_base64(values: &[f32]) -> String {
    let mut bytes = Vec::with_capacity(values.len() * std::mem::size_of::<f32>());
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    STANDARD.encode(bytes)
}

pub(crate) fn pending_jump_to_summary(pending_jump: &PendingMarkerJump) -> PendingJumpSummary {
    PendingJumpSummary {
        target_marker_id: pending_jump.target_marker_id.clone(),
        target_marker_name: pending_jump.target_marker_name.clone(),
        target_digit: pending_jump.target_digit,
        trigger: pending_jump_trigger_label(&pending_jump.trigger),
        execute_at_seconds: pending_jump.execute_at_seconds,
        target_seconds: None,
        transition: transition_type_label(&pending_jump.transition),
    }
}

/// The pending jump stores only the target id; it can point at a section
/// marker (marker jump) or a song region (song jump), so try both.
fn pending_jump_target_start_seconds(song: &Song, pending_jump: &PendingMarkerJump) -> Option<f64> {
    song.marker_by_id(&pending_jump.target_marker_id)
        .map(|marker| marker.start_seconds)
        .or_else(|| {
            song.regions
                .iter()
                .find(|region| region.id == pending_jump.target_marker_id)
                .map(|region| region.start_seconds)
        })
}

pub(crate) fn pending_jump_to_warped_summary(
    song: &Song,
    pending_jump: &PendingMarkerJump,
) -> PendingJumpSummary {
    PendingJumpSummary {
        target_marker_id: pending_jump.target_marker_id.clone(),
        target_marker_name: pending_jump.target_marker_name.clone(),
        target_digit: pending_jump.target_digit,
        trigger: pending_jump_trigger_label(&pending_jump.trigger),
        execute_at_seconds: warp_timeline_seconds_at(song, pending_jump.execute_at_seconds),
        target_seconds: pending_jump_target_start_seconds(song, pending_jump)
            .map(|seconds| warp_timeline_seconds_at(song, seconds)),
        transition: transition_type_label(&pending_jump.transition),
    }
}

pub(crate) fn active_vamp_to_summary(active_vamp: &ActiveVamp) -> ActiveVampSummary {
    ActiveVampSummary {
        start_seconds: active_vamp.start_seconds,
        end_seconds: active_vamp.end_seconds,
    }
}

pub(crate) fn active_vamp_to_warped_summary(
    song: &Song,
    active_vamp: &ActiveVamp,
) -> ActiveVampSummary {
    ActiveVampSummary {
        start_seconds: warp_timeline_seconds_at(song, active_vamp.start_seconds),
        end_seconds: warp_timeline_seconds_at(song, active_vamp.end_seconds),
    }
}

pub(crate) fn marker_to_warped_summary(song: &Song, marker: &Marker) -> MarkerSummary {
    MarkerSummary {
        id: marker.id.clone(),
        name: marker.name.clone(),
        start_seconds: warp_timeline_seconds_at(song, marker.start_seconds),
        digit: marker.digit,
        kind: marker.kind,
        variant: marker.variant,
        color: marker.color.clone(),
        category_override: marker.category_override,
        cue_name: marker.cue_name.clone(),
    }
}

/// Un cambio de nota, en segundos de vista del timeline como el resto de
/// posiciones del DTO (el modelo lo guarda relativo a la región, en fuente).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyChangeSummary {
    pub id: String,
    pub start_seconds: f64,
    pub key: String,
}

/// Un cambio de tono audible (ver `SongRegion::pitch_changes`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PitchChangeSummary {
    pub id: String,
    pub start_seconds: f64,
    pub semitones: i32,
}

pub(crate) fn region_to_summary(song: &Song, region: &SongRegion) -> SongRegionSummary {
    SongRegionSummary {
        id: region.id.clone(),
        cover_image: region.cover_image.clone(),
        name: region.name.clone(),
        start_seconds: warp_timeline_seconds_at(song, region.start_seconds),
        end_seconds: warp_timeline_seconds_at(song, region.end_seconds),
        transpose_semitones: region.transpose_semitones,
        key: region.key.clone(),
        warp_enabled: region.warp_enabled,
        warp_source_bpm: region.warp_source_bpm,
        master: SongMasterSummary {
            gain: region.master.gain,
            fade_in_seconds: region.master.fade_in_seconds,
            fade_out_seconds: region.master.fade_out_seconds,
            eq: region.master.eq.clone(),
        },
        compact_column_width_rem: region.compact_column_width_rem,
        chart: region.chart.clone(),
        drum_loop: region.drum_loop.clone(),
        lyrics: region.lyrics.clone(),
        voice_guide_count_style: region.voice_guide_count_style,
        medley: libretracks_core::medley::normalized_medley_name(region.medley.as_deref()),
        flows_into_next: libretracks_core::medley::flows_into_next(song, region),
        crossfade_seconds: region.crossfade_seconds,
        crossfade_shape: region.crossfade_shape,
        has_guide_track: libretracks_core::guide_track::region_has_guide_track(song, region),
        key_changes: region
            .key_changes
            .iter()
            .map(|change| KeyChangeSummary {
                id: change.id.clone(),
                start_seconds: warp_timeline_seconds_at(
                    song,
                    region.start_seconds + change.offset_seconds,
                ),
                key: change.key.clone(),
            })
            .collect(),
        pitch_changes: region
            .pitch_changes
            .iter()
            .map(|change| PitchChangeSummary {
                id: change.id.clone(),
                start_seconds: warp_timeline_seconds_at(
                    song,
                    region.start_seconds + change.offset_seconds,
                ),
                semitones: change.semitones,
            })
            .collect(),
        structure: region
            .structure
            .as_ref()
            .map(|structure| song_structure_to_summary(song, region, structure)),
    }
}

pub(crate) fn song_structure_to_summary(
    song: &Song,
    region: &SongRegion,
    structure: &SongStructure,
) -> SongStructureSummary {
    let original = &structure.original;
    let sections = structure
        .sections
        .iter()
        .map(|section| {
            let start_seconds =
                warp_timeline_seconds_at(song, region.start_seconds + section.start_seconds);
            let end_seconds =
                warp_timeline_seconds_at(song, region.start_seconds + section.end_seconds);
            let marker = original
                .section_markers
                .iter()
                .find(|marker| marker.id == section.marker_id);
            StructureSectionSummary {
                marker_id: section.marker_id.clone(),
                name: marker.map(|m| m.name.clone()).unwrap_or_default(),
                kind: marker.map(|m| m.kind).unwrap_or_default(),
                variant: marker.and_then(|m| m.variant),
                color: marker.and_then(|m| m.color.clone()),
                implicit: marker.is_none(),
                start_seconds,
                end_seconds,
                bars: bars_for_view_duration(
                    original,
                    section.start_seconds,
                    end_seconds - start_seconds,
                ),
            }
        })
        .collect();
    SongStructureSummary {
        sections,
        arrangements: structure
            .arrangements
            .iter()
            .map(|arrangement| ArrangementSummary {
                id: arrangement.id.clone(),
                name: arrangement.name.clone(),
                blocks: arrangement
                    .blocks
                    .iter()
                    .map(|block| ArrangementBlockSummary {
                        id: block.id.clone(),
                        section_marker_id: block.section_marker_id.clone(),
                        edited: block.content.is_some(),
                    })
                    .collect(),
            })
            .collect(),
        applied_arrangement_id: structure.applied_arrangement_id.clone(),
    }
}

fn tempo_marker_to_warped_summary(song: &Song, marker: &TempoMarker) -> TempoMarkerSummary {
    TempoMarkerSummary {
        id: marker.id.clone(),
        start_seconds: warp_timeline_seconds_at(song, marker.start_seconds),
        source_start_seconds: marker.start_seconds,
        bpm: marker.bpm,
        ramp: marker.ramp,
        source_bpm: marker.source_bpm,
    }
}

fn time_signature_marker_to_warped_summary(
    song: &Song,
    marker: &TimeSignatureMarker,
) -> TimeSignatureMarkerSummary {
    TimeSignatureMarkerSummary {
        id: marker.id.clone(),
        start_seconds: warp_timeline_seconds_at(song, marker.start_seconds),
        signature: marker.signature.clone(),
    }
}

pub(crate) fn musical_position_summary(
    song: &Song,
    position_seconds: f64,
) -> MusicalPositionSummary {
    if song.bpm <= 0.0 {
        return empty_musical_position_summary();
    }
    let clamped_seconds = position_seconds.max(0.0);
    let timing_regions = build_timing_regions(song, clamped_seconds);
    let mut cumulative_bars_start = 0.0_f64;

    for region in &timing_regions {
        let clamped_region_end = clamped_seconds.min(region.end_seconds.max(region.start_seconds));
        if clamped_region_end <= region.start_seconds {
            break;
        }

        let total_beats = cumulative_bars_start * f64::from(region.beats_per_bar)
            + (clamped_region_end - region.start_seconds) / region.beat_duration_seconds;

        if clamped_seconds < region.end_seconds {
            let total_whole_beats = (total_beats + f64::EPSILON).floor() as u64;
            let fractional_beat = (total_beats - total_whole_beats as f64).clamp(0.0, 0.999_999);
            let bar_number = (total_whole_beats / u64::from(region.beats_per_bar)) as u32 + 1;
            let beat_in_bar = (total_whole_beats % u64::from(region.beats_per_bar)) as u32 + 1;
            let sub_beat = (fractional_beat * 100.0).floor().min(99.0) as u32;

            return MusicalPositionSummary {
                bar_number,
                beat_in_bar,
                sub_beat,
                display: format!("{bar_number}.{beat_in_bar}.{sub_beat:02}"),
            };
        }

        cumulative_bars_start = region.cumulative_bars_end;
    }

    let total_beats = timing_regions
        .last()
        .map(|region| region.cumulative_bars_end * f64::from(region.beats_per_bar))
        .unwrap_or(0.0);
    let beats_per_bar = timing_regions
        .last()
        .map(|region| region.beats_per_bar)
        .unwrap_or(4);
    let total_whole_beats = (total_beats + f64::EPSILON).floor() as u64;
    let fractional_beat = (total_beats - total_whole_beats as f64).clamp(0.0, 0.999_999);
    let bar_number = (total_whole_beats / u64::from(beats_per_bar)) as u32 + 1;
    let beat_in_bar = (total_whole_beats % u64::from(beats_per_bar)) as u32 + 1;
    let sub_beat = (fractional_beat * 100.0).floor().min(99.0) as u32;

    MusicalPositionSummary {
        bar_number,
        beat_in_bar,
        sub_beat,
        display: format!("{bar_number}.{beat_in_bar}.{sub_beat:02}"),
    }
}

/// How far (in bars) a time signature marker may sit from a bar line and still
/// be on it: markers placed from audio land a few ms off the rounded grid.
const BAR_BOUNDARY_TOLERANCE: f64 = 0.02;

/// Bar count at a time signature marker. The engine's metronome restarts the
/// bar there (`timing_segment_start`), so the count jumps to the next whole
/// bar, unless it is already within the tolerance of one.
fn bar_count_at_timing_boundary(cumulative_bars: f64) -> f64 {
    let nearest = cumulative_bars.round();
    if (cumulative_bars - nearest).abs() <= BAR_BOUNDARY_TOLERANCE {
        nearest
    } else {
        (cumulative_bars - 1.0e-9).ceil()
    }
}

#[derive(Debug, Clone)]
struct TimingRegion {
    start_seconds: f64,
    end_seconds: f64,
    beats_per_bar: u32,
    beat_duration_seconds: f64,
    cumulative_bars_end: f64,
}

fn build_timing_regions(song: &Song, horizon_seconds: f64) -> Vec<TimingRegion> {
    let mut boundaries = song
        .tempo_markers
        .iter()
        .filter(|marker| marker.start_seconds > 0.0)
        .map(|marker| (marker.start_seconds, Some(marker.bpm), None))
        .chain(
            song.time_signature_markers
                .iter()
                .filter(|marker| marker.start_seconds > 0.0)
                .map(|marker| (marker.start_seconds, None, Some(marker.signature.clone()))),
        )
        .collect::<Vec<_>>();
    boundaries.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut regions = Vec::with_capacity(boundaries.len() + 1);
    let mut start_seconds = 0.0;
    let mut bpm = song.bpm;
    let mut time_signature = song.time_signature.clone();
    let mut cumulative_bars_end = 0.0_f64;

    for (boundary_seconds, boundary_bpm, boundary_signature) in boundaries {
        if boundary_seconds <= start_seconds {
            if let Some(next_bpm) = boundary_bpm {
                bpm = next_bpm;
            }
            if let Some(next_signature) = boundary_signature {
                time_signature = next_signature;
                // A second marker at the same spot: the bar still restarts.
                if start_seconds > 0.0 {
                    cumulative_bars_end = bar_count_at_timing_boundary(cumulative_bars_end);
                }
            }
            continue;
        }

        let Ok((beats_per_bar, denominator)) = parse_time_signature(&time_signature) else {
            continue;
        };
        let beat_duration_seconds =
            beat_frames_for_signature(bpm, denominator, TIMELINE_TIMEBASE_HZ) as f64
                / f64::from(TIMELINE_TIMEBASE_HZ);
        let bar_duration_seconds = beat_duration_seconds * f64::from(beats_per_bar);
        cumulative_bars_end += (boundary_seconds - start_seconds).max(0.0) / bar_duration_seconds;
        // A time signature marker starts a bar, as the metronome and the
        // timeline grid do (`barCountAtTimingBoundary` in
        // packages/shared/src/timelineMath.ts). A tempo marker alone keeps
        // the beat phase going.
        if boundary_signature.is_some() {
            cumulative_bars_end = bar_count_at_timing_boundary(cumulative_bars_end);
        }
        regions.push(TimingRegion {
            start_seconds,
            end_seconds: boundary_seconds,
            beats_per_bar,
            beat_duration_seconds,
            cumulative_bars_end,
        });
        start_seconds = boundary_seconds;
        if let Some(next_bpm) = boundary_bpm {
            bpm = next_bpm;
        }
        if let Some(next_signature) = boundary_signature {
            time_signature = next_signature;
        }
    }

    let Ok((beats_per_bar, denominator)) = parse_time_signature(&time_signature) else {
        return regions;
    };
    let beat_duration_seconds = beat_frames_for_signature(bpm, denominator, TIMELINE_TIMEBASE_HZ)
        as f64
        / f64::from(TIMELINE_TIMEBASE_HZ);
    let bar_duration_seconds = beat_duration_seconds * f64::from(beats_per_bar);
    cumulative_bars_end +=
        (horizon_seconds.max(start_seconds) - start_seconds).max(0.0) / bar_duration_seconds;
    regions.push(TimingRegion {
        start_seconds,
        end_seconds: horizon_seconds.max(start_seconds),
        beats_per_bar,
        beat_duration_seconds,
        cumulative_bars_end,
    });

    regions
}

fn track_kind_label(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Audio => "audio",
        TrackKind::Folder => "folder",
        TrackKind::Midi => "midi",
        TrackKind::Video => "video",
    }
}

fn track_depth(song: &Song, track_id: &str) -> usize {
    let mut depth = 0_usize;
    let mut cursor = song
        .tracks
        .iter()
        .find(|track| track.id == track_id)
        .and_then(|track| track.parent_track_id.as_deref());

    while let Some(parent_track_id) = cursor {
        depth += 1;
        cursor = song
            .tracks
            .iter()
            .find(|track| track.id == parent_track_id)
            .and_then(|track| track.parent_track_id.as_deref());
    }

    depth
}

pub(crate) fn empty_musical_position_summary() -> MusicalPositionSummary {
    MusicalPositionSummary {
        bar_number: 1,
        beat_in_bar: 1,
        sub_beat: 0,
        display: "1.1.00".to_string(),
    }
}

fn beat_frames_for_signature(bpm: f64, denominator: u32, sample_rate: u32) -> u64 {
    let safe_bpm = bpm.max(1.0);
    let safe_denominator = denominator.max(1);
    let quarter_note_frames = (f64::from(sample_rate.max(1)) * 60.0) / safe_bpm;
    (quarter_note_frames * (4.0 / f64::from(safe_denominator)))
        .round()
        .max(1.0) as u64
}

fn parse_time_signature(time_signature: &str) -> Result<(u32, u32), DesktopError> {
    let (numerator, denominator) = time_signature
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
    Ok((numerator, denominator))
}

fn pending_jump_trigger_label(trigger: &JumpTrigger) -> String {
    match trigger {
        JumpTrigger::Immediate => "immediate".to_string(),
        JumpTrigger::NextMarker => "next_marker".to_string(),
        JumpTrigger::NextSection => "next_section".to_string(),
        JumpTrigger::NextCue => "next_cue".to_string(),
        JumpTrigger::RegionEnd => "region_end".to_string(),
        JumpTrigger::AfterBars(bars) => format!("after_bars:{bars}"),
    }
}

fn transition_type_label(transition: &TransitionType) -> String {
    match transition {
        TransitionType::Instant => "instant".to_string(),
        TransitionType::FadeOut { duration_seconds } => {
            format!("fade_out:{duration_seconds}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::{SongMaster, Track};

    fn track(id: &str, kind: TrackKind, parent: Option<&str>) -> Track {
        Track {
            eq: None,
            id: id.into(),
            name: format!("Track {id}"),
            kind,
            parent_track_id: parent.map(|p| p.to_string()),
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
        }
    }

    fn clip(id: &str, track_id: &str, start: f64, dur: f64, file: &str) -> Clip {
        Clip { owner_region_id: None,
            id: id.into(),
            track_id: track_id.into(),
            file_path: file.into(),
            timeline_start_seconds: start,
            source_start_seconds: 0.0,
            duration_seconds: dur,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        }
    }

    fn region(id: &str, start: f64, end: f64) -> SongRegion {
        SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: id.into(),
            name: id.into(),
            start_seconds: start,
            end_seconds: end,
            transpose_semitones: 0,
            warp_enabled: false,
            warp_source_bpm: None,
            key: None,
            master: SongMaster::default(),
            compact_column_width_rem: None,
            chart: None,
            cover_image: None,
            voice_guide_count_style: None,
            structure: None,
            pitch_changes: Vec::new(),
            medley: None,
        }
    }

    fn base_song() -> Song {
        Song {
            id: "song".into(),
            title: "Title".into(),
            artist: Some("Artist".into()),
            key: Some("C".into()),
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 12.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![region("r1", 0.0, 12.0)],
            tracks: vec![track("t1", TrackKind::Audio, None)],
            clips: vec![clip("c1", "t1", 1.0, 4.0, "audio/a.wav")],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![Marker { owner_region_id: None,
                id: "m1".into(),
                name: "Intro".into(),
                start_seconds: 2.0,
                digit: Some(1),
                kind: MarkerKind::Custom,
                variant: None,
                color: None,
                category_override: None,
                cue_name: None,
            }],
        }
    }

    /// Paso 02 (C4) del plan de arreglos: las secciones del resumen van en
    /// tiempo de VISTA. Con warp activo en la segunda canción, el inicio de
    /// cada sección coincide con el de su marca en vista.
    #[test]
    fn structure_sections_are_reported_in_view_time_under_warp() {
        use libretracks_core::{OriginalSection, OriginalSnapshot, SongStructure};

        let mut song = base_song();
        song.tempo_markers = vec![TempoMarker {
            id: "t".into(),
            start_seconds: 0.0,
            bpm: 120.0,
            ramp: false,
            source_bpm: None,
        }];
        song.regions = vec![region("r1", 0.0, 10.0), region("r2", 10.0, 26.0)];
        // r2 grabada a 100 BPM y estirada a los 120 del timeline.
        song.regions[1].warp_enabled = true;
        song.regions[1].warp_source_bpm = Some(100.0);
        let section_marker = |id: &str, start: f64, kind: MarkerKind| Marker { owner_region_id: None,
            id: id.into(),
            name: id.into(),
            start_seconds: start,
            digit: None,
            kind,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        };
        song.section_markers = vec![
            section_marker("verso", 10.0, MarkerKind::Verse),
            section_marker("coro", 18.0, MarkerKind::Chorus),
        ];
        song.regions[1].structure = Some(SongStructure {
            original: OriginalSnapshot {
                origin_seconds: 10.0,
                duration_seconds: 16.0,
                base_bpm: 120.0,
                base_time_signature: "4/4".into(),
                section_markers: song.section_markers.clone(),
                // El coro va a 150 BPM en la instantánea (sólo afecta a su
                // cuenta de compases). Las posiciones están en coordenadas del
                // timeline: 18 s = 8 s después del origen.
                tempo_markers: vec![TempoMarker {
                    id: "t_coro".into(),
                    start_seconds: 18.0,
                    bpm: 150.0,
                    ramp: false,
                    source_bpm: None,
                }],
                ..OriginalSnapshot::default()
            },
            sections: vec![
                OriginalSection {
                    marker_id: "verso".into(),
                    start_seconds: 0.0,
                    end_seconds: 8.0,
                },
                OriginalSection {
                    marker_id: "coro".into(),
                    start_seconds: 8.0,
                    end_seconds: 16.0,
                },
            ],
            arrangements: vec![],
            applied_arrangement_id: None,
        });

        let summary = region_to_summary(&song, &song.regions[1]);
        let structure = summary.structure.expect("structure summary");
        for (section, marker) in structure.sections.iter().zip(&song.section_markers) {
            let marker_view = marker_to_warped_summary(&song, marker).start_seconds;
            assert!(
                (section.start_seconds - marker_view).abs() < 1e-9,
                "{}: sección en {}, marca en {}",
                section.marker_id,
                section.start_seconds,
                marker_view
            );
        }
        // Con warp, 8 s de fuente a 100 BPM son 6,667 s de vista: el verso
        // NO empieza donde empezaría sin warp.
        assert!((structure.sections[1].start_seconds - 18.0).abs() > 0.5);
        // 8 s de fuente a 100 BPM son 13,33 tiempos = 3,33 compases de 4/4;
        // en vista (6,667 s a 120 BPM) siguen siendo 3,33.
        let bars = structure.sections[0].bars;
        assert!((bars - 10.0 / 3.0).abs() < 1e-9, "{bars}");
        // El coro: 6,667 s de vista a 150 BPM (compás de 1,6 s) = 4,17 compases.
        let bars = structure.sections[1].bars;
        assert!((bars - (8.0 * 100.0 / 120.0) / 1.6).abs() < 1e-9, "{bars}");
        assert!(!structure.sections[0].implicit);
        assert_eq!(structure.sections[0].kind, MarkerKind::Verse);
    }

    // ── small pure helpers ────────────────────────────────────────────────

    #[test]
    fn waveform_key_normalizes_backslashes() {
        assert_eq!(waveform_key_for_file_path("a\\b\\c.wav"), "a/b/c.wav");
        assert_eq!(waveform_key_for_file_path("a/b.wav"), "a/b.wav");
    }

    #[test]
    fn track_kind_label_maps_each_kind() {
        assert_eq!(track_kind_label(TrackKind::Audio), "audio");
        assert_eq!(track_kind_label(TrackKind::Folder), "folder");
    }

    #[test]
    fn track_depth_counts_the_parent_chain() {
        let mut song = base_song();
        song.tracks = vec![
            track("root", TrackKind::Folder, None),
            track("mid", TrackKind::Folder, Some("root")),
            track("leaf", TrackKind::Audio, Some("mid")),
        ];
        assert_eq!(track_depth(&song, "root"), 0);
        assert_eq!(track_depth(&song, "mid"), 1);
        assert_eq!(track_depth(&song, "leaf"), 2);
        assert_eq!(track_depth(&song, "missing"), 0);
    }

    #[test]
    fn parse_time_signature_accepts_valid_and_rejects_invalid() {
        assert_eq!(parse_time_signature("7/8").unwrap(), (7, 8));
        assert!(parse_time_signature("4").is_err());
        assert!(parse_time_signature("4/0").is_err());
        assert!(parse_time_signature("x/4").is_err());
    }

    #[test]
    fn beat_frames_scale_with_bpm_and_denominator() {
        // 120 bpm, quarter note, 48k -> 60/120 * 48000 = 24000 frames.
        assert_eq!(beat_frames_for_signature(120.0, 4, 48_000), 24_000);
        // Eighth-note beat unit halves the frames.
        assert_eq!(beat_frames_for_signature(120.0, 8, 48_000), 12_000);
        // Guards: never zero.
        assert!(beat_frames_for_signature(0.0, 0, 0) >= 1);
    }

    #[test]
    fn encode_peaks_base64_round_trips_little_endian_f32() {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let values = [0.0_f32, 1.0, -0.5];
        let encoded = encode_peaks_base64(&values);
        let decoded = STANDARD.decode(encoded).unwrap();
        assert_eq!(decoded.len(), values.len() * 4);
        let first = f32::from_le_bytes(decoded[0..4].try_into().unwrap());
        assert_eq!(first, 0.0);
        let third = f32::from_le_bytes(decoded[8..12].try_into().unwrap());
        assert_eq!(third, -0.5);
    }

    #[test]
    fn encode_peaks_base64_is_empty_for_no_values() {
        assert_eq!(encode_peaks_base64(&[]), "");
    }

    // ── label helpers ─────────────────────────────────────────────────────

    #[test]
    fn jump_trigger_labels_match_the_frontend_contract() {
        assert_eq!(
            pending_jump_trigger_label(&JumpTrigger::Immediate),
            "immediate"
        );
        assert_eq!(
            pending_jump_trigger_label(&JumpTrigger::NextMarker),
            "next_marker"
        );
        assert_eq!(
            pending_jump_trigger_label(&JumpTrigger::RegionEnd),
            "region_end"
        );
        assert_eq!(
            pending_jump_trigger_label(&JumpTrigger::AfterBars(4)),
            "after_bars:4"
        );
    }

    #[test]
    fn transition_labels_match_the_frontend_contract() {
        assert_eq!(transition_type_label(&TransitionType::Instant), "instant");
        assert_eq!(
            transition_type_label(&TransitionType::FadeOut {
                duration_seconds: 1.5
            }),
            "fade_out:1.5"
        );
    }

    // ── summaries ─────────────────────────────────────────────────────────

    #[test]
    fn region_to_summary_carries_fields_through() {
        let song = base_song();
        let summary = region_to_summary(&song, &song.regions[0]);
        assert_eq!(summary.id, "r1");
        assert_eq!(summary.start_seconds, 0.0);
        assert_eq!(summary.end_seconds, 12.0);
        assert_eq!(summary.master.gain, 1.0);
    }

    #[test]
    fn marker_to_summary_preserves_digit_and_name() {
        let song = base_song();
        let summary = marker_to_warped_summary(&song, &song.section_markers[0]);
        assert_eq!(summary.id, "m1");
        assert_eq!(summary.name, "Intro");
        assert_eq!(summary.digit, Some(1));
        // No warp -> position unchanged.
        assert_eq!(summary.start_seconds, 2.0);
    }

    #[test]
    fn clip_to_summary_derives_track_name_and_marks_missing_files() {
        let song = base_song();
        let cache = WaveformMemoryCache::default();
        let summary = clip_to_summary(&song, &song.clips[0], &cache, None);
        assert_eq!(summary.id, "c1");
        assert_eq!(summary.track_name, "Track t1");
        assert_eq!(summary.waveform_key, "audio/a.wav");
        // The file does not exist on disk -> flagged missing.
        assert!(summary.is_missing);
        // No warp -> source window passes through.
        assert_eq!(summary.source_window_duration_seconds, 4.0);
    }

    #[test]
    fn clip_to_summary_falls_back_to_track_id_when_track_missing() {
        let mut song = base_song();
        song.clips[0].track_id = "ghost".into();
        let cache = WaveformMemoryCache::default();
        let summary = clip_to_summary(&song, &song.clips[0], &cache, None);
        assert_eq!(summary.track_name, "ghost");
    }

    // ── song_to_view ──────────────────────────────────────────────────────

    #[test]
    fn song_to_view_maps_top_level_fields() {
        let song = base_song();
        let cache = WaveformMemoryCache::default();
        let view = song_to_view(
            &song,
            &AutomationDocument::default(),
            &std::collections::HashMap::new(),
            &cache,
            7,
            None,
            false,
        );
        assert_eq!(view.id, "song");
        assert_eq!(view.title, "Title");
        assert_eq!(view.bpm, 120.0);
        assert_eq!(view.project_revision, 7);
        assert_eq!(view.tracks.len(), 1);
        assert_eq!(view.clips.len(), 1);
        assert_eq!(view.regions.len(), 1);
        assert_eq!(view.section_markers.len(), 1);
    }

    #[test]
    fn song_to_view_derives_session_name_from_the_song_dir() {
        let song = base_song();
        let cache = WaveformMemoryCache::default();
        let view_with_dir = song_to_view(
            &song,
            &AutomationDocument::default(),
            &std::collections::HashMap::new(),
            &cache,
            1,
            Some(std::path::Path::new("/sessions/Fallos en Cantos")),
            false,
        );
        assert_eq!(
            view_with_dir.session_name.as_deref(),
            Some("Fallos en Cantos")
        );

        // No session on disk yet (landing screen) -> no name to show.
        let view_without_dir = song_to_view(
            &song,
            &AutomationDocument::default(),
            &std::collections::HashMap::new(),
            &cache,
            1,
            None,
            false,
        );
        assert_eq!(view_without_dir.session_name, None);
    }

    #[test]
    fn song_to_view_skips_waveforms_when_not_requested() {
        let song = base_song();
        let cache = WaveformMemoryCache::default();
        let view = song_to_view(
            &song,
            &AutomationDocument::default(),
            &std::collections::HashMap::new(),
            &cache,
            1,
            None,
            false,
        );
        assert!(view.waveforms.is_empty());
    }

    #[test]
    fn song_to_view_duration_covers_the_furthest_clip_and_song_duration() {
        let mut song = base_song();
        // Clip ends at 1 + 4 = 5; song.duration is 12 -> view duration >= 12.
        let view = song_to_view(
            &song,
            &AutomationDocument::default(),
            &std::collections::HashMap::new(),
            &WaveformMemoryCache::default(),
            1,
            None,
            false,
        );
        assert!(view.duration_seconds >= 12.0);

        // Extend a clip past the song duration -> view duration follows it.
        song.clips[0].timeline_start_seconds = 20.0;
        song.clips[0].duration_seconds = 5.0;
        let view = song_to_view(
            &song,
            &AutomationDocument::default(),
            &std::collections::HashMap::new(),
            &WaveformMemoryCache::default(),
            1,
            None,
            false,
        );
        assert!(view.duration_seconds >= 25.0);
    }
}
