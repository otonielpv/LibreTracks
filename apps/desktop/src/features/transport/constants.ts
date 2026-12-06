import { isMobileApp } from "@libretracks/shared/desktopApi";

import type { MidiLearnCommand } from "./types";

export const HEADER_WIDTH = 260;
/**
 * Ancho de la columna de cabeceras en la app movil.
 *
 * 260 px fijos se llevaban el ancho antes de que vieras un solo pixel de
 * audio: la regla de portrait (`clamp(12rem, 34vw, 16.25rem)`) NUNCA se aplica
 * porque Android fija `sensorLandscape`. Aqui solo caben nombre y estado; los
 * controles salen al tocar la fila, que los despliega SOBRE los carriles.
 *
 * 136 y no menos porque los cuatro botones tactiles de la cabecera de la regla
 * viven en esta columna: por debajo de eso no entran en dos filas y se salen
 * por encima de la regla. Aun asi devuelve 124 px al audio.
 *
 * Debe ir a la par con `grid-template-columns` de `.lt-mobile
 * .lt-timeline-main-grid` y `.lt-mobile .lt-timeline-bottom-grid` en
 * styles.css: si se separan, los carriles dejan de cuadrar con sus cabeceras.
 */
export const MOBILE_HEADER_WIDTH = 136;
/**
 * El ancho que la columna ocupa de verdad. Atado a la identidad NATIVA de
 * plataforma, no al ancho de ventana: redimensionar la ventana del escritorio
 * nunca debe activar nada de esto.
 */
export const TRACK_HEADER_WIDTH = isMobileApp
  ? MOBILE_HEADER_WIDTH
  : HEADER_WIDTH;
export const DEFAULT_TIMELINE_VIEWPORT_WIDTH = 1100;
export const TIMELINE_FIT_RIGHT_GUTTER_PX = 140;
export const TRACK_HEIGHT_MIN = 18;
export const TRACK_HEIGHT_MAX = 148;
export const TRACK_HEIGHT_STEP = 8;
/** Ceiling for ONE row once its own height offset is applied. Higher than
 * TRACK_HEIGHT_MAX on purpose: the point of a per-track height is being able to
 * open a single track up while the others stay collapsed, and the global
 * maximum is sized for "all rows at once", which is a different budget. */
export const TRACK_HEIGHT_ROW_MAX = 400;

export type TrackHeaderDensity =
  | "is-lane"
  | "is-micro"
  | "is-compact"
  | "is-condensed"
  | "";

export function densityFromHeight(trackHeight: number): TrackHeaderDensity {
  // Ableton-style single-line lane: everything but the name collapses away.
  if (trackHeight <= 44) return "is-lane";
  if (trackHeight <= 68) return "is-micro";
  if (trackHeight <= 80) return "is-compact";
  if (trackHeight <= 96) return "is-condensed";
  return "";
}
/**
 * The ruler's real height lives in TimelineCanvasPane.tsx (it varies by
 * platform) and is mirrored by the .lt-ruler CSS heights. This constant was a
 * stale, unused duplicate that disagreed with both — deliberately not
 * reintroduced here so there is a single source of truth.
 */
export const ZOOM_MIN = 0.0625;
export const ZOOM_MAX = 64;
export const DRAG_THRESHOLD_PX = 6;
/** Snap radius (in viewport pixels) for the Ctrl-during-drag clip magnet. */
export const CLIP_SNAP_RADIUS_PX = 12;
export const LIVE_TRACK_MIX_MIN_INTERVAL_MS = 16;
export const SCROLL_COMMIT_DEBOUNCE_MS = 100;
export const LIVE_ZOOM_COMMIT_DEBOUNCE_MS = 150;
export const DOM_EXTERNAL_DROP_PREVIEW_TTL_MS = 250;
export const NATIVE_DND_DEBUG_ENABLED =
  import.meta.env.DEV && import.meta.env.VITE_NATIVE_DND_DEBUG === "true";

/**
 * Rows at or below which the track headers and lanes mount every row, exactly
 * as before `docs/plans/completed/track-virtualization`. Above it only the rows near the
 * viewport are mounted. Provisional starting value of that plan: the baseline
 * that should confirm it (S1 ~27 rows vs. TM 138) is pending, see
 * `docs/plans/completed/track-virtualization/state/01.md`.
 */
export const TRACK_VIRTUALIZATION_MIN_ROWS = 48;
/** Height of the sticky ruler on top of the track rows, inside the same
 * vertical scroll viewport. Keep the .lt-ruler CSS heights in sync. */
export const TIMELINE_RULER_HEIGHT = isMobileApp ? 94 : 134;
/** The mounted row window snaps to multiples of this many rows, so scrolling
 * only re-renders when it crosses a block. */
