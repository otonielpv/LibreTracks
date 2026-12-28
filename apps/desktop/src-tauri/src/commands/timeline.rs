//! Every command in this file is `(async)`. Going back to a plain
//! `#[tauri::command]` is a regression, not a style choice.
//!
//! Tauri runs a plain command inline in the IPC handler, i.e. on the main
//! thread: the GTK main loop that also drives WebKitGTK's rendering on Linux,
//! and the loop that owns the WebView2 host window on Windows. `(async)` only
//! picks the threadpool; the bodies stay synchronous.
//!
//! Why it matters here: every command takes the session lock, and most of
//! them persist the project to disk and push a command to the engine, so
//! inline they froze the window for as long as that took.
//!
//! The `*_live` / `*_realtime` commands are streamed from a drag, so two of
//! them can now be in flight at once. Their callers serialize them on the JS
//! side — one call outstanding, newest value wins; see
//! `apps/desktop/src/features/transport/latestWinsStream.ts`. A new streamed
//! command needs the same treatment.

use tauri::State;

use crate::audio::automation::{AutomationCue, MixScene, SceneMode};
use crate::infra::error::DesktopError;
use crate::models::{SongStructureResult, TransportSnapshot};
use crate::state::{
    ClipMoveRequest, DesktopState, KeyChangeInput, RulerMarkerPlacement, RulerMarkerRef,
};
use libretracks_core::{Arrangement, MarkerCategory, MarkerKind, MidiClip, TrackKind};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateClipPlacement {
    clip_id: String,
    timeline_start_seconds: f64,
    /// Put the copy on another track (Alt/Option+drag onto another lane).
    #[serde(default)]
    target_track_id: Option<String>,
}
#[tauri::command(async)]
pub fn move_clip(
    clip_id: String,
    timeline_start_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_clip(&clip_id, timeline_start_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

/// Reassign a clip to a different track. Backs the compact view's right-
/// click "Mover a track…" submenu. If the original track was auto-created
/// and loses its only clip in the process, it is removed automatically.
#[tauri::command(async)]
pub fn move_clip_to_track(
    clip_id: String,
    target_track_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_clip_to_track(&clip_id, &target_track_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn move_clip_live(
    clip_id: String,
    timeline_start_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_clip_live(&clip_id, timeline_start_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn move_clips_batch(
    moves: Vec<ClipMoveRequest>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_clips_batch(&moves, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn move_clips_live_batch(
    moves: Vec<ClipMoveRequest>,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_clips_live_batch(&moves, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_clip(
    clip_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_clip(&clip_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_clips(
    clip_ids: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_clips(&clip_ids, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_clip_window(
    clip_id: String,
    timeline_start_seconds: f64,
    source_start_seconds: f64,
    duration_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_clip_window(
            &clip_id,
            timeline_start_seconds,
            source_start_seconds,
            duration_seconds,
            &state.audio,
        )
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_clip_color(
    clip_id: String,
    color: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_clip_color(&clip_id, color.as_deref(), &state.audio)
        .map_err(|error| error.to_string())
}

/// Clip volume while its fader moves: straight to the engine, no model write,
/// no undo. `update_clip_gain` commits it on release.
#[tauri::command(async)]
pub fn update_live_clip_gain(
    clip_ids: Vec<String>,
    gain: f64,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    crate::state::check_clip_gain(gain)
        .and_then(|()| state.audio.update_live_clip_gain(&clip_ids, gain as f32))
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_clip_gain(
    clip_ids: Vec<String>,
    gain: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_clip_gain(&clip_ids, gain, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_clip_fades(
    clip_ids: Vec<String>,
    fade_in_seconds: Option<f64>,
    fade_out_seconds: Option<f64>,
    fade_in_curve: Option<libretracks_core::FadeCurve>,
    fade_out_curve: Option<libretracks_core::FadeCurve>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let curves = crate::state::arrangement::ClipFadeCurveUpdate {
        fade_in_curve,
        fade_out_curve,
    };
    session
        .update_clip_fades(&clip_ids, fade_in_seconds, fade_out_seconds, curves, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn duplicate_clip(
    clip_id: String,
    timeline_start_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .duplicate_clip(&clip_id, timeline_start_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn duplicate_clips(
    placements: Vec<DuplicateClipPlacement>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    let placements = placements
        .into_iter()
        .map(|placement| {
            (
                placement.clip_id,
                placement.timeline_start_seconds,
                placement.target_track_id,
            )
        })
        .collect::<Vec<_>>();

    session
        .duplicate_clips_to_tracks(&placements, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn split_clip(
    clip_id: String,
    split_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .split_clip(&clip_id, split_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn split_clips(
    clip_ids: Vec<String>,
    split_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .split_clips(&clip_ids, split_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn undo_action(state: State<'_, DesktopState>) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let snapshot = session
        .undo_action(&state.audio)
        .map_err(|error| error.to_string())?;
    drop(session);
    state.notify_midi_runtime();
    Ok(snapshot)
}

#[tauri::command(async)]
pub fn redo_action(state: State<'_, DesktopState>) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let snapshot = session
        .redo_action(&state.audio)
        .map_err(|error| error.to_string())?;
    drop(session);
    state.notify_midi_runtime();
    Ok(snapshot)
}

#[tauri::command(async)]
pub fn create_section_marker(
    start_seconds: f64,
    kind: Option<MarkerKind>,
    variant: Option<u8>,
    name: Option<String>,
    category_override: Option<libretracks_core::MarkerCategory>,
    cue_name: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .create_section_marker_in_lane(
            start_seconds,
            kind,
            variant,
            name,
            category_override,
            cue_name,
            &state.audio,
        )
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_section_marker(
    section_id: String,
    name: String,
    start_seconds: f64,
    // Set only when the drag crossed into the other ruler lane; `None` leaves
    // the marker's existing category untouched.
    category_override: Option<MarkerCategory>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_section_marker(
            &section_id,
            &name,
            start_seconds,
            category_override,
            &state.audio,
        )
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_section_marker(
    section_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_section_marker(&section_id, &state.audio)
        .map_err(|error| error.to_string())
}

/// Mueve una selección de marcas de la regla (secciones, tempo, compás) en un
/// solo paso de deshacer. Posiciones en tiempo de vista.
#[tauri::command(async)]
pub fn move_ruler_markers(
    moves: Vec<RulerMarkerPlacement>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_ruler_markers(&moves, &state.audio)
        .map_err(|error| error.to_string())
}

/// Copia cada marca a la posición indicada, en un solo paso de deshacer.
#[tauri::command(async)]
pub fn duplicate_ruler_markers(
    copies: Vec<RulerMarkerPlacement>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .duplicate_ruler_markers(&copies, &state.audio)
        .map_err(|error| error.to_string())
}

/// Borra una selección de marcas de la regla en un solo paso de deshacer.
#[tauri::command(async)]
pub fn delete_ruler_markers(
    markers: Vec<RulerMarkerRef>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_ruler_markers(&markers, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn create_song_region(
    start_seconds: f64,
    end_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .create_song_region(start_seconds, end_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

/// Append a fresh empty song to the project. Backs the compact view's
/// "+ Nueva canción" button. The new song is placed one bar after the
/// previous one's end (or at t=0 for the first song) and is itself one
/// bar wide so it's visible in the DAW view immediately; it resizes to
/// fit the first clip dropped into it. `template` lays it out from a song
/// template; without it the default template in Settings applies, if any.
#[tauri::command(async)]
pub fn create_empty_song(
    name: Option<String>,
    template: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .create_empty_song(name.as_deref(), template.as_deref(), &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_region(
    region_id: String,
    name: String,
    start_seconds: f64,
    end_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_region(&region_id, &name, start_seconds, end_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn move_song_region(
    region_id: String,
    delta_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_song_region(&region_id, delta_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

/// Reordena la canción como en una lista: la lleva a `target_index`
/// (0 = primera). Lo usan las vistas compacta y live, que no tienen eje de
/// tiempo con el que hablar en segundos.
#[tauri::command(async)]
pub fn reorder_song_region(
    region_id: String,
    target_index: usize,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .reorder_song_region(&region_id, target_index, &state.audio)
        .map_err(|error| error.to_string())
}

// ── Arreglos de canción (reordenar, repetir y quitar secciones) ───────────
//
// Cada orden es una sola actualización persistida y una sola entrada de
// deshacer. Devuelven el snapshot más los avisos de captura.

/// Guarda el original de la canción tal como está en el timeline.
#[tauri::command(async)]
pub fn capture_song_structure(
    region_id: String,
    state: State<'_, DesktopState>,
) -> Result<SongStructureResult, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .capture_song_structure(&region_id, &state.audio)
        .map_err(|error| error.to_string())
}

/// Crea o actualiza un arreglo; con `apply` además lo escribe en el timeline.
#[tauri::command(async)]
pub fn save_song_arrangement(
    region_id: String,
    arrangement: Arrangement,
    apply: bool,
    state: State<'_, DesktopState>,
) -> Result<SongStructureResult, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .save_song_arrangement(&region_id, arrangement, apply, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_song_arrangement(
    region_id: String,
    arrangement_id: String,
    state: State<'_, DesktopState>,
) -> Result<SongStructureResult, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .delete_song_arrangement(&region_id, &arrangement_id, &state.audio)
        .map_err(|error| error.to_string())
}

/// «Restablecer como el original» de un bloque editado.
#[tauri::command(async)]
pub fn reset_arrangement_block(
    region_id: String,
    arrangement_id: String,
    block_id: String,
    state: State<'_, DesktopState>,
) -> Result<SongStructureResult, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .reset_arrangement_block(&region_id, &arrangement_id, &block_id, &state.audio)
        .map_err(|error| error.to_string())
}

/// Aplica un arreglo guardado; `null` vuelve al original.
#[tauri::command(async)]
pub fn apply_song_arrangement(
    region_id: String,
    arrangement_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<SongStructureResult, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .apply_song_arrangement(&region_id, arrangement_id.as_deref(), &state.audio)
        .map_err(|error| error.to_string())
}

/// Vuelve al original y olvida original y arreglos.
#[tauri::command(async)]
pub fn discard_song_structure(
    region_id: String,
    state: State<'_, DesktopState>,
) -> Result<SongStructureResult, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .discard_song_structure(&region_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_region_transpose(
    region_id: String,
    transpose_semitones: i32,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_region_transpose(&region_id, transpose_semitones, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_region_warp(
    region_id: String,
    warp_enabled: bool,
    warp_source_bpm: Option<f64>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_region_warp(&region_id, warp_enabled, warp_source_bpm, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn set_song_region_tempo(
    region_id: String,
    bpm: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_song_region_tempo(&region_id, bpm, &state.audio)
        .map_err(|error| error.to_string())
}

/// Realtime master-gain stream during drag. Bridge-only: pushes the value to
/// the engine and returns immediately. No model write, no snapshot, no undo.
/// Use `update_song_region_master_gain` on pointer-up to commit the value.
#[tauri::command(async)]
pub fn update_live_region_master_gain(
    region_id: String,
    master_gain: f64,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    if !master_gain.is_finite() || master_gain < 0.0 {
        return Err("master gain must be a finite, non-negative number".into());
    }
    state
        .audio
        .update_live_region_master_gain(&region_id, master_gain as f32)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_region_master_gain(
    region_id: String,
    master_gain: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_region_master_gain(&region_id, master_gain, &state.audio)
        .map_err(|error| error.to_string())
}

/// One song master per entry, committed as a single undo step ("Nivelar
/// canciones").
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegionMasterGain {
    pub region_id: String,
    pub master_gain: f64,
}

#[tauri::command(async)]
pub fn update_song_region_master_gains(
    gains: Vec<RegionMasterGain>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let gains: Vec<(String, f64)> = gains
        .into_iter()
        .map(|entry| (entry.region_id, entry.master_gain))
        .collect();
    session
        .update_song_region_master_gains(&gains, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_region_fades(
    region_id: String,
    fade_in_seconds: f64,
    fade_out_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_region_fades(&region_id, fade_in_seconds, fade_out_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_region_voice_guide_count_style(
    region_id: String,
    count_style: Option<libretracks_core::VoiceGuideCountStyle>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_region_voice_guide_count_style(&region_id, count_style, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_song_region(
    region_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_song_region(&region_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn split_song_region(
    region_id: String,
    split_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .split_song_region(&region_id, split_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn upsert_midi_clip(
    clip: MidiClip,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let snapshot = session
        .upsert_midi_clip(clip, &state.audio)
        .map_err(|error| error.to_string())?;
    drop(session);
    state.notify_midi_runtime();
    Ok(snapshot)
}

#[tauri::command(async)]
pub fn delete_midi_clip(
    clip_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_midi_clip(&clip_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn move_midi_clip(
    clip_id: String,
    timeline_start_seconds: f64,
    target_track_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_midi_clip(
            &clip_id,
            timeline_start_seconds,
            target_track_id.as_deref(),
            &state.audio,
        )
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn preview_midi_clip(clip: MidiClip, state: State<'_, DesktopState>) -> Result<(), String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .preview_midi_clip(clip)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn set_midi_track_routing(
    track_id: String,
    port: Option<String>,
    channel: Option<u8>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_midi_track_routing(&track_id, port.as_deref(), channel, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn set_midi_track_enabled(
    track_id: String,
    enabled: bool,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let snapshot = session
        .set_midi_track_enabled(&track_id, enabled, &state.audio)
        .map_err(|error| error.to_string())?;
    drop(session);
    state.notify_midi_runtime();
    Ok(snapshot)
}

#[tauri::command(async)]
pub fn set_automation_track_enabled(
    enabled: bool,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_automation_track_enabled(enabled, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn upsert_automation_cue(
    cue: AutomationCue,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .upsert_automation_cue(cue, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_automation_cue(
    cue_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_automation_cue(&cue_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn add_automation_track(
    after_track_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .add_automation_track(after_track_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn remove_automation_track(
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .remove_automation_track(&state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn set_automation_track_position(
    after_track_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_automation_track_position(after_track_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn upsert_mix_scene(
    scene: MixScene,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .upsert_mix_scene(scene, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_mix_scene(
    scene_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_mix_scene(&scene_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn reorder_mix_scenes(
    scene_ids: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .reorder_mix_scenes(&scene_ids, &state.audio)
        .map_err(|error| error.to_string())
}

/// Engage, toggle or release a mix scene by hand (plan live-scenes, paso 02).
#[tauri::command(async)]
pub fn trigger_mix_scene(
    scene_id: String,
    mode: SceneMode,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .trigger_mix_scene(&scene_id, mode, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn assign_section_marker_digit(
    section_id: String,
    digit: Option<u8>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .assign_section_marker_digit(&section_id, digit, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn set_section_marker_kind(
    section_id: String,
    kind: MarkerKind,
    variant: Option<u8>,
    cue_name: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_section_marker_kind(&section_id, kind, variant, cue_name, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn set_section_marker_color(
    section_id: String,
    color: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_section_marker_color(&section_id, color, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_tempo(
    bpm: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_tempo(bpm, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_region_key(
    region_id: String,
    key: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_region_key(&region_id, key, &state.audio)
        .map_err(|error| error.to_string())
}

/// Replaces the song's key changes (modulations); the initial key stays.
#[tauri::command(async)]
pub fn set_song_region_key_changes(
    region_id: String,
    changes: Vec<KeyChangeInput>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_song_region_key_changes(&region_id, changes, &state.audio)
        .map_err(|error| error.to_string())
}

/// Persists the width of a song's column in the compact view. Pure view
/// state — see `set_song_region_compact_width`. `width_rem: None` restores
/// the default width.
#[tauri::command(async)]
pub fn set_song_region_compact_width(
    region_id: String,
    width_rem: Option<f64>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_song_region_compact_width(&region_id, width_rem, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn upsert_song_tempo_marker(
    start_seconds: f64,
    bpm: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .upsert_song_tempo_marker(start_seconds, bpm, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn set_song_tempo_marker_ramp(
    marker_id: String,
    ramp: bool,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_song_tempo_marker_ramp(&marker_id, ramp, &state.audio)
        .map_err(|error| error.to_string())
}

/// Añade un punto de velocidad (automatización de tempo que cambia la
/// velocidad del audio) en `start_seconds` (vista), opcionalmente ya con tempo.
#[tauri::command(async)]
pub fn insert_song_speed_point(
    start_seconds: f64,
    bpm: Option<f64>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .insert_song_speed_point(start_seconds, bpm, &state.audio)
        .map_err(|error| error.to_string())
}

/// «Desde aquí»: tempo (cambia la velocidad del audio) y/o tono (semitonos,
/// sin cambiar la velocidad) desde `start_seconds` (vista). Un paso de deshacer.
#[tauri::command(async)]
pub fn apply_song_changes_at(
    start_seconds: f64,
    bpm: Option<f64>,
    semitones: Option<i32>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .apply_song_changes_at(start_seconds, bpm, semitones, &state.audio)
        .map_err(|error| error.to_string())
}

/// Tempo, compás y escala de la grabación de una canción (diálogo «Datos de
/// la canción»). `key`: ausente = no tocar; `null`/vacío = sin escala.
#[tauri::command(async)]
pub fn set_song_region_info(
    region_id: String,
    bpm: Option<f64>,
    signature: Option<String>,
    key: Option<String>,
    set_key: Option<bool>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let key = set_key.unwrap_or(false).then_some(key);
    session
        .set_song_region_info(&region_id, bpm, signature, key, &state.audio)
        .map_err(|error| error.to_string())
}

/// Cambia los semitonos y/o la posición (vista) de un cambio de tono.
#[tauri::command(async)]
pub fn update_song_pitch_change(
    change_id: String,
    semitones: Option<i32>,
    start_seconds: Option<f64>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_pitch_change(&change_id, semitones, start_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

/// Borra un cambio de tono audible.
#[tauri::command(async)]
pub fn delete_song_pitch_change(
    change_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_song_pitch_change(&change_id, &state.audio)
        .map_err(|error| error.to_string())
}

/// El tempo que suena desde un punto de velocidad o el arranque de una canción.
#[tauri::command(async)]
pub fn set_song_speed_bpm(
    point: crate::state::SpeedPointRef,
    bpm: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_song_speed_bpm(&point, bpm, &state.audio)
        .map_err(|error| error.to_string())
}

/// Rampa del carril de tempo desde un punto hasta el siguiente de su canción.
#[tauri::command(async)]
pub fn set_song_speed_ramp(
    point: crate::state::SpeedPointRef,
    ramp: bool,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_song_speed_ramp(&point, ramp, &state.audio)
        .map_err(|error| error.to_string())
}

/// Convierte una marca de tempo en punto de velocidad o la devuelve a
/// describir la grabación.
#[tauri::command(async)]
pub fn set_song_tempo_marker_speed(
    marker_id: String,
    changes_speed: bool,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .set_song_tempo_marker_speed(&marker_id, changes_speed, &state.audio)
        .map_err(|error| error.to_string())
}

/// Mueve un punto de velocidad a `start_seconds` (vista) dentro de su canción.
#[tauri::command(async)]
pub fn move_song_speed_point(
    marker_id: String,
    start_seconds: f64,
    bpm: Option<f64>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_song_speed_point(&marker_id, start_seconds, bpm, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_song_tempo_marker(
    marker_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_song_tempo_marker(&marker_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_song_time_signature(
    signature: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_song_time_signature(&signature, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn upsert_song_time_signature_marker(
    start_seconds: f64,
    signature: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .upsert_song_time_signature_marker(start_seconds, &signature, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_song_time_signature_marker(
    marker_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_song_time_signature_marker(&marker_id, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn create_track(
    name: String,
    kind: TrackKind,
    insert_after_track_id: Option<String>,
    parent_track_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .create_track(
            &name,
            kind,
            insert_after_track_id.as_deref(),
            parent_track_id.as_deref(),
            &state.audio,
        )
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn move_track(
    track_id: String,
    insert_after_track_id: Option<String>,
    insert_before_track_id: Option<String>,
    parent_track_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .move_track(
            &track_id,
            insert_after_track_id.as_deref(),
            insert_before_track_id.as_deref(),
            parent_track_id.as_deref(),
            &state.audio,
        )
        .map_err(|error| error.to_string())
}

/// RuntimeUpdateKind: ModelOnly — only name/metadata changes are accepted here.
/// Mix fields (volume/pan/muted/solo/audioTo) must use `commit_track_mix_change`.
#[tauri::command(async)]
pub fn update_track(
    track_id: String,
    name: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let name = name.unwrap_or_default();
    session
        .update_track_metadata(&track_id, &name, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_track_color(
    track_id: String,
    color: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_track_color(&track_id, color.as_deref(), &state.audio)
        .map_err(|error| error.to_string())
}

/// Colorea por grupo (guía, batería, guitarras…) las pistas dadas, o todas si
/// la lista viene vacía. Ver `DesktopSession::color_tracks_by_group`.
#[tauri::command(async)]
pub fn color_tracks_by_group(
    track_ids: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .color_tracks_by_group(&track_ids, &state.audio)
        .map_err(|error| error.to_string())
}

/// Reordena las pistas por grupo. Ver `DesktopSession::sort_tracks_by_group`.
#[tauri::command(async)]
pub fn sort_tracks_by_group(state: State<'_, DesktopState>) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .sort_tracks_by_group(&state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_track_collapsed(
    track_id: String,
    collapsed: bool,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_track_collapsed(&track_id, collapsed, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_track_height_offset(
    track_id: String,
    height_offset: Option<i32>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_track_height_offset(&track_id, height_offset, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_track_transpose_enabled(
    track_id: String,
    transpose_enabled: bool,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_track_transpose_enabled(&track_id, transpose_enabled, &state.audio)
        .map_err(|error| error.to_string())
}

/// Words a template matches dropped stems against to land on this track.
#[tauri::command(async)]
pub fn update_track_match_aliases(
    track_id: String,
    aliases: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_track_match_aliases(&track_id, &aliases, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_track_channel_mode(
    track_id: String,
    channel_mode: libretracks_core::ChannelMode,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_track_channel_mode(&track_id, channel_mode, &state.audio)
        .map_err(|error| error.to_string())
}

/// Guía de la secuencia: `Some(true)` la marca, `Some(false)` la descarta y
/// `None` la deja a lo que diga su nombre.
#[tauri::command(async)]
pub fn update_track_guide(
    track_id: String,
    guide: Option<bool>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_track_guide(&track_id, guide, &state.audio)
        .map_err(|error| error.to_string())
}

/// «Separar canales L/R»: duplica la pista (mismos ficheros) y deja la
/// original en Solo izquierdo y la nueva en Solo derecho. Un paso de deshacer.
#[tauri::command(async)]
pub fn split_track_channels(
    track_id: String,
    left_name: String,
    right_name: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .split_track_channels(&track_id, &left_name, &right_name, &state.audio)
        .map_err(|error| error.to_string())
}

/// Alias del conmutador «Mono» anterior al modo de canal, para invitados de
/// versiones viejas: `true` = Mono, `false` = Stereo.
#[tauri::command(async)]
pub fn update_track_mono_downmix(
    track_id: String,
    mono_downmix: bool,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .update_track_mono_downmix(&track_id, mono_downmix, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn update_track_mix_realtime(
    track_id: String,
    volume: Option<f64>,
    pan: Option<f64>,
    muted: Option<bool>,
    solo: Option<bool>,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    state
        .audio
        .update_live_track_mix(&track_id, volume, pan, muted, solo, None)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn commit_track_mix_change(
    track_id: String,
    volume: Option<f64>,
    pan: Option<f64>,
    muted: Option<bool>,
    solo: Option<bool>,
    audio_to: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .commit_track_mix_model_and_command(
            &track_id,
            volume,
            pan,
            muted,
            solo,
            audio_to.as_deref(),
            &state.audio,
        )
        .map_err(|error| error.to_string())
}

/// Arrastre del EQ (plan track-eq, D9): solo motor, sin modelo ni historial.
/// La UI lo limita a un envío por frame de animación.
#[tauri::command(async)]
pub fn update_track_eq_realtime(
    track_id: String,
    eq: Option<libretracks_core::TrackEq>,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    state
        .audio
        .update_live_track_eq(&track_id, eq.as_ref())
        .map_err(|error| error.to_string())
}

/// RTA del editor de EQ: elige la pista que analiza el motor (`None` apaga).
#[tauri::command(async)]
pub fn set_track_eq_analyzer(
    track_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    state
        .audio
        .set_track_analyzer(track_id.as_deref())
        .map_err(|error| error.to_string())
}

/// RTA: bandas en dB (log, 20 Hz - 20 kHz) de la pista analizada. Barato:
/// el editor lo pide unas 30 veces por segundo mientras está abierto. Fuera
/// del hilo principal como todos (la FFT no debe frenar la UI).
#[tauri::command(async)]
pub fn get_track_eq_spectrum(state: State<'_, DesktopState>) -> Vec<f32> {
    state.audio.read_track_spectrum()
}

/// Confirmación del EQ al soltar: modelo + deshacer + motor, recortado.
#[tauri::command(async)]
pub fn commit_track_eq_change(
    track_id: String,
    eq: Option<libretracks_core::TrackEq>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .commit_track_eq_model_and_command(&track_id, eq, &state.audio)
        .map_err(|error| error.to_string())
}

/// Arrastre del EQ de máster de una canción (plan track-eq-2, E10): solo
/// motor, sin modelo ni deshacer.
#[tauri::command(async)]
pub fn update_song_master_eq_realtime(
    region_id: String,
    eq: Option<libretracks_core::TrackEq>,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    state
        .audio
        .set_song_master_eq(&region_id, eq.as_ref())
        .map_err(|error| error.to_string())
}

/// Confirmar el EQ de máster de una canción: modelo + un paso de deshacer.
#[tauri::command(async)]
pub fn commit_song_master_eq_change(
    region_id: String,
    eq: Option<libretracks_core::TrackEq>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .commit_song_master_eq(&region_id, eq, &state.audio)
        .map_err(|error| error.to_string())
}

/// Un cambio del lote de `commit_track_eqs_change`.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackEqChange {
    pub track_id: String,
    pub eq: Option<libretracks_core::TrackEq>,
}

/// El EQ de varias pistas a la vez (plan track-eq-2, paso 02): un paso de
/// deshacer, una orden al motor por pista.
#[tauri::command(async)]
pub fn commit_track_eqs_change(
    changes: Vec<TrackEqChange>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .commit_track_eqs_model_and_command(
            changes.into_iter().map(|c| (c.track_id, c.eq)).collect(),
            &state.audio,
        )
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn delete_track(
    track_id: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_track(&track_id, &state.audio)
        .map_err(|error| error.to_string())
}

/// Delete a multi-track selection in one transaction (single engine sync +
/// snapshot + history entry), instead of the frontend looping `delete_track`
/// per id, which made the tracks disappear one by one.
#[tauri::command(async)]
pub fn delete_tracks(
    track_ids: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .delete_tracks(&track_ids, &state.audio)
        .map_err(|error| error.to_string())
}

/// Las secciones de una canción para elegirlas en el asistente de medley, sin
/// capturar ni cambiar nada.
#[tauri::command(async)]
pub fn get_song_sections_preview(
    region_id: String,
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::models::view::StructureSectionSummary>, String> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .song_sections_preview(&region_id)
        .map_err(|error| error.to_string())
}

/// Crea o rehace un medley (ver `state::medley`). Un paso de deshacer.
#[tauri::command(async)]
pub fn create_medley(
    plan: crate::state::MedleyPlan,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .create_medley(plan, &state.audio)
        .map_err(|error| error.to_string())
}

/// Fundido entre dos canciones seguidas de un medley (plan crossfade, paso 01):
/// 0 lo quita. Un paso de deshacer.
#[tauri::command(async)]
pub fn set_song_transition_fade(
    from_region_id: String,
    to_region_id: String,
    seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .set_song_transition_fade(&from_region_id, &to_region_id, seconds, &state.audio)
        .map_err(|error| error.to_string())
}

/// Crossfade real de una canción con la anterior de su medley (plan crossfade,
/// paso 03); `seconds` nulo o 0 lo quita. Un paso de deshacer.
#[tauri::command(async)]
pub fn set_song_crossfade(
    region_id: String,
    seconds: Option<f64>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .set_song_crossfade(&region_id, seconds, &state.audio)
        .map_err(|error| error.to_string())
}

/// La unión antes de `region_id` desde el Setlist: `mode` es "stop" (parte
/// el medley), "medley" (pega y enlaza) o "crossfade" (igual, con `seconds`).
/// Un paso de deshacer.
#[tauri::command(async)]
pub fn set_song_junction(
    region_id: String,
    mode: String,
    seconds: Option<f64>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .set_song_junction(&region_id, &mode, seconds, &state.audio)
        .map_err(|error| error.to_string())
}

/// Pone la forma del crossfade de una canción con la anterior: curva
/// (`equalPower`, `linear` o `sCurve`) y punto de cruce (0,25 a 0,75). Un paso
/// de deshacer.
#[tauri::command(async)]
pub fn set_song_crossfade_shape(
    region_id: String,
    curve: String,
    crossing: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .set_song_crossfade_shape(&region_id, &curve, crossing, &state.audio)
        .map_err(|error| error.to_string())
}

/// Pone o quita (`name` nulo/vacío) el medley de varias canciones.
#[tauri::command(async)]
pub fn set_songs_medley(
    region_ids: Vec<String>,
    name: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .set_songs_medley(&region_ids, name.as_deref(), &state.audio)
        .map_err(|error| error.to_string())
}

/// «Ajustar el clic al tempo de la pista»: marca de tempo que mueve la
/// cuadrícula, el clic y la voz guía sin cambiar nunca la velocidad del audio.
#[tauri::command(async)]
pub fn set_song_click_tempo_at(
    start_seconds: f64,
    bpm: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .set_song_click_tempo_at(start_seconds, bpm, &state.audio)
        .map_err(|error| error.to_string())
}