export const TRACK_WINDOW_BLOCK_ROWS = 8;
/** Strips at or below which the compact/Setlist mixer mounts every strip. Much
 * lower than the rows' threshold: a strip carries a fader, a pan, a routing
 * select, a meter and several MIDI-mappable buttons, and a viewport shows ~10.
 * Opening the Setlist with 41 tracks mounted them all and blocked the Tab A7
 * for 0.4-1.0 s (2026-12-05). */
export const MIXER_VIRTUALIZATION_MIN_STRIPS = 16;

export const HARDWARE_OUTPUT_CHANNEL_COUNT = 8;
export const LIBRARY_DRAG_EDGE_BUFFER_PX = 50;
export const LIBRARY_DRAG_MAX_SCROLL_SPEED_PX = 22;
// PLAYBACK_SNAPSHOT_REANCHOR_TOLERANCE_SECONDS moved to
// @libretracks/shared/playbackClock: the remote extrapolates the playhead from
// the same snapshots and must use the same tolerance.

export const MIDI_LEARN_COMMANDS: MidiLearnCommand[] = [
  {
    key: "action:create_song",
    labelKey: "transport.settingsModal.midiLearnCreateSong",
  },
  {
    key: "action:open_project",
    labelKey: "transport.settingsModal.midiLearnOpenProject",
  },
  {
    key: "action:save_project",
    labelKey: "transport.settingsModal.midiLearnSaveProject",
  },
  {
    key: "action:save_project_as",
    labelKey: "transport.settingsModal.midiLearnSaveProjectAs",
  },
  { key: "action:undo", labelKey: "transport.settingsModal.midiLearnUndo" },
  { key: "action:redo", labelKey: "transport.settingsModal.midiLearnRedo" },
  { key: "action:play", labelKey: "timelineTopbar.play" },
  { key: "action:pause", labelKey: "timelineTopbar.pause" },
  { key: "action:stop", labelKey: "timelineTopbar.stop" },
  { key: "action:fade_out_stop", labelKey: "timelineTopbar.fadeOutStop" },
  { key: "action:previous_song", labelKey: "timelineTopbar.previous" },
  { key: "action:next_song", labelKey: "timelineTopbar.next" },
  {
    key: "action:select_previous_region",
    labelKey: "transport.settingsModal.midiLearnSelectPrevRegion",
  },
  {
    key: "action:select_next_region",
    labelKey: "transport.settingsModal.midiLearnSelectNextRegion",
  },
  {
    key: "action:region_transpose_up",
    labelKey: "transport.settingsModal.midiLearnTransposeUp",
  },
  {
    key: "action:region_transpose_down",
    labelKey: "transport.settingsModal.midiLearnTransposeDown",
  },
  {
    key: "action:region_transpose_reset",
    labelKey: "transport.settingsModal.midiLearnTransposeReset",
  },
  { key: "action:toggle_metronome", labelKey: "timelineTopbar.metronome" },
  { key: "action:toggle_voice_guide", labelKey: "timelineTopbar.voiceGuide" },
  // Ritmo (plan drum-loops, paso 10)
  { key: "action:loop_toggle", labelKey: "rhythm.midi.loopToggle" },
  { key: "action:loop_tap", labelKey: "rhythm.midi.loopTap" },
  { key: "action:oneshots_stop_all", labelKey: "rhythm.stopAll" },
  { key: "loop:pattern:next", labelKey: "rhythm.midi.patternNext" },
  { key: "loop:pattern:prev", labelKey: "rhythm.midi.patternPrev" },
  ...["a", "b", "c", "d"].map((letter) => ({
    key: `loop:var:${letter}`,
    labelKey: `rhythm.midi.allVariation${letter.toUpperCase()}`,
  })),
  ...Array.from({ length: 8 }, (_, row) => ({
    key: `loop:row:${row + 1}:toggle`,
    labelKey: `rhythm.midi.row${row + 1}`,
  })),
  ...Array.from({ length: 12 }, (_, pad) => ({
    key: `oneshot:${pad + 1}`,
    labelKey: `rhythm.midi.pad${pad + 1}`,
  })),
  ...["a", "b", "c", "d"].map((letter) => ({
    key: `oneshot:bank:${letter}`,
    labelKey: `rhythm.midi.bank${letter.toUpperCase()}`,
  })),
  { key: "mixer:loops:volume", labelKey: "rhythm.midi.loopsVolume" },
  { key: "mixer:oneshots:volume", labelKey: "rhythm.midi.oneShotsVolume" },
  { key: "action:toggle_vamp", labelKey: "timelineToolbar.vampButton" },
  { key: "action:cancel_jump", labelKey: "timelineToolbar.cancelJump" },
  {
    key: "action:create_marker",
    labelKey: "transport.settingsModal.midiLearnCreateMarker",
  },
  // Video live control (paso 13); dispatched by video/live.rs.
  { key: "action:video_black", labelKey: "transport.video.live.black" },
  { key: "action:video_fade_black", labelKey: "transport.video.live.fadeBlack" },
  { key: "action:video_idle", labelKey: "transport.video.live.idle" },
  { key: "action:video_output", labelKey: "transport.video.live.output" },
  {
    key: "action:set_global_jump_mode_immediate",
    labelKey: "transport.settingsModal.midiLearnGlobalJumpModeImmediate",
  },
  {
    key: "action:set_global_jump_mode_after_bars",
    labelKey: "transport.settingsModal.midiLearnGlobalJumpModeAfterBars",
  },
  {
    key: "action:set_global_jump_mode_next_marker",
    labelKey: "transport.settingsModal.midiLearnGlobalJumpModeNextMarker",
  },
  { key: "action:set_global_jump_mode_next_section", labelKey: "transport.settingsModal.midiLearnMarkerSection" },
  { key: "action:set_global_jump_mode_next_cue", labelKey: "transport.settingsModal.midiLearnMarkerCue" },
  {
    key: "action:increase_global_jump_bars",
    labelKey: "transport.settingsModal.midiLearnGlobalJumpBarsIncrease",
  },
  {
    key: "action:decrease_global_jump_bars",
    labelKey: "transport.settingsModal.midiLearnGlobalJumpBarsDecrease",
  },
  { key: "param:tempo", labelKey: "transport.settingsModal.midiLearnTempo" },
  {
    key: "param:global_jump_mode",
    labelKey: "transport.settingsModal.midiLearnGlobalJumpMode",
  },
  {
    key: "param:metronome_volume",
    labelKey: "transport.settingsModal.metronomeVolume",
  },
  {
    key: "param:global_jump_bars",
    labelKey: "transport.settingsModal.globalJumpBars",
  },
  {
    key: "action:set_song_jump_trigger_immediate",
    labelKey: "transport.settingsModal.midiLearnSongJumpTriggerImmediate",
  },
  {
    key: "action:set_song_jump_trigger_after_bars",
    labelKey: "transport.settingsModal.midiLearnSongJumpTriggerAfterBars",
  },
  {
    key: "action:set_song_jump_trigger_region_end",
    labelKey: "transport.settingsModal.midiLearnSongJumpTriggerRegionEnd",
  },
  {
    key: "action:set_song_jump_trigger_next_marker",
    labelKey: "transport.settingsModal.midiLearnSongJumpTriggerNextMarker",
  },
  { key: "action:set_song_jump_trigger_next_section", labelKey: "transport.settingsModal.midiLearnSongSection" },
  { key: "action:set_song_jump_trigger_next_cue", labelKey: "transport.settingsModal.midiLearnSongCue" },
  {
    key: "action:increase_song_jump_bars",
    labelKey: "transport.settingsModal.midiLearnSongJumpBarsIncrease",
  },
  {
    key: "action:decrease_song_jump_bars",
    labelKey: "transport.settingsModal.midiLearnSongJumpBarsDecrease",
  },
  {
    key: "param:song_jump_trigger",
    labelKey: "transport.settingsModal.midiLearnSongJumpTrigger",
  },
  {
    key: "param:song_jump_bars",
    labelKey: "transport.settingsModal.songJumpBars",
  },
  {
    key: "action:set_song_transition_instant",
    labelKey: "transport.settingsModal.midiLearnSongTransitionInstant",
  },
  {
    key: "action:set_song_transition_fade_out",
    labelKey: "transport.settingsModal.midiLearnSongTransitionFadeOut",
  },
  {
    key: "param:song_transition_mode",
    labelKey: "transport.settingsModal.midiLearnSongTransitionMode",
  },
  {
    key: "action:set_vamp_mode_section",
    labelKey: "transport.settingsModal.midiLearnVampModeSection",
  },
  { key: "action:set_vamp_mode_section_marker", labelKey: "transport.settingsModal.midiLearnVampSection" },
  { key: "action:set_vamp_mode_cue", labelKey: "transport.settingsModal.midiLearnVampCue" },
  {
    key: "action:set_vamp_mode_bars",
    labelKey: "transport.settingsModal.midiLearnVampModeBars",
  },
  {
    key: "param:vamp_mode",
    labelKey: "transport.settingsModal.midiLearnVampMode",
  },
  {
    key: "action:increase_vamp_bars",
    labelKey: "transport.settingsModal.midiLearnVampBarsIncrease",
  },
  {
    key: "action:decrease_vamp_bars",
    labelKey: "transport.settingsModal.midiLearnVampBarsDecrease",
  },
  { key: "param:vamp_bars", labelKey: "transport.settingsModal.vampBars" },
  { key: "param:jump_bars", labelKey: "transport.settingsModal.jumpBars" },
];
