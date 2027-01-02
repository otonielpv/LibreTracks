import { AUX_FADER_SCALE, positionToGain } from "./faderScale";
import {
  getCumulativeMusicalPosition,
  rampBpmAt,
  type TempoRamp,
  type TimelineRegion,
} from "./timelineMath";

/** Max linear gain the click / voice-guide aux faders reach (+20 dB ≈ 10×). */
const AUX_MAX_GAIN = positionToGain(1, AUX_FADER_SCALE);

export type TrackChannelMode = "stereo" | "mono" | "left" | "right";

/** Mirrors Rust `EqBandKind` (serde camelCase). */
export type EqBandKind = "lowCut" | "lowShelf" | "peak" | "highShelf" | "highCut" | "notch";

/** Mirrors Rust `EqBand`. `slope` (12 o 24 dB/oct) solo cuenta en los cortes. */
export type EqBand = {
  enabled: boolean;
  kind: EqBandKind;
  frequencyHz: number;
  gainDb: number;
  q: number;
  slope: 12 | 24;
};

/** Mirrors Rust `TrackEq`: bypass global y hasta 6 bandas. */
export type TrackEq = {
  enabled: boolean;
  bands: EqBand[];
};

/**
 * Preset de EQ (plan track-eq-2, paso 01). Los de fábrica (`factory: true`,
 * id `factory-*`) son de solo lectura y la UI traduce su nombre por id.
 */
export type EqPreset = {
  id: string;
  name: string;
  eq: TrackEq;
  factory?: boolean;
};

export type PlaybackState = "empty" | "stopped" | "playing" | "paused";
export type TrackKind = "audio" | "folder" | "midi" | "video";
export type JumpTriggerLabel =
  | "immediate"
  | "next_marker"
  | "next_section"
  | "next_cue"
  | "region_end"
  | `after_bars:${number}`;
export type TransitionTypeLabel = "instant" | `fade_out:${number}`;

/** Semantic section type. Mirrors Rust `MarkerKind` (snake_case serde). Drives
 * the pre-recorded voice-guide clip and the marker's colour/icon. `custom` is
 * the default for user-defined sections and for markers from sessions saved
 * before the voice-guide feature. */
export type MarkerKind =
  | "intro"
  | "verse"
  | "pre_chorus"
  | "chorus"
  | "post_chorus"
  | "bridge"
  | "breakdown"
  | "drop"
  | "solo"
  | "outro"
  | "acapella"
  | "instrumental"
  | "interlude"
  | "refrain"
  | "tag"
  | "vamp"
  | "ending"
  | "exhortation"
  | "rap"
  | "turnaround"
  // Dynamic guide cues (Build, All In, Drums In, ...): one-shot spoken
  // instructions within a section, no count-in. Appended after the sections;
  // the C++ clip bank indexes by order, so never reorder, only append.
  | "ad_lib"
  | "all_in"
  | "bass"
  | "big_ending"
  | "break"
  | "build"
  | "drums_in"
  | "drums"
  | "guitar"
  | "hits"
  | "hold"
  | "key_change_down"
  | "key_change_up"
  | "keys"
  | "last_time"
  | "slowly_build"
  | "softly"
  | "swell"
  | "worship_freely"
  | "ease_down"
  | "get_ready"
  | "next_song"
  | "drum_solo"
  | "bass_solo"
  | "guitar_solo"
  | "tempo_up"
  | "tempo_down"
  // Spoken count: a cue whose variant is the number ("one", "two"...).
  | "count"
  | "count_it"
  | "silence"
  | "loud"
  | "here_we_go"
  | "horns"
  // Anuncio personalizado: un WAV de la carpeta de cues, por su nombre
  // (`cueName` en la marca). No está en CUE_KINDS: el menú ofrece cada
  // archivo, no un tipo genérico.
  | "custom_cue"
  | "custom";

/** Whether a marker behaves as a song section (Verse, Chorus — name + count-in)
 * or a dynamic cue (Build, All In — one-shot, no count-in). Normally derived
 * from the kind; a marker dragged to the other ruler lane stores an override
 * (see `categoryOverride` on {@link SectionMarkerSummary}). */
export type MarkerCategory = "section" | "cue";

/** The dynamic-cue kinds. Single source of truth shared by every surface
 * (desktop editor, voice-guide labels, and the remote, which must NOT offer
 * cues as jump targets). Mirrors the cue half of the Rust `MarkerKind` enum. */
export const CUE_KINDS: readonly MarkerKind[] = [
  "get_ready",
  "here_we_go",
  "count_it",
  "build",
  "slowly_build",
  "ease_down",
  "all_in",
  "drums_in",
  "break",
  "hold",
  "softly",
  "loud",
  "silence",
  "swell",
  "hits",
  "last_time",
  "big_ending",
  "key_change_up",
  "key_change_down",
  "tempo_up",
  "tempo_down",
  "drums",
  "bass",
  "guitar",
  "keys",
  "horns",
  "ad_lib",
  "worship_freely",
  "count",
] as const;

const CUE_KIND_SET: ReadonlySet<MarkerKind> = new Set<MarkerKind>([...CUE_KINDS, "custom_cue"]);

/** Whether a kind is a dynamic cue or a song section (mirrors Rust
 * `MarkerKind::category`). `custom` and any unknown value count as a section. */
export function markerKindCategory(
  kind: MarkerKind | undefined,
): MarkerCategory {
  return kind && CUE_KIND_SET.has(kind) ? "cue" : "section";
}

/** The category that actually governs a marker: the lane the user dragged it
 * into, else the one its kind implies. Mirrors Rust `Marker::category`.
 *
 * Anything that branches on section-vs-cue — which ruler lane it draws in,
 * whether it is a jump target, whether it gets a count-in — must call this
 * rather than {@link markerKindCategory}, or a dragged marker keeps behaving
 * like its old category. Use `markerKindCategory` only when asking about a bare
 * kind with no marker in hand (e.g. building the "Type" menu). */
export function markerCategory(marker: {
  kind?: MarkerKind;
  categoryOverride?: MarkerCategory | null;
}): MarkerCategory {
  return marker.categoryOverride ?? markerKindCategory(marker.kind);
}

/** Resting-state colour per marker kind. Sections read as distinct hues;
 * cues share a warmer accent family; `custom` is a neutral grey. Single source
 * of truth shared by the desktop timeline and the remote. */
const MARKER_KIND_COLORS: Record<MarkerKind, string> = {
  intro: "#8ea3b0",
  verse: "#5aa9e6",
  pre_chorus: "#7ec4cf",
  chorus: "#f6a14c",
  post_chorus: "#f4c95d",
  bridge: "#b08be0",
  breakdown: "#9b8cff",
  drop: "#e8607a",
  solo: "#e0d35a",
  outro: "#8ea3b0",
  acapella: "#d98fb0",
  instrumental: "#6fbf9b",
  interlude: "#88c0a8",
  refrain: "#6ec0d6",
  tag: "#c9a26b",
  vamp: "#a6c47e",
  ending: "#9aa0a8",
  exhortation: "#d4a05a",
  rap: "#c77dd4",
  turnaround: "#7fa8d0",
  custom: "#bacac5",
  build: "#e0894a",
  slowly_build: "#d98f5c",
  all_in: "#e07a4a",
  drums_in: "#d4924a",
  break: "#8a96a0",
  hold: "#9aa6b0",
  softly: "#9fb0bd",
  swell: "#c0a06a",
  hits: "#e06a6a",
  last_time: "#cf8a5a",
  big_ending: "#d9665a",
  key_change_up: "#6fbf9b",
  key_change_down: "#6fa8bf",
  drums: "#caa06a",
  bass: "#b0926a",
  guitar: "#c2a072",
  keys: "#b89a72",
  ad_lib: "#c79a8a",
  worship_freely: "#b89ad0",
  // Warm oranges mirror the intensity cues (build/all_in); next_song borrows the
  // structural blue of the section palette since it is announced like one.
  get_ready: "#d9a05c",
  ease_down: "#8fb0a8",
  next_song: "#7f9fd0",
  // Instrument solos: variations of Solo's yellow, so they read as solos but
  // can still be told apart from it and from each other.
  drum_solo: "#e8b04f",
  bass_solo: "#c8d65a",
  guitar_solo: "#f0915a",
  // Tempo cues next to the key-change greens, in a cooler teal: both say
  // "something about the song changes here".
  tempo_up: "#5cc6c0",
  tempo_down: "#4f9fb8",
  // Counts are timing, not dynamics: the neutral grey of the click family.
  count: "#a7b4bd",
  // Count it is timing too, a shade warmer than the counts it asks for.
  count_it: "#b8b0a0",
  // Silence a darker shade of Break's grey, Loud a redder shade of Build's
  // orange.
  silence: "#77818f",
  loud: "#e8665a",
  // Here we go is a start signal, the same gold family as Get ready.
  here_we_go: "#e6bd6a",
  // Horns sits with the other instrument cues, a brassier shade of their tan.
  horns: "#d4a85a",
  custom_cue: "#ff9f6e",
};

/** Resting-state colour for a kind. Falls back to the custom grey for unknown
 * values (e.g. a snapshot from a newer build). */
export function markerKindColor(kind: MarkerKind | undefined): string {
  return MARKER_KIND_COLORS[kind ?? "custom"] ?? MARKER_KIND_COLORS.custom;
}

/** Effective colour of a marker: an explicit per-marker `color` override (used
 * by Custom markers) wins; otherwise the kind palette. Shared by desktop and
 * remote so both render the same colour. */
export function markerColor(marker: {
  kind?: MarkerKind;
  color?: string | null;
}): string {
  return marker.color ?? markerKindColor(marker.kind);
}

export type SectionMarkerSummary = {
  id: string;
  name: string;
  startSeconds: number;
  digit?: number | null;
  /** Optional for backward compat with snapshots that predate the field;
   * treat a missing value as "custom". */
  kind?: MarkerKind;
  /** Numbered section variant (Verse 2, Chorus 3). Absent = unnumbered base. */
  variant?: number | null;
  /** User-chosen colour override (Custom markers). Absent = use the kind
   * palette. */
  color?: string | null;
  /** Lane the user dragged this marker into, overriding what its kind implies.
   * Absent — the default, and what every marker created before this feature has
   * — means "wherever my kind belongs". Read it via {@link markerCategory}. */
  categoryOverride?: MarkerCategory | null;
  /** Anuncio personalizado (`kind === "custom_cue"`): el nombre de su WAV en
   * la carpeta de cues (sin extensión). */
  cueName?: string | null;
};

/** Un anuncio personalizado disponible (ver `listCustomVoiceCues`). */
export type CustomVoiceCue = {
  /** Nombre del WAV sin extensión: lo que guarda la marca en `cueName`. */
  name: string;
  /** «subir_intensidad_fuerte» → «Subir intensidad fuerte». */
  label: string;
  /** Es un archivo del usuario y no del paquete de voces: se puede borrar. */
  removable?: boolean;
};

export type SongMasterSummary = {
  /** Linear gain multiplier applied by the mixer to the post-mix bus while the
   * playhead lies inside this region. 1.0 means unity. */
  gain: number;
  /** Song fade in from the region's start / fade out up to its end, in
   * seconds. 0 = none. Like the gain, they shape the tracks only. Optional for
   * snapshots from before song fades existed. */
  fadeInSeconds?: number;
  fadeOutSeconds?: number;
  /** EQ de máster de la canción (plan track-eq-2): sobre las pistas que
   * salen por el máster, tras su ganancia y sus fundidos. */
  eq?: TrackEq | null;
};

/** Fallback width (rem) for a compact-view song column, used only when the
 * title cannot be measured (SSR / jsdom). Normally a column with no persisted
 * width sizes itself to its song's name, with the "Song 1" baseline as the
 * floor — see `autoColumnWidthRem`. Kept in sync with the
 * `--lt-compact-column-width` fallback in styles.css. */
export const COMPACT_COLUMN_DEFAULT_WIDTH_REM = 14;
/** Bounds for a width the user drags to, mirroring
 * MIN/MAX_COMPACT_COLUMN_WIDTH_REM in the Rust validation module. The backend
 * clamps to the same range, so a value that escapes the UI (hand-edited
 * session) still lands somewhere usable.
 *
 * Note this MIN is deliberately below the auto-fit baseline: the default
 * width keeps a song's title readable, but a user who explicitly drags a
 * column narrower is allowed to go all the way down to a play button and a
 * truncated name. */
export const COMPACT_COLUMN_MIN_WIDTH_REM = 5;
export const COMPACT_COLUMN_MAX_WIDTH_REM = 48;

/** A key change inside a song: the ORIGINAL key (before the song's transpose)
 * that rules from `startSeconds` on. Mirrors Rust `KeyChangeSummary`. */
export type KeyChangeSummary = {
  id: string;
  startSeconds: number;
  key: string;
};

/** Un cambio de tono audible (ver `SongRegionSummary.pitchChanges`). */
export type PitchChangeSummary = {
  id: string;
  startSeconds: number;
  /** Transposición total desde aquí (no relativa al cambio anterior). */
  semitones: number;
};

/** La transposición que suena en `seconds` dentro de una canción: la del
 * último cambio de tono en o antes de él, o la de la canción. */
export function regionTransposeAt(
  region: Pick<SongRegionSummary, "transposeSemitones" | "pitchChanges">,
  seconds: number,
): number {
  let semitones = region.transposeSemitones;
  for (const change of [...(region.pitchChanges ?? [])].sort((a, b) => a.startSeconds - b.startSeconds)) {
    if (change.startSeconds > seconds + 1e-6) break;
    semitones = change.semitones;
  }
  return semitones;
}

export type CrossfadeCurve = "equalPower" | "linear" | "sCurve";

/** Forma de un crossfade: curva y punto de cruce (0,25 a 0,75; 0,5 = a la mitad). */
export type CrossfadeShape = { curve: CrossfadeCurve; crossing: number };

export type SongRegionSummary = {
  id: string;
  coverImage?: string | null;
  name: string;
  startSeconds: number;
  endSeconds: number;
  transposeSemitones: number;
  /** The song's original musical key in canonical sharp notation (e.g. `"Dm"`,
   * `"F#"`), or `null` when unset. The key shown on the region is this value
   * transposed by `transposeSemitones` — see `regionEffectiveKey`. */
  key: string | null;
  /** Key changes (modulations) inside the song, in timeline order. `key` is
   * the key it STARTS in; each change rules from its `startSeconds` (timeline
   * view seconds, like every other position here) until the next. Absent from
   * hosts that predate the feature. See `regionKeyAt`. */
  keyChanges?: KeyChangeSummary[];
  /** Cambios de tono AUDIBLES dentro de la canción (segundos de vista): desde
   * cada uno suena con esa transposición total, sin cambiar la velocidad. */
  pitchChanges?: PitchChangeSummary[];
  /** Loop de batería propio de la canción (plan drum-loops). Ausente si no
   * tiene o si el host es anterior. */
  loop?: RegionLoop | null;
  /** Letra en proyección (plan lyrics-sync). Ausente si no tiene o si el host
   * es anterior. */
  lyrics?: RegionLyrics | null;
  /** When true, the region's audio is time-stretched so its `warpSourceBpm`
   * aligns with the effective timeline tempo. Applies to ALL tracks in the
   * region, independent of `transposeSemitones`. */
  warpEnabled: boolean;
  /** Original BPM of the source audio at unity speed. May be persisted while
   * `warpEnabled` is false so toggling preserves the user's value. */
  warpSourceBpm: number | null;
  /** Per-song master fader. Defaults to `{ gain: 1.0 }` if the project
   * predates the field. */
  master: SongMasterSummary;
  /** Width in rem of this song's column in the compact view, or `null` to
   * use the view's default. Pure view state persisted with the project so a
   * layout the user arranged survives reopening the session. */
  compactColumnWidthRem: number | null;
  /** Lyrics and chords of the song, synced to its markers. Absent or `null` =
   * none. */
  chart?: SongChart | null;
  /** Original captured and arrangements of the song (reorder, repeat and drop
   * sections). Absent when no original has been captured. Mirrors Rust
   * `SongStructureSummary`; the original snapshot itself never reaches the UI. */
  structure?: SongStructureSummary;
  /** How the voice guide counts into this song's sections, or `null`/absent
   * to follow the global `AppSettings.voiceGuideCountStyle`. */
  voiceGuideCountStyle?: VoiceGuideCountStyle | null;
  /** Si alguna pista de guía de la secuencia suena en la canción (por nombre
   * o elegida a mano). Ausente = desconocido (no se avisa). */
  hasGuideTrack?: boolean;
  /** Medley al que pertenece la canción: las seguidas con el mismo nombre
   * suenan de corrido, sin pausa entre ellas. Ausente = canción suelta. */
  medley?: string;
  /** La canción sigue de corrido en la siguiente (misma medley). */
  flowsIntoNext?: boolean;
  /** Crossfade con la canción anterior del medley, en segundos. Ausente = ninguno. */
  crossfadeSeconds?: number;
  /** Forma del crossfade con la anterior. Ausente = la de por defecto (Suave, a la mitad). */
  crossfadeShape?: CrossfadeShape;
};

/**
 * How the voice guide lays out the spoken count-in before a section. Mirrors
 * Rust `VoiceGuideCountStyle` (camelCase on the wire):
 * - `full`: "1 2 3 4", one number per beat (the original).
 * - `halfThenFull`: "1 · 2 · | 1 2 3 4", a bar in half notes first, then the
 *   normal count. What bands do at fast tempos.
 * - `halfTime`: "1 · 2 · | 3 · 4 ·", the whole count at half speed.
 * The half styles only apply in even simple meters (2/4, 4/4); in 3/4 or 6/8
 * the engine falls back to `full`.
 */
export type VoiceGuideCountStyle = "full" | "halfThenFull" | "halfTime";

export const VOICE_GUIDE_COUNT_STYLES: readonly VoiceGuideCountStyle[] = [
  "full",
  "halfThenFull",
  "halfTime",
];

export function isVoiceGuideCountStyle(
  value: unknown,
): value is VoiceGuideCountStyle {
  return (
    typeof value === "string" &&
    (VOICE_GUIDE_COUNT_STYLES as readonly string[]).includes(value)
  );
}

/**
 * Where the track and folder meters measure (`lt::TrackMeterMode` in the
 * engine). Mirrors Rust `lt_audio_engine_v2::TrackMeterMode` (camelCase).
 */
export type TrackMeterMode = "postFader" | "postPan" | "preFader";

export const TRACK_METER_MODES: readonly TrackMeterMode[] = [
  "postFader",
  "postPan",
  "preFader",
];

export function isTrackMeterMode(value: unknown): value is TrackMeterMode {
  return (
    typeof value === "string" &&
    (TRACK_METER_MODES as readonly string[]).includes(value)
  );
}

/** Which section of the chart plays from a marker. Anchored to the ORIGINAL
 * marker id: a repeat `"{id}~{n}"` created by an arrangement uses the link of
 * `id`. Mirrors Rust `ChartLink`. */
export type ChartLink = {
  markerId: string;
  /** Index of the section in the chart text, from 0. */
  section: number;
  /** When each line starts, in beats from the marker. Absent or empty = the
   * lines are spread evenly until the next marker. */
  lineBeats?: number[];
  /** Times the section plays in a row inside this marker (a long chorus sung
   * twice). Absent = once. Mirrors Rust `ChartLink.repeat`. */
  repeat?: number;
  /** Beats BEFORE the marker this section's lyrics are already shown (a
   * pickup: the singing starts in the bar before the section). Absent = on
   * the marker. Mirrors Rust `ChartLink.lead_beats`. */
  leadBeats?: number;
};

/** A song's lyrics and chords (ChordPro text) and how they follow its markers.
 * Mirrors Rust `SongChart`. */
export type SongChart = {
  text: string;
  links: ChartLink[];
  /** Where it was imported from, for "Update from Planning Center". Absent
   * for charts written or imported from a file. Mirrors Rust `ChartSource`. */
  source?: ChartSource;
  /** This song's own lyrics follow (focus of 1, 2 or 3 lines, the whole
   * section, or off). Absent = the device's general one. Mirrors Rust
   * `ChartFollow`; an unknown value is read as absent. */
  follow?: ChartFollow;
};

/** What the lyrics follow highlights and keeps in view. */
export type FollowFocus = 1 | 2 | 3 | "section" | "off";
export type ChartFollow = { focus: FollowFocus };

/** The service a chart was imported from. It never syncs on its own. */
export type ChartSource = {
  /** "planningCenter"; kept as text so an unknown source survives a save. */
  provider: "planningCenter" | (string & {});
  songId: string;
  arrangementId: string;
  planItemId?: string;
  /** Key in the source (`chord_chart_key`, or the service's). */
  key?: string;
  /** The arrangement's `updated_at` when it was imported. */
  updatedAt?: string;
  /** `chartTextHash` of the text as saved: another hash = edited here. */
  importedHash: string;
};

/** One section of a song's captured original, as the arrangement editor
 * paints it. Mirrors Rust `StructureSectionSummary`. */
export type StructureSectionSummary = {
  markerId: string;
  /** Empty for the implicit "Start" section — the UI names it (i18n). */
  name: string;
  kind: MarkerKind;
  variant: number | null;
  color: string | null;
  /** The span between the song start and its first section marker. */
  implicit: boolean;
  /** View-time bounds, as if the original sat on the timeline from the region
   * start (it does when no arrangement is applied). */
  startSeconds: number;
  endSeconds: number;
  /** Length in bars at the tempo and meter in force when it starts. */
  bars: number;
};

export type ArrangementBlockSummary = {
  id: string;
  sectionMarkerId: string;
  /** Has its own content: it was edited and no longer follows the original. */
  edited?: boolean;
};

export type ArrangementSummary = {
  id: string;
  name: string;
  blocks: ArrangementBlockSummary[];
};

export type SongStructureSummary = {
  sections: StructureSectionSummary[];
  arrangements: ArrangementSummary[];
  /** Arrangement written on the timeline now; `null` = the timeline is the
   * original. */
  appliedArrangementId: string | null;
};

export type SongTempoRegionSummary = SongRegionSummary & TimelineRegion;

export type TempoMarkerSummary = {
  id: string;
  startSeconds: number;
  sourceStartSeconds?: number;
  bpm: number;
  /** The tempo glides from `bpm` to the next tempo marker's, reached there
   * (a ramp, as a sloped segment of Ableton's tempo automation). */
  ramp?: boolean;
  /** Punto de velocidad (automatización de tempo): el tempo de la grabación
   * desde aquí, a velocidad original. Con él, `bpm` es el tempo que SUENA y el
   * audio se estira (`bpm / sourceBpm`). Ausente: la marca solo describe la
   * grabación y no cambia la velocidad del audio. */
  sourceBpm?: number;
};

export type TimeSignatureMarkerSummary = {
  id: string;
  startSeconds: number;
  signature: string;
};

export type PendingJumpSummary = {
  targetMarkerId: string;
  targetMarkerName: string;
  targetDigit?: number | null;
  trigger: JumpTriggerLabel;
  executeAtSeconds: number;
  /** Jump destination in view seconds — marks where playback lands. */
  targetSeconds?: number | null;
  transition: TransitionTypeLabel;
};

export type ActiveVampSummary = {
  startSeconds: number;
  endSeconds: number;
};

export type AutomationTransitionMode = "instant" | "fade_out";

export type AutomationTransitionSummary = {
  mode: AutomationTransitionMode;
  durationSeconds?: number | null;
};

export type AutomationJumpTargetSummary =
  | { kind: "marker"; markerId: string }
  | { kind: "region"; regionId: string }
  | { kind: "frame"; seconds: number };

/** One action of a cue's job. Discriminated by `type`. A `jump`, if present,
 * is always the last action. */
export type AutomationActionSummary =
  | {
      type: "jump";
      target: AutomationJumpTargetSummary;
      transition: AutomationTransitionSummary;
      mixSceneId?: string | null;
    }
  | { type: "setTrackMute"; trackId: string; muted: boolean }
  | { type: "setTrackSolo"; trackId: string; solo: boolean }
  | {
      type: "setTrackMix";
      trackId: string;
      volume?: number | null;
      pan?: number | null;
      rampSeconds?: number | null;
    }
  /** El EQ entero de una pista (plan track-eq-2): `eq: null` lo quita y
   * `rampSeconds` lo recorre en el motor en ese tiempo. */
  | {
      type: "setTrackEq";
      trackId: string;
      eq: TrackEq | null;
      rampSeconds?: number | null;
    }
  /** Enciende o apaga el EQ de una pista (bypass). */
  | { type: "setTrackEqEnabled"; trackId: string; enabled: boolean }
  /** El volumen de la canción donde está el cue (ganancia lineal, el mismo
   * valor que su fader). No lleva id de canción a propósito. */
  | { type: "setSongVolume"; volume: number; rampSeconds?: number | null }
  /** Starts the vamp by itself: the section the cue sits in, or that many
   * bars. It never turns it off; leaving the loop is up to the person. */
  | { type: "startVamp"; bars?: number | null }
  | {
      type: "applyScene";
      sceneId: string;
      rampSeconds?: number | null;
      /** Engage (default), toggle or release the scene. */
      mode?: MixSceneMode;
    }
  | {
      type: "setPad";
      enabled: boolean;
      padId: string;
      padKey: number;
      volume: number;
      output: string;
      /** Soft-entrance seconds when this cue turns the pad on (0/undefined = instant). */
      fadeInSeconds?: number | null;
      /** Soft-exit seconds when this cue turns the pad off / swaps key (0/undefined = fast). */
      fadeOutSeconds?: number | null;
    }
  /** Click settings a cue changes. Every field is optional: absent = left as
   * it is. Volumes and pitches are not automatable. */
  | {
      type: "setMetronome";
      enabled?: boolean | null;
      accentEnabled?: boolean | null;
      /** Index into METRONOME_SOUND_PRESETS. */
      accentPreset?: number | null;
      beatPreset?: number | null;
      /** One of METRONOME_SUBDIVISIONS (1 = off). */
      subdivision?: number | null;
      subdivisionPreset?: number | null;
      output?: string | null;
    }
  /** Voice-guide settings a cue changes; same absent = unchanged rule. A
   * song's own count style still overrides `countStyle`. */
  | {
      type: "setVoiceGuide";
      enabled?: boolean | null;
      language?: string | null;
      output?: string | null;
      leadBars?: number | null;
      countInEnabled?: boolean | null;
      countStyle?: VoiceGuideCountStyle | null;
    }
  | { type: "wait"; durationSeconds: number };

export type AutomationCueSummary = {
  id: string;
  name: string;
  atSeconds: number;
  enabled: boolean;
  /** Max times the cue fires per session; null/undefined = unlimited. */
  maxRuns?: number | null;
  /** True once the cue used up its run limit this session (shown as off). */
  exhausted?: boolean;
  /** Ordered actions executed in sequence when the playhead reaches atSeconds. */
  actions: AutomationActionSummary[];
  /**
   * Fire this long BEFORE the section at the anchor really starts (e.g. a
   * lyric change that has to be on screen when the singing begins). Absent =
   * fire on the anchor. In a live jump into the section it fires that long
   * before the jump. Clips/cues with a jump keep the jump on the bar.
   */
  lead?: LeadTime | null;
  /** View-space instant the lead fires at in linear playback (read-only). */
  leadStartSeconds?: number | null;
};

/**
 * How far ahead of its anchor a MIDI clip or automation cue fires. A beat is
 * the time signature's denominator note (like the metronome); bars use the
 * governing signature; seconds are fixed time.
 */
export type LeadTime =
  | { unit: "beats"; count: number }
  | { unit: "bars"; count: number }
  | { unit: "seconds"; seconds: number };

/** Programa de proyección de letras. Espejo de Rust `LyricsSoftware`;
 * `unknown` es un programa que esta versión no conoce. */
export type LyricsSoftware = "proPresenter" | "freeShow" | "holyrics" | "openLp" | "unknown";

/** Cómo avanzan las diapositivas dentro de una sección. Espejo de `StepMode`. */
export type LyricsStepMode = "auto" | "manual" | "off";

export type LyricsOverrideTarget =
  | { type: "group"; label: string }
  | { type: "clear" }
  | { type: "clearText" }
  | { type: "skip" };

/** Corrección manual del emparejado: `markerId` base (todas las repeticiones)
 * o con `~n` (solo esa). Espejo de `SectionOverride`. */
export type LyricsSectionOverride = {
  markerId: string;
  target: LyricsOverrideTarget;
};

/** La presentación de una canción en un programa. Espejo de `LyricsLink`. */
export type LyricsLink = {
  software: LyricsSoftware;
  presentationId?: string | null;
  presentationName: string;
  overrides?: LyricsSectionOverride[];
  /** Diapositivas elegidas a mano por marca (id exacto), en la numeración
   * del programa. Espejo de `SlideSelection`. */
  slides?: LyricsSlideSelection[];
  /** Qué se muestra al empezar la canción; ausente = automático. */
  start?: LyricsStartTarget | null;
};

export type LyricsSlideSelection = { markerId: string; indexes: number[] };

export type LyricsStartTarget =
  | { type: "clear" }
  | { type: "clearText" }
  | { type: "slide"; index: number };

/** Cómo pasan las diapositivas de una sección. Espejo de `SlideTiming`. */
export type LyricsSlideTiming =
  | { type: "auto" }
  | { type: "everyBars"; bars: number }
  | { type: "recorded" }
  | { type: "firstOnly" };

export type LyricsSectionTiming = { markerId: string; timing: LyricsSlideTiming };

/** Cambio de diapositiva dentro de una sección, en pulsos desde su inicio. */
export type LyricsStep = {
  markerId: string;
  offsetBeats: number;
};

/** Letra en proyección de una canción. Espejo de Rust `RegionLyrics`. */
export type RegionLyrics = {
  enabled: boolean;
  links: LyricsLink[];
  steps?: LyricsStep[];
  /** Modo de antes: solo para las secciones sin uno propio en `sections`. */
  stepMode: LyricsStepMode;
  /** Cómo avanza cada sección, por id de marca exacto. */
  sections?: LyricsSectionTiming[];
  /** Adelanto propio de una marca (id exacto). */
  leads?: Array<{ markerId: string; lead: LeadTime }>;
  lead?: LeadTime | null;
};

/** Ajustes globales de la letra en proyección (`lyrics.json`). Espejo de
 * Rust `LyricsConfig`. El token va aparte, al llavero. */
export type LyricsConfig = {
  enabled: boolean;
  software: LyricsSoftware | null;
  host: string;
  port: number | null;
  lead: LeadTime;
  clearOnSongEnd: boolean;
  clearOnStop: boolean;
  paused: boolean;
  /** Programas cuyo tutorial de configuración ya se vio o se saltó. */
  tutorialDone: LyricsSoftware[];
};

export type MixSceneMode = "apply" | "toggle" | "restore";

/** Which tracks a scene rule picks (plan live-scenes, D4/D5). */
export type MixSceneTrackSelector =
  | { type: "track"; trackId: string }
  | { type: "activeSong" }
  | { type: "folder"; name: string }
  | { type: "nameContains"; words: string[] };

export type MixSceneVolumeChange =
  | { type: "absolute"; value: number }
  | { type: "relativeDb"; value: number };

export type MixScenePanChange =
  | { type: "absolute"; value: number }
  | { type: "relative"; value: number };

export type MixSceneTrackChange = {
  volume?: MixSceneVolumeChange | null;
  pan?: MixScenePanChange | null;
  muted?: boolean | null;
  solo?: boolean | null;
  eq?: MixSceneEqChange | null;
};

/**
 * Lo que una regla hace con el EQ (plan track-eq-2, paso 03): encender o
 * apagar, o poner la curva de un preset (copiada en `eq` al elegirlo, así
 * borrar el preset no rompe la escena).
 */
export type MixSceneEqChange = {
  enabled?: boolean | null;
  presetId?: string | null;
  eq?: TrackEq | null;
};

export type MixSceneRule = {
  select: MixSceneTrackSelector;
  except?: MixSceneTrackSelector[];
  change: MixSceneTrackChange;
};

export type MixSceneSummary = {
  id: string;
  name: string;
  /** Ramp when engaged or released by hand, in seconds (0 = instant). */
  rampSeconds: number;
  rules: MixSceneRule[];
};

export type PendingAutomationCueSummary = {
  cueId: string;
  cueName: string;
  executeAtSeconds: number;
  /** Jump destination in view seconds — lets the playhead move there instantly. */
  targetSeconds: number;
  target: AutomationJumpTargetSummary;
};

/**
 * Present (non-null) only when the user has added the automation track to the
 * timeline. The track is a synthetic UI lane, not a real `TrackSummary`.
 */
export type AutomationTrackSummary = {
  /** Id of the audio track the lane sits after; `null` = first row. */
  afterTrackId?: string | null;
  /** Whether the lane runs. Cues stay authored while it is off. */
  enabled?: boolean;
};

export type TrackSummary = {
  id: string;
  name: string;
  kind: TrackKind;
  parentTrackId?: string | null;
  depth: number;
  hasChildren: boolean;
  volume: number;
  pan: number;
  muted: boolean;
  solo: boolean;
  audioTo: string;
  transposeEnabled: boolean;
  /**
   * Qué canales de la fuente suenan, como el Utility de Ableton: estéreo,
   * mono (suma) o solo un lado centrado por los dos altavoces. Se aplica antes
   * del paneo. No toca el fichero: es reversible. Opcional; ausente = estéreo.
   */
  channelMode?: TrackChannelMode;
  /** Tiene algún clip estéreo (o aún sin onda analizada): habilita «Separar
   * canales L/R». */
  hasStereoAudio?: boolean;
  color?: string | null;
  /** True for tracks the system conjured because a clip needed a home (e.g.
   * drop into the compact view's song column). Auto-tracks are removed
   * automatically the moment their last clip leaves them — user-created
   * tracks never disappear on their own. Optional + defaults to false for
   * back-compat with older snapshots that lacked the field. */
  autoCreated?: boolean;
  /**
   * MIDI routing, meaningful only on `kind === "midi"` tracks. The port is the
   * cable the messages leave by (null = the app-wide output device); the
   * channel is which of the 16 addresses inside that cable they are tagged
   * with, and every event inherits it unless it overrides it.
   */
  midiPort?: string | null;
  midiChannel?: number;
  /** Whether a midi track sends. Its equivalent of mute/solo. */
  midiEnabled?: boolean;
  /** Whether a folder track is collapsed in the arrangement. Persisted with
   * the song so a folder the user collapsed is still collapsed next time they
   * open the session. Optional + defaults to false for back-compat with
   * snapshots written before the field existed. */
  collapsed?: boolean;
  /** Extra pixels this track's arrangement row gets on top of the global track
   * height, so one track can stay tall while the rest are collapsed. Stored as
   * an offset (not an absolute height) so the global height control still
   * shifts every row by the same amount and keeps the differences the user
   * set. Absent/null = the track just follows the global height. */
  heightOffset?: number | null;
  /** Words a dropped stem's file name is matched against so a template drops
   * it here ("EG", "Guitarra"…). On a folder, a match creates a child inside
   * it. Absent/empty = the track never receives stems by name. */
  matchAliases?: string[];
  /** The song (region id) this track was created for when a template lays
   * out per-song tracks. Absent/null = shared by every song. */
  songRegionId?: string | null;
  /** Ecualizador paramétrico de la pista (plan track-eq). Ausente = la pista
   * nunca ha tenido EQ. Solo suena en pistas de audio. */
  eq?: TrackEq | null;
  /** Guía de la secuencia elegida a mano: `true` la marca, `false` la
   * descarta, `null`/ausente = según su nombre. */
  guide?: boolean | null;
  /** Si es la guía de la secuencia (lo elegido o, si no, el nombre). */
  isGuide?: boolean;
};

export function formatTransposeSemitones(value: number): string {
  if (value === 0) {
    return "0";
  }

  return value > 0 ? `+${value}` : `${value}`;
}

/** Display a tempo without inventing or destroying precision.
 *
 * BPM is stored as f64 all the way down (tempo markers, `warpSourceBpm`), so a
 * 130.5 marker really is 130.5. Formatting it with `toFixed(0)` used to render
 * it as "131", which reads as if warp had rounded the tempo it was matching.
 * Integers stay bare (`120`), fractional values keep up to two decimals with
 * trailing zeros trimmed (`130.5`, `96.41`).
 */
export function formatBpm(bpm: number): string {
  if (!Number.isFinite(bpm)) return "";
  if (Number.isInteger(bpm)) return String(bpm);
  return bpm.toFixed(2).replace(/\.?0+$/, "");
}

/** Punto de control de la curva de un fade; (0.5, 0.5) es la recta. */
export type FadeCurve = { x: number; y: number };

export type ClipWarpPiece = {
  viewOffsetSeconds: number;
  viewLengthSeconds: number;
  sourceOffsetSeconds: number;
  sourceLengthSeconds: number;
};

export type ClipSummary = {
  id: string;
  trackId: string;
  trackName: string;
  filePath: string;
  waveformKey: string;
  isMissing: boolean;
  timelineStartSeconds: number;
  sourceStartSeconds: number;
  sourceWindowDurationSeconds: number;
  sourceDurationSeconds: number;
  durationSeconds: number;
  gain: number;
  color?: string | null;
  /** Fade in desde el inicio del clip / fade out hasta su final, en segundos
   * de fuente. Ausente = sin fade. */
  fadeInSeconds?: number | null;
  fadeOutSeconds?: number | null;
  /** Punto de control de la curva de cada fade, en el cuadrado del propio
   * fade (x desde el borde en silencio hasta el nivel pleno, y = ganancia).
   * Ausente = recta. Se arrastra libre, como el asa de curva de Live. */
  fadeInCurve?: FadeCurve | null;
  fadeOutCurve?: FadeCurve | null;
  /** Modo de canal de su pista (ausente = estéreo): la onda pinta solo el
   * canal que suena. */
  channelMode?: TrackChannelMode;
  /** Automatización de tempo dentro del clip: trozos de estiramiento
   * uniforme (relativos al clip) para dibujar la forma de onda donde suena.
   * Ausente cuando el clip se estira igual de principio a fin. */
  warpPieces?: ClipWarpPiece[];
};

/** Mirrors Rust `MidiEventKind` (serde camelCase, internally tagged on `type`). */
export type MidiEventKindSummary =
  | { type: "note"; note: number; velocity: number; durationSeconds: number }
  | { type: "controlChange"; controller: number; value: number }
  | { type: "programChange"; program: number }
  | {
      type: "controlCurve";
      controller: number;
      fromValue: number;
      toValue: number;
      durationSeconds: number;
    };

export type MidiEventSummary = {
  id: string;
  /** Offset from the clip start in seconds; 0 = fires with the clip. */
  atSeconds: number;
  /**
   * Per-event channel override (1-16). Absent/null — the normal case — means
   * "use the track's channel", so a track that talks to one device is
   * configured in one place.
   */
  channel?: number | null;
  kind: MidiEventKindSummary;
};

/**
 * A bundle of MIDI messages anchored to one point on the timeline. Not a piano
 * roll — the unit is "at this point, fire these messages", which is what a
 * multitrack player needs to drive lighting desks and lyric projection.
 */
export type MidiClipSummary = {
  id: string;
  trackId: string;
  timelineStartSeconds: number;
  name: string;
  events: MidiEventSummary[];
  color?: string | null;
  /**
   * Fire this long BEFORE the section at the anchor really starts (e.g. a
   * lyric change that has to be on screen when the singing begins). Absent =
   * fire on the anchor. In a live jump into the section it fires that long
   * before the jump. Clips/cues with a jump keep the jump on the bar.
   */
  lead?: LeadTime | null;
  /** View-space instant the lead fires at in linear playback (read-only). */
  leadStartSeconds?: number | null;
};

/** How a video frame fits the output display. */
export type VideoFit = "contain" | "cover" | "stretch";

/**
 * A window of a video file on a video track. `timelineStartSeconds` and
 * `durationSeconds` are in view time (warp applied), like an audio clip;
 * `sourceStartSeconds`/`sourceDurationSeconds` are the media window in the
 * file's own clock, which is what the thumbnail strip indexes.
 */
export type VideoClipSummary = {
  id: string;
  trackId: string;
  filePath: string;
  isMissing: boolean;
  timelineStartSeconds: number;
  durationSeconds: number;
  sourceStartSeconds: number;
  sourceDurationSeconds: number;
  fadeInSeconds?: number | null;
  fadeOutSeconds?: number | null;
  /** `null` = inherit the video output's fit. */
  fit?: VideoFit | null;
  color?: string | null;
};

/** What the analysis of a video file found (stored in the library). */
export type VideoAssetInfo = {
  durationSeconds: number;
  width: number;
  height: number;
  fps: number;
  rotationDegrees?: number;
  codec: string;
  hardwareDecode?: boolean;
  hasAudio: boolean;
  keyframeIntervalSeconds?: number | null;
};

/** A video in the session library. */
export type VideoAssetSummary = {
  fileName: string;
  filePath: string;
  isMissing: boolean;
  folderPath?: string | null;
  info: VideoAssetInfo;
  /** Keyframes further apart than 2 s: jumps into it can lag. */
  hasSlowSeeks: boolean;
  /** This device cannot decode it (a phone without the codec). The file is
   * there and stays in the session; it is not missing. */
  unplayableReason?: string | null;
};

export type VideoImportResult = {
  assets: VideoAssetSummary[];
  skipped: SkippedImport[];
};

/** Whether video works on this machine (libmpv loaded), and why not. */
export type VideoLibraryStatus = {
  supportedPlatform: boolean;
  available: boolean;
  reason?: string | null;
  libraryPath?: string | null;
  clientApiVersion?: string | null;
};

/** A cached thumbnail strip: base64 JPEGs, one every `intervalSeconds`. */
export type VideoThumbnailStrip = {
  filePath: string;
  intervalSeconds: number;
  width: number;
  height: number;
  frames: string[];
};

/** The whole-clip properties the context menu and fade handles edit. */
export type VideoClipProps = {
  fadeInSeconds: number | null;
  fadeOutSeconds: number | null;
  fit: VideoFit | null;
  color: string | null;
};

/** `reference.json` of a session opened from a reference package. */
/** Una canción de referencia dentro de una sesión normal (solo esa es de solo lectura). */
export type ReferenceRegionInfo = {
  regionId: string;
  sourceTitle: string;
  renderedAt: string;
};

export type ReferenceInfo = {
  version: number;
  sourceTitle: string;
  renderedAt: string;
};

export type SongView = {
  id: string;
  title: string;
  artist?: string | null;
  key?: string | null;
  bpm: number;
  timeSignature: string;
  durationSeconds: number;
  tempoMarkers: TempoMarkerSummary[];
  timeSignatureMarkers: TimeSignatureMarkerSummary[];
  regions: SongRegionSummary[];
  sectionMarkers: SectionMarkerSummary[];
  clips: ClipSummary[];
  /** Absent on snapshots from before MIDI tracks existed. */
  midiClips?: MidiClipSummary[];
  /** Absent on snapshots from before video tracks existed. */
  videoClips?: VideoClipSummary[];
  tracks: TrackSummary[];
  automationCues?: AutomationCueSummary[];
  mixScenes?: MixSceneSummary[];
  automationTrack?: AutomationTrackSummary | null;
  waveforms?: WaveformSummaryDto[];
  /** Name of the loaded session folder. Absent on snapshots from before the
   * session name was surfaced, or when no session is loaded from disk. */
  sessionName?: string | null;
  /** Present when the session came from a reference package: read-only mode
   * (plan reference-mode). The backend enforces it; the UI mirrors it. */
  reference?: ReferenceInfo | null;
  /** Canciones de referencia dentro de una sesión normal: solo ellas están bloqueadas. */
  referenceRegions?: ReferenceRegionInfo[];
  projectRevision: number;
};

export type WaveformSummaryDto = {
  waveformKey: string;
  version: number;
  durationSeconds: number;
  sampleRate: number;
  lods: WaveformLodDto[];
  /** Set only on the partial summaries pushed by `waveform:progress` while a
   * file is still being analysed: how many seconds of the source the peaks
   * actually cover. The peaks past that point are zero-filled padding, so the
   * renderer draws the waveform up to here and marks the rest as pending.
   * Absent on a finished summary. */
  analyzedSeconds?: number;
};

export type WaveformWindowDto = {
  sampleRate: number;
  startSeconds: number;
  endSeconds: number;
  bucketCount: number;
  minPeaksBase64: string;
  maxPeaksBase64: string;
  minPeaksRightBase64?: string;
  maxPeaksRightBase64?: string;
};

export type WaveformLodDto = {
  resolutionFrames: number;
  bucketCount: number;
  minPeaks?: number[];
  maxPeaks?: number[];
  minPeaksRight?: number[];
  maxPeaksRight?: number[];
  minPeaksBase64?: string;
  maxPeaksBase64?: string;
  minPeaksRightBase64?: string;
  maxPeaksRightBase64?: string;
};

export type LibraryAssetSummary = {
  fileName: string;
  filePath: string;
  durationSeconds: number;
  isMissing: boolean;
  folderPath?: string | null;
};

/** One file an import could not read, and why. The rest of the batch still
 * went in: an unsupported file must not cost the user the other twenty-four. */
export type SkippedImport = {
  fileName: string;
  sourcePath: string;
  reason: string;
};

/** What an audio import produced: what went in, and what was left out.
 * `skipped` is empty on a clean import. */
export type LibraryImportResult = {
  assets: LibraryAssetSummary[];
  skipped: SkippedImport[];
};

export type SongPackageImportResponse = {
  snapshot: TransportSnapshot;
  libraryAssets: LibraryAssetSummary[];
};

export type AudioFileImportPayload = {
  fileName: string;
  bytes: Uint8Array | number[];
};

export type AudioFilePathImportPayload = {
  fileName: string;
  sourcePath: string;
};

export type DesktopPerformanceSnapshot = {
  copyMillis: number;
  wavAnalysisMillis: number;
  waveformWriteMillis: number;
  songSaveMillis: number;
  transportSnapshotBuildMillis: number;
  songViewBuildMillis: number;
  waveformCacheHits: number;
  waveformCacheMisses: number;
  transportSnapshotBytes: number;
  songViewBytes: number;
  lastReactRenderMillis: number;
  projectRevision: number;
  cachedWaveforms: number;
};

/**
 * Current OS resource usage for the top-bar resource meter. Mirrors the Rust
 * `SystemResourceSnapshot`. CPU values are percentages (0..100);
 * `processCpuPercent` is normalised across all cores to match Task Manager.
 * Disk values are bytes per second (0 on the first sample — no baseline yet).
 */
export type SystemResourceSnapshot = {
  processCpuPercent: number;
  processMemoryBytes: number;
  systemCpuPercent: number;
  systemMemoryUsedBytes: number;
  systemMemoryTotalBytes: number;
  diskReadBytesPerSec: number;
  diskWriteBytesPerSec: number;
  /** Audio-callback load (Ableton-style CPU meter). >100% means dropouts.
   * Only meaningful when `audioEngineActive` is true. */
  audioLoadPercent: number;
  audioUnderrunCount: number;
  audioEngineActive: boolean;
  /** iOS only: memory left before the system kills the app. 0 = not reported. */
  availableMemoryBytes: number;
};

function downsampleWaveformLod(
  lod: WaveformLodDto,
  targetResolutionFrames: number,
): WaveformLodDto {
  const sourceMin = lod.minPeaks ?? [];
  const sourceMax = lod.maxPeaks ?? [];
  const sourceMinRight = lod.minPeaksRight ?? [];
  const sourceMaxRight = lod.maxPeaksRight ?? [];
  const hasRightChannel =
    sourceMinRight.length === sourceMax.length &&
    sourceMaxRight.length === sourceMax.length;
  const chunkSize = Math.max(
    1,
    Math.ceil(targetResolutionFrames / Math.max(1, lod.resolutionFrames)),
  );
  const minPeaks: number[] = [];
  const maxPeaks: number[] = [];
  const minPeaksRight: number[] = [];
  const maxPeaksRight: number[] = [];

  for (
    let chunkStart = 0;
    chunkStart < sourceMax.length;
    chunkStart += chunkSize
  ) {
    const chunkEnd = Math.min(sourceMax.length, chunkStart + chunkSize);
    let minPeak = 1;
    let maxPeak = -1;
    let minPeakRight = 1;
    let maxPeakRight = -1;

    for (let index = chunkStart; index < chunkEnd; index += 1) {
      minPeak = Math.min(minPeak, sourceMin[index] ?? 0);
      maxPeak = Math.max(maxPeak, sourceMax[index] ?? 0);
      if (hasRightChannel) {
        minPeakRight = Math.min(minPeakRight, sourceMinRight[index] ?? 0);
        maxPeakRight = Math.max(maxPeakRight, sourceMaxRight[index] ?? 0);
      }
    }

    minPeaks.push(minPeak);
    maxPeaks.push(maxPeak);
    if (hasRightChannel) {
      minPeaksRight.push(minPeakRight);
      maxPeaksRight.push(maxPeakRight);
    }
  }

  return {
    resolutionFrames: targetResolutionFrames,
    bucketCount: maxPeaks.length,
    minPeaks,
    maxPeaks,
    ...(hasRightChannel ? { minPeaksRight, maxPeaksRight } : {}),
  };
}

export function buildWaveformLodsFromPeaks(
  minPeaks: number[],
  maxPeaks: number[],
  durationSeconds: number,
  sampleRate: number,
): WaveformLodDto[] {
  const safeSampleRate = Math.max(1, Math.round(sampleRate));
  const safeDurationSeconds = Math.max(durationSeconds, 0.001);
  const baseResolutionFrames = Math.max(
    1,
    Math.ceil(
      (safeDurationSeconds * safeSampleRate) / Math.max(1, maxPeaks.length),
    ),
  );
  const lods: WaveformLodDto[] = [
    {
      resolutionFrames: baseResolutionFrames,
      bucketCount: maxPeaks.length,
      minPeaks,
      maxPeaks,
    },
  ];

  for (const targetResolutionFrames of [2048, 16384, 131072]) {
    const previous = lods[lods.length - 1];
    if (targetResolutionFrames <= previous.resolutionFrames) {
      continue;
    }

    lods.push(downsampleWaveformLod(previous, targetResolutionFrames));
  }

  return lods;
}

/**
 * A point-in-time comparison of the three positions the backend tracks, taken
 * on each play / seek / jump.
 *
 * There is only one real clock — `lt::TransportClock`, counting frames on the
 * audio thread. Everything above it either mirrors that clock or extrapolates
 * from it on a wall clock, so this sample is how you tell a healthy mirror from
 * one that has drifted:
 *
 * - `transportPositionSeconds`: the Rust wall-clock transport clock.
 * - `enginePositionSeconds`: the Rust model's own position.
 * - `runtimeEstimatedPositionSeconds`: what the native engine reports (or, if
 *   it reports nothing, the audio controller's wall-clock estimate).
 *
 * The backend has computed this for a long time and shipped it in every
 * snapshot; nothing consumed it. The PerfHud does now — see PerfHud.tsx.
 */
export type TransportDriftSample = {
  /** What produced the sample: "play", "seek" or "jump". */
  event: string;
  transportPositionSeconds: number;
  enginePositionSeconds: number;
  runtimeEstimatedPositionSeconds?: number | null;
  runtimeRunning: boolean;
  transportMinusEngineSeconds: number;
  runtimeMinusTransportSeconds?: number | null;
  runtimeMinusEngineSeconds?: number | null;
  /** Largest absolute gap among the three pairs. The number to watch. */
  maxObservedDeltaSeconds: number;
};

export type TransportSnapshot = {
  playbackState: PlaybackState;
  positionSeconds: number;
  currentMarker?: SectionMarkerSummary | null;
  pendingMarkerJump?: PendingJumpSummary | null;
  pendingAutomationCue?: PendingAutomationCueSummary | null;
  activeVamp?: ActiveVampSummary | null;
  automationCues?: AutomationCueSummary[];
  mixScenes?: MixSceneSummary[];
  automationTrack?: AutomationTrackSummary | null;
  musicalPosition?: {
    barNumber: number;
    beatInBar: number;
    subBeat: number;
    display: string;
  };
  transportClock?: {
    anchorPositionSeconds: number;
    playbackRate?: number;
    running: boolean;
    lastSeekPositionSeconds?: number | null;
    lastStartPositionSeconds?: number | null;
    lastJumpPositionSeconds?: number | null;
  };
  pitch?: PitchPrepareSummary;
  sources?: SourceReadinessSummary;
  lastDriftSample?: TransportDriftSample | null;
  projectRevision: number;
  /** Bumps when automation changes a track's mute/solo/volume/pan. Not a
   * `projectRevision`: automation is playback state, not an edit, but the UI
   * must refetch the mix or it keeps showing the buttons from before the cue.
   * Optional for snapshots from older backends and the browser demo. */
  mixRevision?: number;
  /** Mix scenes engaged, in the order they were engaged. Optional for older
   * backends and the browser demo. */
  activeMixSceneIds?: string[];
  /** A «Fade out y parar» is running. Optional for older backends. */
  fadingToStop?: boolean;
  /** The vamp between songs is holding: paused on a song end with the click
   * still going until Play. Optional for older backends. */
  songGapVamp?: boolean;
  songDir?: string | null;
  songFilePath?: string | null;
  isNativeRuntime: boolean;
};

export type TransportClock = NonNullable<TransportSnapshot["transportClock"]>;

const SONG_TEMPO_REGION_VISUAL_END_SECONDS = 1_000_000;

export type TransportLifecycleEventKind =
  | "play"
  | "pause"
  | "stop"
  | "seek"
  | "sync";

export type TransportLifecycleEvent = {
  kind: TransportLifecycleEventKind;
  snapshot: TransportSnapshot;
  anchorPositionSeconds: number;
  emittedAtUnixMs: number;
};

export type ProjectLoadCompleteEvent = {
  snapshot: TransportSnapshot | null;
  error: string | null;
};

/**
 * Si el cortafuegos de Windows deja que el móvil llegue a LibreTracks Remote.
 *
 * `covered` es la única pregunta que importa: hay una regla de entrada activa
 * para este ejecutable en TODOS los perfiles de las redes conectadas ahora
 * mismo. Una regla que solo cubre `Public` mientras estás en una red `Private`
 * existe pero no sirve, y es el fallo que motiva todo esto — ver
 * `platform/windows_firewall.rs`.
 *
 * `known: false` significa que la consulta falló, no que esté bien: la interfaz
 * ofrece el arreglo igualmente.
 */
export type RemoteFirewallStatus = {
  supported: boolean;
  known: boolean;
  covered: boolean;
  activeProfiles: string[];
  allowedProfiles: string[];
};

/**
 * Qué tipo de fichero nuestro pide abrir el sistema (doble click en el
 * explorador, "Abrir con", arrastrarlo al icono de la app).
 *
 * Lo resuelve Rust a partir de la extensión — ver `commands/open_with.rs` — para
 * que la lista de extensiones asociadas exista en un solo sitio.
 */
export type OpenWithKind = "session" | "set" | "songPackage" | "template" | "cues";

export type OpenWithFile = {
  path: string;
  kind: OpenWithKind;
};

export type AudioMeterLevel = {
  trackId: string;
  leftPeak: number;
  rightPeak: number;
};

/** Final stereo peaks after track mix, routing, region/master gain and pan. */
export type AudioOutputMeterLevel = {
  leftPeak: number;
  rightPeak: number;
};

/** E2E-only: the most recent final stereo output frames for spectral analysis. */
export type AudioOutputCapture = {
  sampleRate: number;
  left: number[];
  right: number[];
};

/** Output-device health, emitted as `audio:device_status`. `fallbackActive`
 * means the device died (or never opened) and the engine keeps the transport
 * running on its internal silent clock while it retries the device. */
export type AudioDeviceStatusEvent = {
  fallbackActive: boolean;
  deviceName: string;
  lastError: string;
};

export type RegionMeterLevel = {
  regionId: string;
  /** Linear peak amplitude (max(|L|, |R|)) of the post-region-master signal,
   * smoothed by a 200ms release in the engine. 0 means silence or inactive. */
  peak: number;
  /** Per channel, same ballistics. Missing from a host older than stereo
   * region meters (a network session can mix versions): fall back to `peak`. */
  leftPeak?: number;
  rightPeak?: number;
};

/** How a control's value turns into a change (`ControlMode` in Rust). */
export const MIDI_CONTROL_MODES = [
  "absolute",
  "relativeTwosComplement",
  "relativeBinaryOffset",
  "relativeSignMagnitude",
  "toggle",
  "momentary",
  "trigger",
] as const;
export type MidiControlMode = (typeof MIDI_CONTROL_MODES)[number];

/**
 * Ableton Live's "Takeover Mode" (`TakeoverMode` in
 * `libretracks-core/src/midi_control.rs`): jump, pick up, or scale the
 * value until fader and target meet.
 */
export const MIDI_TAKEOVER_MODES = ["none", "pickUp", "valueScaling"] as const;
export type MidiTakeoverMode = (typeof MIDI_TAKEOVER_MODES)[number];

/**
 * A learned control (`libretracks_core::midi_control::MidiBinding`). The
 * first three fields are the pre-plan format; the rest are optional and
 * absent means the default (mode by target, full range, takeover on).
 */
export type MidiBinding = {
  status: number;
  data1: number;
  isCc: boolean;
  mode?: MidiControlMode;
  /** Lower end of the target travel, 0..1. */
  min?: number;
  /** Upper end of the target travel, 0..1. */
  max?: number;
  invert?: boolean;
  /** Soft takeover for absolute controls; absent = on. */
  takeover?: boolean;
};

// Procedural metronome click timbres. Index order MUST match the C++
// `SoundPreset` enum (metronome_renderer.h) — append, never reorder.
export const METRONOME_SOUND_PRESETS = [
  "sine",
  "beep",
  "woodblock",
  "click",
  "rimshot",
  "cowbell",
  "clave",
  "clickTrack",
] as const;

export type MetronomeSoundPreset = (typeof METRONOME_SOUND_PRESETS)[number];

// Allowed subdivision divisors: 1 = off, 2 = eighths, 3 = triplets, 4 = sixteenths.
export const METRONOME_SUBDIVISIONS = [1, 2, 3, 4] as const;

const METRONOME_PITCH_RANGE = 24; // semitones, +/-

/** A display, identified by OS name plus geometry (see libretracks_video::settings). */
export type VideoDisplayId = {
  name: string;
  width: number;
  height: number;
  x: number;
  y: number;
};

export type VideoOutputMode = "fullscreen" | "window";
export type VideoIdleScreen = { kind: "black" } | { kind: "image"; path: string };
export type VideoStoppedScreen = "lastFrame" | "idle" | "black";
export type VideoHwDecMode = "auto" | "off";

/** Machine settings of the video output (not stored in the session). */
export type VideoOutputSettings = {
  enabled: boolean;
  display: VideoDisplayId | null;
  mode: VideoOutputMode;
  /** Fullscreen stays above every other window. Window mode never is. */
  fullscreenOnTop: boolean;
  fit: VideoFit;
  idle: VideoIdleScreen;
  whenStopped: VideoStoppedScreen;
  latencyOffsetMs: number;
  hwdec: VideoHwDecMode;
};

export const DEFAULT_VIDEO_OUTPUT_SETTINGS: VideoOutputSettings = {
  enabled: false,
  display: null,
  mode: "fullscreen",
  fullscreenOnTop: true,
  fit: "contain",
  idle: { kind: "black" },
  whenStopped: "lastFrame",
  latencyOffsetMs: 0,
  hwdec: "auto",
};

/** A monitor in the display picker, numbered like "Identify" labels it. */
export type VideoDisplayOption = VideoDisplayId & {
  isPrimary: boolean;
  number: number;
  hasApp: boolean;
};

export type VideoOutputState =
  | { state: "disabled" }
  /** On, but the session has no video: nothing is open. */
  | { state: "standby" }
  | { state: "unavailable"; detail: string }
  | { state: "noDisplay" }
  | { state: "ready" }
  | { state: "displayLost" }
  /** Phone or tablet: the system hid the output (locked by hand, app in the
   * background). Comes back by itself, resynced, on unlock. */
  | { state: "suspended" }
  | { state: "error"; detail: string };

export type VideoPlayerStatus = {
  file: string | null;
  timePos: number | null;
  paused: boolean;
  speed: number;
  loads: number;
  restarts: number;
  hwdec: string | null;
  frameDrops: number;
  lastError: string | null;
};

export type VideoOutputStatus = {
  state: VideoOutputState;
  visibleSlot: "a" | "b";
  players: [VideoPlayerStatus, VideoPlayerStatus];
  brightness: number;
  sharesAppDisplay: boolean;
  monitorName: string | null;
  opens: number;
  /** Mode and on/off in force; a double-click on the output or closing its
   * window changes them, and the backend saves them. */
  mode?: VideoOutputMode;
  enabled?: boolean;
  userChanges?: number;
  /** Two real players (jumps without a freeze). */
  dualPlayers?: boolean;
  /** Why there is only one player (a phone without a second decoder). */
  playersNote?: string | null;
};

/** Sync diagnostics of the video runtime (paso 07). */
export type VideoSyncStats = {
  errorP50Ms: number | null;
  errorP95Ms: number | null;
  forcedSeeks: number;
  swaps: number;
  frameDrops: number;
  hwdec: string | null;
  syncTicks: number;
};

/** Beat grid the calibration flash follows (view seconds). */
export type VideoCalibrationGrid = { interval: number; firstBeat: number };

/** Live control of the video output (paso 13). */
export type VideoLiveAction = "black" | "fadeBlack" | "idle" | "output";

export type VideoLiveState = {
  forcedBlack: boolean;
  forcedIdle: boolean;
  outputEnabled: boolean;
};

/** Videos an export would carry and their size in bytes (paso 12). */
export type VideoExportPayload = { count: number; bytes: number };

/** What placing a video with sound does with its audio (paso 11). */
export type VideoAudioOnImport = "ask" | "extract" | "skip";

/** `video:import-question` (plan video-mobile, paso 08): a phone asks
 * before writing videos from a package or copying picked ones. */
export type VideoImportQuestion = {
  requestId: number;
  source: "package" | "device";
  count: number;
  bytes: number;
  freeBytes: number | null;
  /** They fit with a 1 GB margin; when false "bring them" is disabled. */
  fits: boolean;
  defaultInclude: boolean;
};

/** `video:device-import-done`: the videos added from the phone. */
export type DeviceVideoImportDone = {
  result: { assets: VideoAssetSummary[]; skipped: SkippedImport[] } | null;
  error: string | null;
};

/** `video:audio-extract-progress`: 0–1 for one clip's extraction. */
export type VideoAudioExtractProgress = { clipId: string; fraction: number };

export type AppSettings = {
  /** Video output (display, fit, idle, latency). Absent in old settings. */
  videoOutput?: VideoOutputSettings;
  /** Remembered answer to "extract the video's audio?". Absent = ask. */
  videoAudioOnImport?: VideoAudioOnImport;
  selectedOutputDevice: string | null;
  selectedAudioBackend: AudioBackendKind | null;
  selectedOutputDeviceId: string | null;
  selectedOutputDeviceName: string | null;
  outputSampleRate: number | null;
  outputBufferSize: AudioBufferSizeRequest;
  outputChannelMapping: OutputChannelRequest;
  outputSampleFormat: AudioSampleFormat | null;
  /** Android only: open the output stream in AAudio low-latency mode. */
  lowLatencyOutput: boolean;
  /**
   * Reducir el trabajo de audio a un solo hilo.
   *
     * La UI lo presenta en positivo como «Procesamiento multinúcleo» dentro de
     * Audio. Se conserva este nombre negativo para migrar sin romper los ajustes
     * existentes: false activa la política automática; true fuerza un solo hilo.
   */
  audioSingleThreadRender: boolean;
  selectedMidiDevice: string | null;
  /** Port the timeline MIDI tracks send to. Separate from the input device. */
  selectedMidiOutputDevice: string | null;
  /** Port for the control surface's LEDs and motor faders (midi-controllers). */
  midiControllerOutput: string | null;
  /** Controller strips drive only the active song's tracks (midi-controllers). */
  midiStripsFollowSong: boolean;
  /** MIDI "jump to marker N" counts the sections of the song under the
   * playhead, as the number keys do, instead of the whole session's. */
  midiMarkerJumpsFollowSong: boolean;
  /** What a motorless fader does when it is not where its target is. */
  midiTakeoverMode: MidiTakeoverMode;
  suppressMissingMidiDeviceWarning: boolean;
  /** iOS RTP-MIDI network session. Off by default (asks for local network). */
  midiNetworkSession: boolean;
  /** Publish "LibreTracks In"/"LibreTracks Out" for other apps on the device. */
  midiVirtualPort: boolean;
  /** Android: BLE MIDI devices to reopen at startup (by address). */
  bluetoothMidiDevices: string[];
  /** Android: keep the MIDI input open in the background (default on). */
  keepMidiInBackground: boolean;
  enabledOutputChannels: number[];
  /** Outputs of the Master bus: "auto" (first enabled pair) or "ext:a-b". */
  masterOutput: string;
  /** Outputs of the Monitor bus: "auto" (next enabled pair) or "ext:a-b". */
  monitorOutput: string;
  locale: string | null;
  metronomeEnabled: boolean;
  metronomeVolume: number;
  metronomeOutput: string;
  metronomeAccentEnabled: boolean;
  /** Accent every main beat of 6/8, 9/8 and 12/8 (1 and 4 of a 6/8). */
  metronomeCompoundAccents: boolean;
  metronomeAccentPreset: number;
  metronomeBeatPreset: number;
  metronomeAccentPitch: number;
  metronomeBeatPitch: number;
  metronomeSubdivision: number;
  metronomeSubdivisionPreset: number;
  metronomeSubdivisionPitch: number;
  metronomeSubdivisionGain: number;
  voiceGuideEnabled: boolean;
  voiceGuideOutput: string;
  voiceGuideVolume: number;
  voiceGuideLeadBars: number;
  voiceGuideCountInEnabled: boolean;
  /** Default count-in layout; each song may override it. */
  voiceGuideCountStyle: VoiceGuideCountStyle;
  /** «Solo en saltos» (estilo AbleSet): al tocar en orden suena la guía de la
   * secuencia; al saltar, la voz anuncia el destino y la guía de la secuencia
   * se silencia hasta el salto. */
  voiceGuideJumpsOnly: boolean;
  voiceGuideLanguage: string;
  /** The guide language the app picked by itself, to match the interface. While
   * it equals `voiceGuideLanguage` nobody has chosen another one. Null or
   * missing in settings from before this field: it starts following only if it
   * already matches the interface; another language is kept. */
  voiceGuideLanguageAuto?: string | null;
  padEnabled: boolean;
  /** Installed pad folder id currently selected ("" = none). */
  padId: string;
  /** Selected key, 0..11 (C..B). */
  padKey: number;
  padVolume: number;
  padOutput: string;
  /** Soft-entrance duration in seconds when the pad is enabled (0 = instant). */
  padFadeInSeconds: number;
  /** Soft-exit duration in seconds on disable (0 = instant). */
  padFadeOutSeconds: number;
  /** Seconds the old and new pad overlap on a key/pack change (0 = fast swap). */
  padCrossfadeSeconds: number;
  /** Fundido entre canciones que propone el asistente de medley, en segundos (0 = ninguno). */
  defaultCrossfadeSeconds: number;
  /** Crossfade reducido para gama baja: `auto` (activo en móvil), `on` u `off`. */
  crossfadeShortMode: "auto" | "on" | "off";
  /**
   * When true the pad's key follows the song's tonic (the region under the
   * playhead) and its transpose, instead of the manual key selection.
   */
  padFollowSongKey: boolean;
  /**
   * When true the pad follows the transport: it fades out (using
   * padFadeOutSeconds) when playback stops/pauses and returns on play, without
   * clearing padEnabled — the switch stays on. Default false: the pad otherwise
   * keeps sounding between songs, which is the point of an ambient pad.
   */
  padStopWithTransport: boolean;
  /** Loops de batería: `follow` sigue el click de la canción, `free` su BPM. */
  loopClockMode: LoopClockMode;
  /** BPM del modo libre fijada por tap; 0 = la del patrón. */
  loopFreeBpm: number;
  loopQuantize: LoopQuantize;
  /** El loop arranca con el play de la canción y para con su stop. */
  loopFollowTransport: boolean;
  loopOutput: string;
  loopVolume: number;
  oneShotOutput: string;
  oneShotVolume: number;
  /** Patrón de la biblioteca elegido en el panel Ritmo ("" = ninguno). */
  activeLoopPatternId: string;
  /** Banco de one shots visible, 0..3 (A-D). */
  activeOneShotBank: number;
  globalJumpMode: "immediate" | "after_bars" | "next_marker" | "next_section" | "next_cue";
  globalJumpBars: number;
  songJumpTrigger: "immediate" | "region_end" | "after_bars" | "next_marker" | "next_section" | "next_cue";
  songJumpBars: number;
  songTransitionMode: "instant" | "fade_out";
  /** Length of the «Fade out y parar» live action, in seconds (0.1–30). */
  fadeOutStopSeconds: number;
  /** Pause at the current position when the fade finishes, rather than stop. */
  fadeOutPause: boolean;
  /** Sidebar library: browse folders of the disk ("folders", default) or the
   * session's imported assets with virtual folders ("classic", as before). */
  libraryMode: "folders" | "classic";
  /** Disk folders added to the folder library. Global, not per session. */
  libraryPlaces: string[];
  vampMode: "section" | "section_marker" | "cue" | "bars";
  vampBars: number;
  /**
   * When true the transport pauses by itself at the end of each song (region)
   * instead of rolling straight into the next one. Off by default. A song jump
   * queued for that boundary still happens.
   */
  pauseAtSongEnd: boolean;
  /**
   * "Vamp between songs": at the end of each song the transport waits as with
   * `pauseAtSongEnd`, but the click keeps going at that song's tempo and the
   * pad keeps sounding until Play starts the next song. Off by default.
   */
  vampBetweenSongs: boolean;
  /**
   * Where the track and folder meters measure. `postFader` (default, as in
   * Ableton): after the track's own pan, volume, mute and solo; parent folder
   * faders show on the folder meter, not on the track's. `postPan`: after the
   * pan, before the volume. `preFader`: the raw track input. Global; the
   * master meter is not affected.
   */
  trackMeterMode: TrackMeterMode;
  timelineNavigationScheme: "ableton" | "libretracks";
  timelinePlayheadFollowMode: "ahead" | "center";
  /**
   * When true (default) importing a song package whose track name and kind
   * already exist in the session appends its clips onto that existing track,
   * keeping one lane per instrument across every song. When false each imported
   * song brings its own tracks, even if two songs both name a track "Batería".
   *
   * Superseded by {@link AppSettings.songTrackLayout}; the backend keeps it in
   * step on save for older versions. Read the layout, not this.
   */
  importMergeMatchingTracks: boolean;
  /**
   * Where each song's tracks go when a song is imported or laid out from a
   * template: one lane per instrument shared by every song, a folder per
   * song, or per-song tracks at the root. Absent in settings files written
   * before it existed, where it is read from `importMergeMatchingTracks`.
   */
  songTrackLayout: SongTrackLayout;
  /**
   * The song template new songs are laid out from, and that organises the
   * stems dropped into a song: {@link BUILTIN_BAND_TEMPLATE} or the path of a
   * `.lttemplate`. `null` = none, and songs and drops behave as they always did.
   */
  defaultSongTemplate: string | null;
  /**
   * When true (default) a track created without an explicit colour gets one
   * from the timeline palette, cycling through it so two tracks made in a row
   * never share a colour. Off, new tracks keep the historical single grey.
   * Either way the colour is written into the track like any manual one, so
   * turning the switch off later repaints nothing.
   */
  autoColorNewTracks: boolean;
  /**
   * «Cambio de tono preparado» (equipos de gama baja): el tono/tempo con warp
   * se prepara en segundo plano y suena sin Bungee en directo; mientras tanto
   * sigue sonando el anterior. `false` = tono al instante, como siempre.
   */
  prerenderedPitch: boolean;
  /**
   * Mientras el audio preparado no está listo, el clip suena con Bungee en
   * directo (tono y saltos al instante, algo más de CPU unos segundos). Sin
   * esto sigue sonando el tono anterior hasta que esté.
   */
  prerenderedPitchBridge: boolean;
  /**
   * Android only: absolute path of the app-specific external directory new
   * sessions are created in, as `getExternalFilesDirs` reports it. `null` = the
   * primary volume, which is what every install had before this existed.
   */
  sessionStorageVolume: string | null;
  /**
   * Android only: reference the user's original audio instead of copying it
   * into the session. On by default — desktop and iOS have always referenced,
   * and a copy per import is what filled the tester's phone. Off goes back to
   * copying, which suits someone who deletes the originals afterwards.
   * Existing sessions are untouched either way.
   */
  referenceImportedAudio: boolean;
  /**
   * When true (default) the loaded session is saved on its own every
   * `autoSaveIntervalMinutes`, so an unexpected crash or power cut loses at most
   * one interval of work. The timer only fires when the project actually changed
   * since the last save (tracked by `projectRevision`), so an idle session never
   * touches the disk.
   */
  autoSaveEnabled: boolean;
  /** Minutes between autosaves. Clamped to AUTO_SAVE_INTERVAL_RANGE. */
  autoSaveIntervalMinutes: number;
  midiMappings: Record<string, MidiBinding>;
};

/**
 * Bounds for `autoSaveIntervalMinutes`. The floor keeps a large session from
 * saving so often that the writes are noticeable; the ceiling keeps "autosave
 * on" from meaning "an hour of lost work".
 */
export const AUTO_SAVE_INTERVAL_RANGE = { min: 1, max: 60 } as const;

/**
 * Intervals offered in the Settings dropdown. A fixed list (rather than free
 * numeric entry) keeps the field consistent with the other selects on the tab
 * and stops anyone typing a value that only produces disk churn. Every entry
 * must sit inside AUTO_SAVE_INTERVAL_RANGE — asserted in the tests.
 */
export const AUTO_SAVE_INTERVAL_PRESETS: readonly number[] = [
  1, 2, 5, 10, 15, 30, 60,
];

export const DEFAULT_APP_SETTINGS: AppSettings = {
  selectedOutputDevice: null,
  selectedAudioBackend: null,
  selectedOutputDeviceId: null,
  selectedOutputDeviceName: null,
  outputSampleRate: null,
  outputBufferSize: "default",
  outputChannelMapping: { channels: [0, 1] },
  outputSampleFormat: null,
  lowLatencyOutput: false,
  audioSingleThreadRender: false,
  selectedMidiDevice: null,
  selectedMidiOutputDevice: null,
  midiControllerOutput: null,
  midiStripsFollowSong: true,
  midiMarkerJumpsFollowSong: false,
  midiTakeoverMode: "valueScaling",
  suppressMissingMidiDeviceWarning: false,
  midiNetworkSession: false,
  midiVirtualPort: false,
  bluetoothMidiDevices: [],
  keepMidiInBackground: true,
  enabledOutputChannels: [0, 1],
  masterOutput: "auto",
  monitorOutput: "auto",
  locale: null,
  metronomeEnabled: false,
  // Linear gain (~+6 dB), matching `default_metronome_volume` in
  // apps/desktop/src-tauri/src/infra/settings.rs. This is the level the click
  // has always played at: the old model saved 0.8 and applied a fixed 2.5x
  // boost before the engine.
  metronomeVolume: 2.0,
  metronomeOutput: "master",
  metronomeAccentEnabled: true,
  metronomeCompoundAccents: false,
  metronomeAccentPreset: 0,
  metronomeBeatPreset: 0,
  metronomeAccentPitch: 0,
  metronomeBeatPitch: 0,
  metronomeSubdivision: 1,
  metronomeSubdivisionPreset: 0,
  metronomeSubdivisionPitch: 0,
  metronomeSubdivisionGain: 0.5,
  voiceGuideEnabled: false,
  voiceGuideOutput: "monitor",
  voiceGuideVolume: 1.0,
  voiceGuideLeadBars: 1,
  voiceGuideCountInEnabled: true,
  voiceGuideCountStyle: "full",
  voiceGuideJumpsOnly: false,
  voiceGuideLanguage: "es",
  voiceGuideLanguageAuto: null,
  padEnabled: false,
  padId: "",
  padKey: 0,
  padVolume: 1.0,
  padOutput: "master",
  padFadeInSeconds: 0,
  defaultCrossfadeSeconds: 0,
  crossfadeShortMode: "auto",
  padFadeOutSeconds: 0,
  padCrossfadeSeconds: 2,
  padFollowSongKey: false,
  padStopWithTransport: false,
  loopClockMode: "follow",
  loopFreeBpm: 0,
  loopQuantize: "bar",
  loopFollowTransport: true,
  loopOutput: "master",
  loopVolume: 1,
  oneShotOutput: "master",
  oneShotVolume: 1,
  activeLoopPatternId: "",
  activeOneShotBank: 0,
  globalJumpMode: "immediate",
  globalJumpBars: 4,
  songJumpTrigger: "immediate",
  songJumpBars: 4,
  songTransitionMode: "instant",
  fadeOutStopSeconds: 5,
  fadeOutPause: true,
  libraryMode: "folders",
  libraryPlaces: [],
  vampMode: "section",
  vampBars: 4,
  pauseAtSongEnd: false,
  vampBetweenSongs: false,
  trackMeterMode: "postFader",
  timelineNavigationScheme: "ableton",
  timelinePlayheadFollowMode: "ahead",
  importMergeMatchingTracks: true,
  songTrackLayout: "shared",
  defaultSongTemplate: null,
  autoColorNewTracks: true,
  prerenderedPitch: false,
  prerenderedPitchBridge: true,
  sessionStorageVolume: null,
  referenceImportedAudio: true,
  autoSaveEnabled: true,
  autoSaveIntervalMinutes: 5,
  midiMappings: {},
};

function normalizeJumpBars(value: number, fallback: number) {
  return Number.isFinite(value) ? Math.max(1, Math.floor(value)) : fallback;
}

function normalizeMidiBinding(binding: MidiBinding): MidiBinding {
  const normalized: MidiBinding = {
    status: Math.max(0, Math.min(255, Math.floor(binding.status) || 0)),
    data1: Math.max(0, Math.min(255, Math.floor(binding.data1) || 0)),
    isCc: Boolean(binding.isCc),
  };
  // Optional behaviour fields survive only when set to something other than
  // the default, so an untouched binding round-trips as the old 3 fields.
  if (binding.mode && MIDI_CONTROL_MODES.includes(binding.mode)) {
    normalized.mode = binding.mode;
  }
  const unit = (value: unknown) =>
    typeof value === "number" && Number.isFinite(value)
      ? Math.max(0, Math.min(1, value))
      : null;
  const min = unit(binding.min);
  if (min !== null && min !== 0) {
    normalized.min = min;
  }
  const max = unit(binding.max);
  if (max !== null && max !== 1) {
    normalized.max = max;
  }
  if (binding.invert === true) {
    normalized.invert = true;
  }
  if (binding.takeover === false || binding.takeover === true) {
    normalized.takeover = binding.takeover;
  }
  return normalized;
}

/** The built-in song template's reference (the backend's `builtin:band`). */
export const BUILTIN_BAND_TEMPLATE = "builtin:band";

/** An explicit "no template" for one new song, even with a default set. */
export const NO_SONG_TEMPLATE = "none";

/** Where each song's tracks go; see {@link AppSettings.songTrackLayout}. */
export type SongTrackLayout = "shared" | "songFolder" | "separate";

export const SONG_TRACK_LAYOUTS: readonly SongTrackLayout[] = [
  "shared",
  "songFolder",
  "separate",
] as const;

export function isSongTrackLayout(value: unknown): value is SongTrackLayout {
  return SONG_TRACK_LAYOUTS.includes(value as SongTrackLayout);
}

/**
 * A saved language as a canonical BCP 47 tag (`pt-br` -> `pt-BR`), or null.
 * Any well-formed tag is kept: which languages exist is decided by the
 * locale files each app bundles, not here (it used to allow only en/es and
 * silently dropped pt-BR).
 */
function canonicalLocale(value: string | null | undefined): string | null {
  const trimmed = value?.trim().replace(/_/g, "-");
  if (!trimmed) return null;
  try {
    return Intl.getCanonicalLocales(trimmed)[0] ?? null;
  } catch {
    return null;
  }
}

/** A bus output is a stereo pair of physical channels, or automatic. */
function normalizeBusOutput(value: unknown): string {
  const match = typeof value === "string" ? /^ext:(\d{1,2})-(\d{1,2})$/.exec(value) : null;
  if (!match) return "auto";
  const left = Number(match[1]);
  const right = Number(match[2]);
  return left !== right && left < 64 && right < 64 ? `ext:${left}-${right}` : "auto";
}

export function normalizeAppSettings(settings: AppSettings): AppSettings {
  const selectedOutputDevice = settings.selectedOutputDevice?.trim() || null;
  const selectedAudioBackend = normalizeAudioBackendKind(
    settings.selectedAudioBackend,
  );
  const selectedOutputDeviceId =
    settings.selectedOutputDeviceId?.trim() || null;
  const selectedOutputDeviceName =
    settings.selectedOutputDeviceName?.trim() || selectedOutputDevice || null;
  const outputSampleRate =
    Number.isFinite(settings.outputSampleRate) &&
    Number(settings.outputSampleRate) > 0
      ? Math.floor(Number(settings.outputSampleRate))
      : null;
  const outputBufferSize = normalizeAudioBufferSizeRequest(
    settings.outputBufferSize,
  );
  const outputSampleFormat = normalizeAudioSampleFormat(
    settings.outputSampleFormat,
  );
  const selectedMidiDevice = settings.selectedMidiDevice?.trim() || null;
  const selectedMidiOutputDevice =
    settings.selectedMidiOutputDevice?.trim() || null;
  const midiControllerOutput = settings.midiControllerOutput?.trim() || null;
  const locale = canonicalLocale(settings.locale);
  // Aux faders (click / voice guide) run an Ableton-style dB scale up to
  // +20 dB, i.e. a linear gain of ~10. Clamp to that headroom, not to unity.
  const metronomeVolume = Number.isFinite(settings.metronomeVolume)
    ? Math.min(AUX_MAX_GAIN, Math.max(0, settings.metronomeVolume))
    : DEFAULT_APP_SETTINGS.metronomeVolume;
  const normalizePreset = (value: number, fallback: number) => {
    const index = Math.floor(value);
    return Number.isFinite(index) &&
      index >= 0 &&
      index < METRONOME_SOUND_PRESETS.length
      ? index
      : fallback;
  };
  const normalizePitch = (value: number, fallback: number) =>
    Number.isFinite(value)
      ? Math.max(-METRONOME_PITCH_RANGE, Math.min(METRONOME_PITCH_RANGE, value))
      : fallback;
  const metronomeAccentPreset = normalizePreset(
    settings.metronomeAccentPreset,
    DEFAULT_APP_SETTINGS.metronomeAccentPreset,
  );
  const metronomeBeatPreset = normalizePreset(
    settings.metronomeBeatPreset,
    DEFAULT_APP_SETTINGS.metronomeBeatPreset,
  );
  const metronomeSubdivisionPreset = normalizePreset(
    settings.metronomeSubdivisionPreset,
    DEFAULT_APP_SETTINGS.metronomeSubdivisionPreset,
  );
  const metronomeAccentPitch = normalizePitch(
    settings.metronomeAccentPitch,
    DEFAULT_APP_SETTINGS.metronomeAccentPitch,
  );
  const metronomeBeatPitch = normalizePitch(
    settings.metronomeBeatPitch,
    DEFAULT_APP_SETTINGS.metronomeBeatPitch,
  );
  const metronomeSubdivisionPitch = normalizePitch(
    settings.metronomeSubdivisionPitch,
    DEFAULT_APP_SETTINGS.metronomeSubdivisionPitch,
  );
  const metronomeSubdivision = (
    METRONOME_SUBDIVISIONS as readonly number[]
  ).includes(Math.floor(settings.metronomeSubdivision))
    ? Math.floor(settings.metronomeSubdivision)
    : DEFAULT_APP_SETTINGS.metronomeSubdivision;
  const metronomeSubdivisionGain = Number.isFinite(
    settings.metronomeSubdivisionGain,
  )
    ? Math.min(AUX_MAX_GAIN, Math.max(0, settings.metronomeSubdivisionGain))
    : DEFAULT_APP_SETTINGS.metronomeSubdivisionGain;
  const enabledOutputChannels = Array.from(
    new Set(
      (
        settings.enabledOutputChannels ??
        DEFAULT_APP_SETTINGS.enabledOutputChannels
      )
        .map((channel) => Math.floor(channel))
        .filter(
          (channel) => Number.isFinite(channel) && channel >= 0 && channel < 64,
        ),
    ),
  ).sort((left, right) => left - right);
  const metronomeOutput =
    settings.metronomeOutput?.trim().toLowerCase() ||
    DEFAULT_APP_SETTINGS.metronomeOutput;
  const voiceGuideOutput =
    settings.voiceGuideOutput?.trim().toLowerCase() ||
    DEFAULT_APP_SETTINGS.voiceGuideOutput;
  const padOutput =
    settings.padOutput?.trim().toLowerCase() || DEFAULT_APP_SETTINGS.padOutput;
  const globalJumpMode =
    settings.globalJumpMode === "after_bars" ||
    settings.globalJumpMode === "next_section" ||
    settings.globalJumpMode === "next_cue" ||
    settings.globalJumpMode === "next_marker"
      ? settings.globalJumpMode
      : DEFAULT_APP_SETTINGS.globalJumpMode;
  const songJumpTrigger =
    settings.songJumpTrigger === "after_bars" ||
    settings.songJumpTrigger === "region_end" ||
    settings.songJumpTrigger === "next_section" ||
    settings.songJumpTrigger === "next_cue" ||
    settings.songJumpTrigger === "next_marker"
      ? settings.songJumpTrigger
      : DEFAULT_APP_SETTINGS.songJumpTrigger;
  const songTransitionMode =
    settings.songTransitionMode === "fade_out"
      ? settings.songTransitionMode
      : DEFAULT_APP_SETTINGS.songTransitionMode;
  const vampMode =
    settings.vampMode === "bars" ||
    settings.vampMode === "section_marker" ||
    settings.vampMode === "cue"
      ? settings.vampMode
      : DEFAULT_APP_SETTINGS.vampMode;
  const timelineNavigationScheme =
    settings.timelineNavigationScheme === "libretracks"
      ? settings.timelineNavigationScheme
      : DEFAULT_APP_SETTINGS.timelineNavigationScheme;
  const timelinePlayheadFollowMode =
    settings.timelinePlayheadFollowMode === "center"
      ? settings.timelinePlayheadFollowMode
      : DEFAULT_APP_SETTINGS.timelinePlayheadFollowMode;
  const midiMappings = Object.fromEntries(
    Object.entries(settings.midiMappings ?? {}).map(([key, binding]) => [
      key,
      normalizeMidiBinding(binding),
    ]),
  );

  return {
    selectedOutputDevice,
    selectedAudioBackend,
    selectedOutputDeviceId,
    selectedOutputDeviceName,
    outputSampleRate,
    outputBufferSize,
    outputChannelMapping: {
      channels: enabledOutputChannels.length
        ? enabledOutputChannels
        : DEFAULT_APP_SETTINGS.enabledOutputChannels,
    },
    outputSampleFormat,
    lowLatencyOutput: Boolean(settings.lowLatencyOutput),
    audioSingleThreadRender: Boolean(settings.audioSingleThreadRender),
    selectedMidiDevice,
    selectedMidiOutputDevice,
    midiControllerOutput,
    midiStripsFollowSong: settings.midiStripsFollowSong !== false,
    midiMarkerJumpsFollowSong: Boolean(settings.midiMarkerJumpsFollowSong),
    midiTakeoverMode: (MIDI_TAKEOVER_MODES as readonly string[]).includes(
      settings.midiTakeoverMode as string,
    )
      ? (settings.midiTakeoverMode as MidiTakeoverMode)
      : "valueScaling",
    suppressMissingMidiDeviceWarning: Boolean(
      settings.suppressMissingMidiDeviceWarning,
    ),
    midiNetworkSession: Boolean(settings.midiNetworkSession),
    midiVirtualPort: Boolean(settings.midiVirtualPort),
    bluetoothMidiDevices: Array.isArray(settings.bluetoothMidiDevices)
      ? settings.bluetoothMidiDevices.filter(
          (address): address is string => typeof address === "string",
        )
      : [],
    keepMidiInBackground: settings.keepMidiInBackground !== false,
    enabledOutputChannels: enabledOutputChannels.length
      ? enabledOutputChannels
      : DEFAULT_APP_SETTINGS.enabledOutputChannels,
    masterOutput: normalizeBusOutput(settings.masterOutput),
    monitorOutput: normalizeBusOutput(settings.monitorOutput),
    locale,
    metronomeEnabled: Boolean(settings.metronomeEnabled),
    metronomeVolume,
    metronomeOutput,
    metronomeAccentEnabled: settings.metronomeAccentEnabled ?? true,
    metronomeCompoundAccents: settings.metronomeCompoundAccents ?? false,
    metronomeAccentPreset,
    metronomeBeatPreset,
    metronomeAccentPitch,
    metronomeBeatPitch,
    metronomeSubdivision,
    metronomeSubdivisionPreset,
    metronomeSubdivisionPitch,
    metronomeSubdivisionGain,
    voiceGuideEnabled: Boolean(settings.voiceGuideEnabled),
    voiceGuideOutput,
    voiceGuideVolume: Number.isFinite(settings.voiceGuideVolume)
      ? Math.min(AUX_MAX_GAIN, Math.max(0, settings.voiceGuideVolume))
      : DEFAULT_APP_SETTINGS.voiceGuideVolume,
    voiceGuideLeadBars: Number.isFinite(settings.voiceGuideLeadBars)
      ? Math.min(4, Math.max(1, Math.round(settings.voiceGuideLeadBars)))
      : DEFAULT_APP_SETTINGS.voiceGuideLeadBars,
    voiceGuideCountInEnabled: settings.voiceGuideCountInEnabled ?? true,
    // Settings saved before the count styles existed (or by a newer version
    // with a style this one does not know) count "1 2 3 4" as always.
    voiceGuideCountStyle: isVoiceGuideCountStyle(settings.voiceGuideCountStyle)
      ? settings.voiceGuideCountStyle
      : DEFAULT_APP_SETTINGS.voiceGuideCountStyle,
    voiceGuideJumpsOnly: Boolean(settings.voiceGuideJumpsOnly),
    voiceGuideLanguage:
      settings.voiceGuideLanguage ?? DEFAULT_APP_SETTINGS.voiceGuideLanguage,
    voiceGuideLanguageAuto: settings.voiceGuideLanguageAuto ?? null,
    padEnabled: Boolean(settings.padEnabled),
    padId: typeof settings.padId === "string" ? settings.padId : "",
    padKey: Number.isFinite(settings.padKey)
      ? Math.min(11, Math.max(0, Math.round(settings.padKey)))
      : DEFAULT_APP_SETTINGS.padKey,
    padVolume: Number.isFinite(settings.padVolume)
      ? Math.min(AUX_MAX_GAIN, Math.max(0, settings.padVolume))
      : DEFAULT_APP_SETTINGS.padVolume,
    padOutput,
    crossfadeShortMode:
      settings.crossfadeShortMode === "on" || settings.crossfadeShortMode === "off"
        ? settings.crossfadeShortMode
        : "auto",
    defaultCrossfadeSeconds: Number.isFinite(settings.defaultCrossfadeSeconds)
      ? Math.min(30, Math.max(0, settings.defaultCrossfadeSeconds))
      : DEFAULT_APP_SETTINGS.defaultCrossfadeSeconds,
    padFadeInSeconds: Number.isFinite(settings.padFadeInSeconds)
      ? Math.min(30, Math.max(0, settings.padFadeInSeconds))
      : DEFAULT_APP_SETTINGS.padFadeInSeconds,
    padFadeOutSeconds: Number.isFinite(settings.padFadeOutSeconds)
      ? Math.min(30, Math.max(0, settings.padFadeOutSeconds))
      : DEFAULT_APP_SETTINGS.padFadeOutSeconds,
    padCrossfadeSeconds: Number.isFinite(settings.padCrossfadeSeconds)
      ? Math.min(30, Math.max(0, settings.padCrossfadeSeconds))
      : DEFAULT_APP_SETTINGS.padCrossfadeSeconds,
    padFollowSongKey: Boolean(settings.padFollowSongKey),
    padStopWithTransport: Boolean(settings.padStopWithTransport),
    loopClockMode: settings.loopClockMode === "free" ? "free" : "follow",
    loopFreeBpm: Number.isFinite(settings.loopFreeBpm) && settings.loopFreeBpm > 0
      ? Math.min(300, Math.max(30, settings.loopFreeBpm))
      : 0,
    loopQuantize:
      settings.loopQuantize === "beat" || settings.loopQuantize === "immediate"
        ? settings.loopQuantize
        : "bar",
    loopFollowTransport: settings.loopFollowTransport !== false,
    loopOutput: typeof settings.loopOutput === "string" && settings.loopOutput ? settings.loopOutput : "master",
    loopVolume: Number.isFinite(settings.loopVolume)
      ? Math.min(AUX_MAX_GAIN, Math.max(0, settings.loopVolume))
      : DEFAULT_APP_SETTINGS.loopVolume,
    oneShotOutput:
      typeof settings.oneShotOutput === "string" && settings.oneShotOutput ? settings.oneShotOutput : "master",
    oneShotVolume: Number.isFinite(settings.oneShotVolume)
      ? Math.min(AUX_MAX_GAIN, Math.max(0, settings.oneShotVolume))
      : DEFAULT_APP_SETTINGS.oneShotVolume,
    activeLoopPatternId: typeof settings.activeLoopPatternId === "string" ? settings.activeLoopPatternId : "",
    activeOneShotBank: Number.isFinite(settings.activeOneShotBank)
      ? Math.min(3, Math.max(0, Math.round(settings.activeOneShotBank)))
      : 0,
    globalJumpMode,
    globalJumpBars: normalizeJumpBars(
      settings.globalJumpBars,
      DEFAULT_APP_SETTINGS.globalJumpBars,
    ),
    songJumpTrigger,
    songJumpBars: normalizeJumpBars(
      settings.songJumpBars,
      DEFAULT_APP_SETTINGS.songJumpBars,
    ),
    songTransitionMode,
    fadeOutStopSeconds: Number.isFinite(settings.fadeOutStopSeconds)
      ? Math.min(30, Math.max(0.1, settings.fadeOutStopSeconds))
      : DEFAULT_APP_SETTINGS.fadeOutStopSeconds,
    fadeOutPause: settings.fadeOutPause !== false,
    libraryMode: settings.libraryMode === "classic" ? "classic" : "folders",
    libraryPlaces: Array.isArray(settings.libraryPlaces)
      ? settings.libraryPlaces.filter(
          (place): place is string => typeof place === "string" && place.length > 0,
        )
      : [],
    vampMode,
    vampBars: normalizeJumpBars(
      settings.vampBars,
      DEFAULT_APP_SETTINGS.vampBars,
    ),
    pauseAtSongEnd: Boolean(settings.pauseAtSongEnd),
    vampBetweenSongs: Boolean(settings.vampBetweenSongs),
    // Absent in settings written before the meter point was configurable, or
    // unknown: post-fader, matching the engine and the Rust default.
    trackMeterMode: isTrackMeterMode(settings.trackMeterMode)
      ? settings.trackMeterMode
      : DEFAULT_APP_SETTINGS.trackMeterMode,
    timelineNavigationScheme,
    timelinePlayheadFollowMode,
    // Defaults to true when absent (older settings files) so existing users
    // keep the historical merge-on-import behaviour.
    importMergeMatchingTracks: settings.importMergeMatchingTracks ?? true,
    // Until the user picks a layout it is whatever the old merge switch said.
    // An unknown value (a newer version's) reads the same way, as in Rust.
    songTrackLayout: isSongTrackLayout(settings.songTrackLayout)
      ? settings.songTrackLayout
      : (settings.importMergeMatchingTracks ?? true)
        ? "shared"
        : "separate",
    defaultSongTemplate: settings.defaultSongTemplate?.trim() || null,
    // Absent in settings files written before automatic track colours shipped:
    // default to on, matching DEFAULT_APP_SETTINGS and the Rust side.
    autoColorNewTracks: settings.autoColorNewTracks ?? true,
    prerenderedPitch: settings.prerenderedPitch ?? false,
    prerenderedPitchBridge: settings.prerenderedPitchBridge ?? true,
    sessionStorageVolume: settings.sessionStorageVolume ?? null,
    referenceImportedAudio: settings.referenceImportedAudio ?? true,
    // Absent in settings files written before autosave shipped: default to on,
    // matching DEFAULT_APP_SETTINGS.
    autoSaveEnabled: settings.autoSaveEnabled ?? true,
    autoSaveIntervalMinutes: normalizeAutoSaveIntervalMinutes(
      settings.autoSaveIntervalMinutes,
    ),
    midiMappings,
    // Machine video settings are owned by the video commands; pass them
    // through untouched. Dropping them here meant any later settings save
    // (audio, metronome, language...) wrote the output back as "off, no
    // display" and the setup notice came back on every session with video.
    ...(settings.videoOutput ? { videoOutput: settings.videoOutput } : {}),
    ...(settings.videoAudioOnImport
      ? { videoAudioOnImport: settings.videoAudioOnImport }
      : {}),
  };
}

/**
 * Clamp the autosave period into AUTO_SAVE_INTERVAL_RANGE, falling back to the
 * default for NaN/absent values. Guards against a hand-edited settings.json
 * asking for a 0-minute interval, which would autosave on every tick.
 */
export function normalizeAutoSaveIntervalMinutes(value: number | undefined) {
  if (!Number.isFinite(value)) {
    return DEFAULT_APP_SETTINGS.autoSaveIntervalMinutes;
  }
  return Math.min(
    AUTO_SAVE_INTERVAL_RANGE.max,
    Math.max(AUTO_SAVE_INTERVAL_RANGE.min, Math.round(value as number)),
  );
}

export type AudioOutputDevices = {
  devices: string[];
  defaultDevice?: string | null;
  channelCounts?: Record<string, number>;
  backends?: AudioBackendKind[];
  deviceDescriptors?: AudioDeviceDescriptor[];
};

/** An ASIO driver hidden from the device list because loading it crashed the
 * probe process (Windows). Kept in audio-driver-blocklist.json. */
export type BlockedAudioDriver = {
  backend: string;
  deviceName: string;
  reason: string;
  /** Unix milliseconds. */
  blockedAt: number;
  appVersion: string;
};

export type PitchPrepareStatus = "idle" | "preparing" | "failed" | string;

export type PitchPrepareSummary = {
  pitchPrepareActive: boolean;
  pitchPreparePending: boolean;
  pitchPrepareProgress: number;
  pitchProxyBlocksReady: number;
  pitchProxyBlocksMissing: number;
  pitchProxyBlocksPending: number;
  pitchJobsPending: number;
  pitchJobsRunning: number;
  pitchJobsCompleted: number;
  pitchJobsFailed: number;
  pitchPrepareStatus: PitchPrepareStatus;
  pitchPrepareMessage: string;
  activePitchRenderPath: string;
  lastPitchPrepareReason: string;
  lastPitchProxyError: string;
  lastMissingProxyKey: string;
  lastMissingProxyBlockIndex: number;
};

/** Aggregate readiness of the engine's audio sources (decode + PCM cache).
 * Drives the global "Preparing audio…" indicator. `sourcesProgressPercent` is
 * real (averaged from each source's live progress), never indeterminate. */
export type SourceReadinessSummary = {
  sourcesReady: boolean;
  sourcesTotal: number;
  sourcesReadyCount: number;
  sourcesLoadingCount: number;
  sourcesFailedCount: number;
  sourcesProgressPercent: number;
  cacheRamUsedMb: number;
  cacheDiskUsedMb: number;
};

export type AudioBackendKind =
  | "asio"
  | "wasapi"
  | "core_audio"
  | "alsa"
  | "jack"
  | "direct_sound"
  | "mme"
  // Android (Oboe -> AAudio). The Settings UI hides the backend selector on
  // Android, but device descriptors still carry the backend.
  | "oboe"
  | "unknown";

export type AudioSampleFormat = "f32" | "i16" | "u16" | "unknown";

export type AudioBufferSizeRequest = "default" | { fixed: number };

export type OutputChannelRequest = {
  channels: number[];
};

export type AudioDeviceDescriptor = {
  backend: AudioBackendKind;
  backendId: string;
  stableId: string;
  name: string;
  displayName: string;
  isDefault: boolean;
  maxOutputChannels: number;
  defaultSampleRate?: number | null;
  supportedSampleRates: number[];
  supportedBufferSizes: number[];
  supportedSampleFormats: AudioSampleFormat[];
};

function normalizeAudioBackendKind(value: unknown): AudioBackendKind | null {
  return typeof value === "string" &&
    [
      "asio",
      "wasapi",
      "core_audio",
      "alsa",
      "jack",
      "direct_sound",
      "mme",
      "oboe",
      "unknown",
    ].includes(value)
    ? (value as AudioBackendKind)
    : null;
}

function normalizeAudioSampleFormat(value: unknown): AudioSampleFormat | null {
  return typeof value === "string" && ["f32", "i16", "u16"].includes(value)
    ? (value as AudioSampleFormat)
    : null;
}

function normalizeAudioBufferSizeRequest(
  value: unknown,
): AudioBufferSizeRequest {
  if (value && typeof value === "object" && "fixed" in value) {
    const fixed = Number((value as { fixed?: unknown }).fixed);
    return Number.isFinite(fixed) && fixed > 0
      ? { fixed: Math.floor(fixed) }
      : "default";
  }
  return "default";
}

export type MidiRawMessage = {
  status: number;
  data1: number;
  data2: number;
};

export type RemoteServerInfo = {
  bindIp: string;
  localIp: string;
  hostname: string;
  localHostnameOrigin?: string | null;
  port: number;
  /** On the most likely network: the first of `addresses`. */
  origin: string;
  /** Every network it can be reached through; empty without a network. */
  addresses: { network: string; origin: string }[];
  wsUrl: string;
};

export type LibraryImportProgressEvent = {
  percent: number;
  message: string;
};

export type SessionExportProgressEvent = {
  percent: number;
  message: string;
  /** True on the terminal event (success or failure). */
  done: boolean;
  /** Set when the export failed. */
  error: string | null;
};

export type LibraryImportCompleteEvent = {
  assets: LibraryAssetSummary[] | null;
  /** Files that could not be read. Not an `error`: the rest did import. */
  skipped?: SkippedImport[];
  error: string | null;
};

export type ProjectLoadProgressEvent = {
  percent: number;
  message: string;
  sourcesReady: number;
  sourcesTotal: number;
  ramCacheMb: number;
  diskCacheMb: number;
  emittedAtUnixMs?: number;
};

// ── Ambient pads ─────────────────────────────────────────────────────────────

/** A pad offered by the catalog, plus its local install state. */
export type PadCatalogEntry = {
  id: string;
  name: string;
  description: string;
  sizeBytes: number;
  downloadUrl: string;
  /** True when all 12 keys are present on disk. */
  installed: boolean;
  /** Number of the 12 keys present (partial-install hint). */
  keysPresent: number;
  /** Per-key presence, indexed 0..11 (C..B). Lets the UI disable the exact
   * tonalities a pad is missing (chiefly for user-created pads). */
  keysPresentMask: boolean[];
  /** True when created locally by the user (editable in the pad manager). */
  isUser: boolean;
};

/** One half (texts or voice) of a downloadable language. */
export type LanguagePackKind = "texts" | "voice";

export type LanguagePackState = {
  available: boolean;
  installed: boolean;
  /** Installed, and a newer revision is published. */
  outdated: boolean;
  sizeBytes: number;
};

export type LanguageCatalogEntry = {
  code: string;
  /** Translated share of the app's texts, 0..100. */
  progress: number;
  texts: LanguagePackState;
  voice: LanguagePackState;
};

export type LanguagesCatalog = {
  languages: LanguageCatalogEntry[];
  /** The published list could not be read: only what is installed is here. */
  offline: boolean;
};

/** A downloaded language's texts, as published in `libretracks-languages`. */
export type LanguageTextPack = {
  code: string;
  revision?: string;
  app: Record<string, unknown>;
  remote?: Record<string, unknown>;
  eq?: Record<string, unknown>;
};

export type InstalledLanguages = {
  texts: LanguageTextPack[];
  /** Codes with voice-guide recordings on this device. */
  voices: string[];
};

export type LanguageDownloadProgressEvent = {
  code: string;
  kind: LanguagePackKind;
  percent: number;
};

export type PadsCatalog = {
  pads: PadCatalogEntry[];
  /** Installed ids no longer in the manifest (still usable/removable). */
  orphanInstalled: string[];
  /** True when the manifest couldn't be fetched (offline). */
  offline: boolean;
};

/** Progress of a single pad download/unzip/install, shaped like the
 * project-load progress so the same "preparing audio"-style indicator can
 * render it. */
export type PadDownloadProgressEvent = {
  padId: string;
  percent: number;
  message: string;
  done: boolean;
  error?: string;
  emittedAtUnixMs?: number;
};

export type WaveformReadyEvent = {
  songDir: string;
  waveformKey: string;
  summary: WaveformSummaryDto;
};

/** Pushed repeatedly while a waveform is being analysed, carrying the peaks
 * completed so far so the clip paints in pieces instead of sitting on a static
 * "analyzing" placeholder. A `WaveformReadyEvent` for the same key always
 * follows and supersedes it. */
export type WaveformProgressEvent = {
  songDir: string;
  waveformKey: string;
  analyzedSeconds: number;
  durationSeconds: number;
  summary: WaveformSummaryDto;
};

export type CreateClipArgs = {
  trackId: string;
  filePath: string;
  timelineStartSeconds: number;
};

/**
 * The tempo ramp in force at `seconds`: from a ramp marker at or before it to
 * the next tempo marker. Null on a steady tempo. View seconds and bpms, before
 * varispeed.
 */
export function tempoRampAt(
  song: SongView | null | undefined,
  seconds: number,
): TempoRamp | null {
  if (!song || song.tempoMarkers.length === 0) return null;
  const sorted = [...song.tempoMarkers].sort((a, b) => a.startSeconds - b.startSeconds);
  let index = -1;
  for (let i = 0; i < sorted.length; i += 1) {
    if (sorted[i].startSeconds <= seconds + 1e-9) index = i;
    else break;
  }
  const marker = sorted[index];
  const next = sorted[index + 1];
  if (!marker?.ramp || !next || next.startSeconds <= marker.startSeconds) return null;
  if (next.bpm === marker.bpm) return null;
  return {
    startSeconds: marker.startSeconds,
    endSeconds: next.startSeconds,
    startBpm: marker.bpm,
    endBpm: next.bpm,
  };
}

export function buildSongTempoRegions(
  song: SongView | null | undefined,
): SongTempoRegionSummary[] {
  if (!song) {
    return [];
  }

  const boundaries = [
    ...song.tempoMarkers
      .filter((marker) => marker.startSeconds > 0)
      .map((marker) => ({
        startSeconds: marker.startSeconds,
        bpm: marker.bpm,
        timeSignature: null as string | null,
      })),
    ...song.timeSignatureMarkers
      .filter((marker) => marker.startSeconds > 0)
      .map((marker) => ({
        startSeconds: marker.startSeconds,
        bpm: null as number | null,
        timeSignature: marker.signature,
      })),
    ...song.regions
      .filter(
        (region) =>
          !region.warpEnabled &&
          region.transposeSemitones !== 0 &&
          region.startSeconds > 0,
      )
      .map((region) => ({
        startSeconds: region.startSeconds,
        bpm: null as number | null,
        timeSignature: null as string | null,
      })),
    ...song.regions
      .filter(
        (region) =>
          !region.warpEnabled &&
          region.transposeSemitones !== 0 &&
          region.endSeconds > 0,
      )
      .map((region) => ({
        startSeconds: region.endSeconds,
        bpm: null as number | null,
        timeSignature: null as string | null,
      })),
  ].sort((left, right) => left.startSeconds - right.startSeconds);
  const regions: SongTempoRegionSummary[] = [];
  let startSeconds = 0;
  let bpm = getSongBaseBpm(song);
  let timeSignature = getSongBaseTimeSignature(song);
  // A time signature marker at the current start: the grid starts a bar there.
  let startsBar = false;

  for (const marker of boundaries) {
    if (marker.startSeconds <= startSeconds) {
      bpm = marker.bpm ?? bpm;
      timeSignature = marker.timeSignature ?? timeSignature;
      startsBar ||= marker.timeSignature !== null && startSeconds > 0;
      continue;
    }

    const ramp = tempoRampAt(song, startSeconds);
    const displayBpm = applyVarispeedBpmAt(
      song,
      startSeconds,
      ramp ? rampBpmAt(ramp, startSeconds) : bpm,
    );
    regions.push({
      id: `tempo-region-${startSeconds.toFixed(4)}`,
      name: `Tempo ${displayBpm.toFixed(2)} ${timeSignature}`,
      startSeconds,
      endSeconds: marker.startSeconds,
      bpm: displayBpm,
      // A boundary inside a ramp (a meter marker, a varispeed song) splits
      // it: each part keeps the ramp's line.
      ...(ramp
        ? {
            endBpm: applyVarispeedBpmAt(song, startSeconds, rampBpmAt(ramp, marker.startSeconds)),
          }
        : {}),
      timeSignature,
      startsBar,
      transposeSemitones: 0,
      key: null,
      warpEnabled: false,
      warpSourceBpm: null,
      master: { gain: 1.0 },
      compactColumnWidthRem: null,
    });
    startSeconds = marker.startSeconds;
    bpm = marker.bpm ?? bpm;
    timeSignature = marker.timeSignature ?? timeSignature;
    startsBar = marker.timeSignature !== null;
  }

  const displayBpm = applyVarispeedBpmAt(song, startSeconds, bpm);
  regions.push({
    id: `tempo-region-${startSeconds.toFixed(4)}-tail`,
    name: `Tempo ${displayBpm.toFixed(2)} ${timeSignature}`,
    startSeconds,
    endSeconds: Math.max(startSeconds, SONG_TEMPO_REGION_VISUAL_END_SECONDS),
    bpm: displayBpm,
    timeSignature,
    startsBar,
    transposeSemitones: 0,
    key: null,
    warpEnabled: false,
    warpSourceBpm: null,
    master: { gain: 1.0 },
    compactColumnWidthRem: null,
  });

  return regions;
}

export function getPrimarySongRegion(
  song: SongView | null | undefined,
): SongRegionSummary | null {
  if (!song || song.regions.length === 0) {
    return null;
  }

  return song.regions[0] ?? null;
}

export function getSongBaseBpm(song: SongView | null | undefined): number {
  return song?.bpm ?? 120;
}

/**
 * The twelve pitch classes in sharp notation, indexed by semitone offset from C.
 * Canonical output notation always uses sharps (no flats) so that
 * {@link transposeKey} round-trips deterministically.
 */
const PITCH_CLASSES = [
  "C",
  "C#",
  "D",
  "D#",
  "E",
  "F",
  "F#",
  "G",
  "G#",
  "A",
  "A#",
  "B",
] as const;

/**
 * Maps every accepted note-name spelling (sharps and flats) to its semitone
 * offset from C. Used to parse a stored `song.key` regardless of how it was
 * written. Case is normalised by {@link parseSongKey} before lookup.
 */
const NOTE_TO_SEMITONE: Record<string, number> = {
  C: 0,
  "C#": 1,
  DB: 1,
  D: 2,
  "D#": 3,
  EB: 3,
  E: 4,
  FB: 4,
  F: 5,
  "E#": 5,
  "F#": 6,
  GB: 6,
  G: 7,
  "G#": 8,
  AB: 8,
  A: 9,
  "A#": 10,
  BB: 10,
  B: 11,
  CB: 11,
};

/**
 * The 24 selectable song keys (12 pitch classes × major/minor) in canonical
 * sharp notation — the closed vocabulary offered by the key picker. Order is
 * all majors C→B, then all minors Cm→Bm.
 */
export const SONG_KEY_OPTIONS: readonly string[] = [
  ...PITCH_CLASSES,
  ...PITCH_CLASSES.map((note) => `${note}m`),
];

export type ParsedSongKey = {
  /** Semitone offset of the tonic from C, in the range 0..11. */
  semitone: number;
  /** True when the key is minor (a trailing `m`), false for major. */
  minor: boolean;
};

/**
 * Parses a stored key string (e.g. `"Dm"`, `"F#"`, `"eb"`) into a tonic
 * semitone + mode. Returns `null` when the string is empty or not a recognised
 * note, so callers can fall back to showing raw text or nothing.
 */
export function parseSongKey(
  key: string | null | undefined,
): ParsedSongKey | null {
  if (!key) return null;
  const trimmed = key.trim();
  if (trimmed.length === 0) return null;

  // A trailing "m" (but not "maj") marks a minor key. Everything before it is
  // the note name.
  const minor = /m$/i.test(trimmed) && !/maj$/i.test(trimmed);
  const noteName = (minor ? trimmed.slice(0, -1) : trimmed).trim();
  const normalised =
    noteName.charAt(0).toUpperCase() + noteName.slice(1).toUpperCase();
  const semitone = NOTE_TO_SEMITONE[normalised];
  if (semitone === undefined) return null;

  return { semitone, minor };
}

/**
 * Canonical label for a parsed key, always in sharp notation (`"Dm"`, `"F#"`).
 */
export function formatSongKey(parsed: ParsedSongKey): string {
  return `${PITCH_CLASSES[parsed.semitone]}${parsed.minor ? "m" : ""}`;
}

/**
 * Transposes a stored key by a number of semitones and returns the canonical
 * label of the result. When `key` cannot be parsed the original string is
 * returned unchanged (with the semitone count appended only by the caller if
 * desired). A `0` shift returns the canonicalised original key.
 */
export function transposeKey(
  key: string | null | undefined,
  semitones: number,
): string | null {
  const parsed = parseSongKey(key);
  if (!parsed) return null;
  const shifted = (((parsed.semitone + semitones) % 12) + 12) % 12;
  return formatSongKey({ semitone: shifted, minor: parsed.minor });
}

/**
 * The effective musical key of a region (song): the region's own original
 * `key` transposed by its `transposeSemitones`. Returns `null` when the region
 * has no key set or it is unparseable, so display sites can hide the label.
 *
 * The transpose always applies, warp or not: warp and pitch are independent
 * parameters of the same Bungee voice (warp sets the time-ratio, transpose sets
 * the pitch-scale), so a warped region with a transpose still sounds — and is
 * labelled — at the shifted key.
 */
export function regionEffectiveKey(
  region: Pick<SongRegionSummary, "key" | "transposeSemitones"> | null | undefined,
): string | null {
  if (!region) return null;
  return transposeKey(region.key, region.transposeSemitones);
}

type KeyedRegion = Pick<SongRegionSummary, "key" | "transposeSemitones" | "startSeconds"> & {
  keyChanges?: KeyChangeSummary[];
  pitchChanges?: PitchChangeSummary[];
};

/** A key that rules from `startSeconds` on, already transposed. */
export type SoundingKey = { startSeconds: number; key: string };

/**
 * The sounding keys of a song in order: the one it starts in (at the region's
 * start), one entry per key change (the recording modulates) and one per
 * pitch change that moves the key (the song is transposed from there). Each
 * is the written key at that point transposed by what sounds there
 * (`regionTransposeAt`). Empty when the song has no key at all. Unparseable
 * keys are skipped, like `regionEffectiveKey` hides them.
 */
export function regionKeySequence(
  region: KeyedRegion | null | undefined,
): SoundingKey[] {
  if (!region) return [];
  const keyChanges = region.keyChanges ?? [];
  const writtenAt = (seconds: number) => {
    let written = region.key ?? null;
    for (const change of keyChanges) {
      if (change.startSeconds <= seconds + KEY_CHANGE_EPS_SECONDS) written = change.key;
    }
    return written;
  };
  const sounding = (seconds: number) =>
    transposeKey(writtenAt(seconds), regionTransposeAt(region, seconds));
  const sequence: SoundingKey[] = [];
  const initial = sounding(region.startSeconds);
  if (initial) sequence.push({ startSeconds: region.startSeconds, key: initial });
  const points = [
    ...keyChanges.map((change) => ({ seconds: change.startSeconds, isKeyChange: true })),
    ...(region.pitchChanges ?? [])
      .filter((change) => change.startSeconds > region.startSeconds + KEY_CHANGE_EPS_SECONDS)
      .map((change) => ({ seconds: change.startSeconds, isKeyChange: false })),
  ].sort((a, b) => a.seconds - b.seconds);
  for (const point of points) {
    const key = sounding(point.seconds);
    if (!key) continue;
    const previous = sequence[sequence.length - 1];
    if (previous && Math.abs(previous.startSeconds - point.seconds) <= KEY_CHANGE_EPS_SECONDS) {
      previous.key = key;
      continue;
    }
    // A pitch change that lands back on the same key is not a modulation.
    if (!point.isKeyChange && previous?.key === key) continue;
    sequence.push({ startSeconds: point.seconds, key });
  }
  return sequence;
}

/** Tolerance when comparing a position with a key change (same as Rust's). */
const KEY_CHANGE_EPS_SECONDS = 1e-6;

/**
 * The sounding key of a song at `seconds` (timeline view seconds): the last
 * key change at or before it, or the key the song starts in. Before the song
 * starts it is the starting key, so a playhead parked on the previous song's
 * tail still reads the next song's opening key.
 */
export function regionEffectiveKeyAt(
  region: KeyedRegion | null | undefined,
  seconds: number,
): string | null {
  const sequence = regionKeySequence(region);
  let current: string | null = null;
  for (const entry of sequence) {
    if (current !== null && entry.startSeconds > seconds + KEY_CHANGE_EPS_SECONDS) break;
    current = entry.key;
  }
  return current;
}

/** The first key change strictly after `seconds`, transposed; `null` if none. */
export function regionNextKeyChange(
  region: KeyedRegion | null | undefined,
  seconds: number,
): SoundingKey | null {
  return (
    regionKeySequence(region)
      .slice(1)
      .find((entry) => entry.startSeconds > seconds + KEY_CHANGE_EPS_SECONDS) ?? null
  );
}

/**
 * Compact label for every key the song goes through: `"D → E"`. Equal to
 * `regionEffectiveKey` for a song that never modulates.
 */
export function regionKeySummary(region: KeyedRegion | null | undefined): string | null {
  const sequence = regionKeySequence(region);
  if (sequence.length === 0) return null;
  return sequence.map((entry) => entry.key).join(" → ");
}

/**
 * The pad key (0..11, C..B) that matches a region's tonic, for the pad's
 * "follow song key" mode. A pad is a tonal drone — a sustained fundamental — so
 * only the tonic matters, not major/minor: a song in `Dm` and one in `D` both
 * drive the pad to `D` (index 2). Returns `null` when the region has no
 * (parseable) key, so callers leave the manual pad key untouched.
 */
export function regionPadKey(
  region: Pick<SongRegionSummary, "key" | "transposeSemitones"> | null | undefined,
): number | null {
  const parsed = parseSongKey(regionEffectiveKey(region));
  return parsed ? parsed.semitone : null;
}

function semitonesToPitchScale(semitones: number): number {
  const scale = 2 ** (semitones / 12);
  return Number.isFinite(scale) && scale > 0 ? scale : 1;
}

function varispeedScaleAt(
  song: SongView | null | undefined,
  positionSeconds: number,
): number {
  if (!song) return 1;
  const region = song.regions.find(
    (candidate) =>
      !candidate.warpEnabled &&
      candidate.transposeSemitones !== 0 &&
      positionSeconds >= candidate.startSeconds &&
      positionSeconds < candidate.endSeconds,
  );
  return region ? semitonesToPitchScale(region.transposeSemitones) : 1;
}

function applyVarispeedBpmAt(
  song: SongView | null | undefined,
  positionSeconds: number,
  bpm: number,
): number {
  return bpm * varispeedScaleAt(song, positionSeconds);
}

/**
 * Effective BPM at a given timeline position. Walks the song's tempo markers
 * and returns the latest one at-or-before `positionSeconds`, falling back to
 * `song.bpm` when no marker applies. Mirrors the Rust-side `effective_bpm_at`.
 */
export function getEffectiveBpmAt(
  song: SongView | null | undefined,
  positionSeconds: number,
): number {
  const base = getSongBaseBpm(song);
  if (!song || song.tempoMarkers.length === 0) return base;
  // Inside a ramp, the tempo it has reached there.
  const ramp = tempoRampAt(song, positionSeconds + 0.001);
  if (ramp) {
    return applyVarispeedBpmAt(song, positionSeconds, rampBpmAt(ramp, positionSeconds));
  }
  let bestBpm = base;
  let bestStart = -Infinity;
  for (const marker of song.tempoMarkers) {
    if (
      marker.startSeconds <= positionSeconds + 0.001 &&
      marker.startSeconds > bestStart
    ) {
      bestStart = marker.startSeconds;
      bestBpm = marker.bpm;
    }
  }
  return applyVarispeedBpmAt(song, positionSeconds, bestBpm);
}

export function getSongBaseTimeSignature(
  song: SongView | null | undefined,
): string {
  return song?.timeSignature ?? "4/4";
}

export function getSongTempoRegionAtPosition(
  song: SongView | null | undefined,
  positionSeconds: number,
): SongTempoRegionSummary | null {
  const tempoRegions = buildSongTempoRegions(song);
  if (!tempoRegions.length) {
    return null;
  }

  return (
    tempoRegions.find(
      (region) =>
        positionSeconds >= region.startSeconds &&
        positionSeconds < region.endSeconds,
    ) ??
    [...tempoRegions]
      .reverse()
      .find((region) => positionSeconds >= region.endSeconds) ??
    tempoRegions[0] ??
    null
  );
}

export function getSongRegionAtPosition(
  song: SongView | null | undefined,
  positionSeconds: number,
): SongRegionSummary | null {
  if (!song || song.regions.length === 0) {
    return null;
  }

  return (
    song.regions.find(
      (region) =>
        positionSeconds >= region.startSeconds &&
        positionSeconds < region.endSeconds,
    ) ??
    [...song.regions]
      .reverse()
      .find((region) => positionSeconds >= region.endSeconds) ??
    song.regions[0] ??
    null
  );
}

export function getMusicalPositionForSong(
  song: SongView | null | undefined,
  positionSeconds: number,
) {
  return getCumulativeMusicalPosition(
    positionSeconds,
    buildSongTempoRegions(song),
    getSongBaseBpm(song),
    getSongBaseTimeSignature(song),
  );
}

// ---------------------------------------------------------------------------
// Loops de batería y one shots (plan drum-loops). Espejo de
// `crates/libretracks-core/src/drum_loops.rs`; el JSON de referencia compartido
// está en `fixtures/drumLoopsReference.json`.
// ---------------------------------------------------------------------------

export const DRUM_KIT_MAX_SOUNDS = 8;
export const DRUM_LOOP_VARIATIONS = 4;
export const DRUM_LOOP_MAX_STEPS = 64;
export const ONE_SHOT_MAX_BANKS = 4;
export const ONE_SHOT_PADS_PER_BANK = 12;

export type DrumSampleSource =
  | { kind: "builtin" }
  | { kind: "pack"; packId: string }
  | { kind: "user" };

export type DrumSampleRef = {
  source: DrumSampleSource;
  file: string;
};

export type DrumSound = {
  id: string;
  name: string;
  color: string;
  sample: DrumSampleRef;
  gainDb: number;
  chokeGroup?: number | null;
};

export type DrumKit = {
  id: string;
  name: string;
  sounds: DrumSound[];
};

export type DrumKitRef =
  | { kind: "library"; kitId: string }
  | { kind: "embedded"; kit: DrumKit };

export type LoopPatternSignature = {
  numerator: number;
  denominator: number;
};

/** Un byte por paso: 0 silencio, 1 suave, 2 normal, 3 acento. */
export type LoopStepVelocity = 0 | 1 | 2 | 3;

export type LoopRow = {
  soundId: string;
  gainDb: number;
  /** Variaciones A-D. */
  variations: number[][];
};

export type LoopPattern = {
  id: string;
  name: string;
  kit: DrumKitRef;
  bpm: number;
  signature: LoopPatternSignature;
  /** 4 = semicorcheas, 3 = tresillos. */
  stepsPerBeat: 3 | 4;
  bars: 1 | 2 | 4;
  swing: number;
  rows: LoopRow[];
};

export type LoopRowLiveState = {
  enabled: boolean;
  /** 0..3 (A-D). */
  variation: number;
};

export type LoopLiveState = {
  patternId?: string | null;
  playing: boolean;
  rows: LoopRowLiveState[];
};

export type OneShotMode = "oneShot" | "gate";
export type TriggerQuantize = "off" | "beat" | "bar";

export type OneShotPad = {
  id: string;
  name: string;
  color: string;
  sample: DrumSampleRef;
  gainDb: number;
  mode: OneShotMode;
  quantize: TriggerQuantize;
  chokeGroup?: number | null;
};

export type OneShotBank = {
  id: string;
  name: string;
  /** Rejilla 4×3; `null` es un hueco vacío. */
  pads: (OneShotPad | null)[];
};

export type OneShotSet = {
  banks: OneShotBank[];
};

/** Loop asignado a una canción (`SongRegion.loop`): copia incrustada. */
export type RegionLoop = {
  pattern: LoopPattern;
  autostart: boolean;
  initialRows: LoopRowLiveState[];
};

export type LoopPatternError =
  | { code: "emptyName" }
  | { code: "kitWithoutSounds" }
  | { code: "noRows" }
  | { code: "unknownSound"; soundId: string }
  | { code: "invalidStepsPerBeat" }
  | { code: "invalidBars" };

export type LoopClockMode = "follow" | "free";
export type LoopQuantize = "bar" | "beat" | "immediate";

export type RhythmLibrary = {
  kits: DrumKit[];
  patterns: LoopPattern[];
  oneShots: OneShotSet;
  /** Kits guardados por el usuario (se pueden borrar). */
  ownKitIds?: string[];
  /** Kits de serie y de packs: borrar la copia del usuario los restablece. */
  shippedKitIds?: string[];
};

/** Fila del loop en directo (`audio:rhythm`). */
export type LoopRowMeter = {
  enabled: boolean;
  variation: number;
  /** Variación pedida que entra en el próximo límite (cuantizada). */
  pendingVariation?: number;
  pendingEnabled?: boolean;
};

/** Estado en directo de loops y one shots (`audio:rhythm`, solo si cambia). */
export type RhythmMeterPayload = {
  /** Paso del patrón que suena, -1 parado. Se pinta por ref + rAF (D13). */
  loopStep: number;
  loopBar: number;
  loopPlaying: boolean;
  loopRows: LoopRowMeter[];
  /** Pads de one shot sonando (bits 0..11). */
  oneShotsActive: number;
};

export type UserSampleKind = "loop" | "oneShot";

export const EMPTY_RHYTHM_METERS: RhythmMeterPayload = {
  loopStep: -1,
  loopBar: 0,
  loopPlaying: false,
  loopRows: [],
  oneShotsActive: 0,
};

/** Una muestra elegible en el selector (plan drum-loops, paso 09). */
export type RhythmSampleEntry = {
  sample: DrumSampleRef;
  name: string;
  bytes: number;
};

/** Pack de sonidos descargable (plan drum-loops, paso 11). */
export type RhythmPackEntry = {
  id: string;
  name: string;
  kind: "kit" | "oneshots" | "patterns";
  description: string;
  sizeBytes: number;
  downloadUrl: string;
  sha256: string;
  installed: boolean;
};

export type RhythmPacksCatalog = { packs: RhythmPackEntry[]; offline: boolean };

export type RhythmPackProgress = {
  packId: string;
  received: number;
  total: number;
  done: boolean;
  error?: string;
};

// ---------------------------------------------------------------------------
// Biblioteca de cues (plan cue-library). Espejo de
// `libretracks-core::cue_library`: nada aquí lleva ids de una sesión.
// ---------------------------------------------------------------------------

export type CueMusicalTime =
  | { unit: "quarters"; count: number }
  | { unit: "seconds"; seconds: number };

export type CuePortableSection = { kind: MarkerKind; variant?: number | null };

export type CuePortableMidiKind =
  | { type: "note"; note: number; velocity: number; duration: CueMusicalTime }
  | { type: "controlChange"; controller: number; value: number }
  | { type: "programChange"; program: number }
  | {
      type: "controlCurve";
      controller: number;
      fromValue: number;
      toValue: number;
      duration: CueMusicalTime;
    };

export type CuePortableMidiEvent = {
  at: CueMusicalTime;
  channel?: number | null;
  kind: CuePortableMidiKind;
};

export type CueTrackRef = { name: string; kind: TrackKind; aliases?: string[] };
export type CueMarkerRef = {
  section?: CuePortableSection | null;
  name: string;
  /** Desde 1. */
  occurrence: number;
};
export type CueSceneRef = { name: string; scene?: MixSceneSummary | null };
export type CuePadRef = { padId: string; name: string };

export type CuePortableJumpTarget =
  | { kind: "marker"; marker: CueMarkerRef }
  | { kind: "song"; name: string }
  | { kind: "songOffset"; at: CueMusicalTime };

export type CuePortableAction =
  | {
      type: "jump";
      target: CuePortableJumpTarget;
      transition?: AutomationTransitionSummary;
      mixScene?: CueSceneRef | null;
    }
  | { type: "setTrackMute"; track: CueTrackRef; muted: boolean }
  | { type: "setTrackSolo"; track: CueTrackRef; solo: boolean }
  | {
      type: "setTrackMix";
      track: CueTrackRef;
      volume?: number | null;
      pan?: number | null;
      rampSeconds?: number | null;
    }
  | {
      type: "setTrackEq";
      track: CueTrackRef;
      eq: TrackEq | null;
      rampSeconds?: number | null;
    }
  | { type: "setTrackEqEnabled"; track: CueTrackRef; enabled: boolean }
  | {
      type: "applyScene";
      scene: CueSceneRef;
      rampSeconds?: number | null;
      mode?: MixSceneMode;
    }
  | {
      type: "setPad";
      enabled: boolean;
      pad: CuePadRef;
      padKey: number;
      volume: number;
      output: string;
      fadeInSeconds?: number | null;
      fadeOutSeconds?: number | null;
    }
  | { type: "plain"; action: AutomationActionSummary };

export type CueBody =
  | { type: "midi"; events: CuePortableMidiEvent[]; lead?: LeadTime | null }
  | {
      type: "automation";
      actions: CuePortableAction[];
      maxRuns?: number | null;
      lead?: LeadTime | null;
    };

export type CueMidiDestination = {
  trackName: string;
  port?: string | null;
  channel?: number | null;
};

export type CueItem = {
  id: string;
  name: string;
  group: string;
  color?: string | null;
  body: CueBody;
  destination?: CueMidiDestination | null;
};

export type CueOccurrence = { type: "all" } | { type: "nth"; n: number } | { type: "last" };

export type CueAnchor =
  | { type: "section"; section: CuePortableSection; occurrence: CueOccurrence }
  | { type: "sectionText"; text: string }
  | { type: "songStart" }
  | { type: "songEnd" };

export type CuePlacementRule = {
  id: string;
  itemIds: string[];
  anchor: CueAnchor;
  offset: CueMusicalTime;
};

export type CuePack = {
  format: "libretracks-cues";
  version: number;
  id: string;
  name: string;
  items: CueItem[];
  rules: CuePlacementRule[];
  scenes: MixSceneSummary[];
  /** Canción de origen si el pack sale de una sesión de referencia (D7b). */
  fromReference?: string | null;
};

/** Un pack publicado en la biblioteca comunitaria (plan reference-mode, paso 06). */
export type CommunityPackInfo = {
  id: string;
  name: string;
  description: string;
  author: string;
  license: "CC0" | "CC-BY-4.0";
  tags: string[];
  lang: string;
  formatVersion: number;
  cueCount: number;
  ruleCount: number;
  bytes: number;
  createdAt: number;
};

export type CommunityPackList = { packs: CommunityPackInfo[]; hasMore: boolean };

export type CommunityPackSummary = {
  cueCount: number;
  ruleCount: number;
  midiCues: number;
  automationCues: number;
  actionTypes: string[];
};

export type CommunityPackDetail = { pack: CuePack; summary: CommunityPackSummary };

export type CommunityUploadMeta = {
  name: string;
  description: string;
  author: string;
  license: "CC0" | "CC-BY-4.0";
  tags: string[];
  lang: string;
};

export type CommunityUpload = {
  remoteId: string;
  name: string;
  status: "published" | "pending" | "suspended" | "removed";
  uploadedAt: number;
};

export type CueLibraryData = { items: CueItem[]; packs: CuePack[] };
export type CueEntryKind = "item" | "pack";

/** Algo que el import de cues omitió o no pudo leer; la interfaz lo traduce por `code`. */
export type CueImportWarning = {
  code:
    | "sysexSkipped"
    | "unsupportedMessages"
    | "sessionClipsSkipped"
    | "fileError"
    | "newerVersion"
    | "unknownActionsSkipped"
    | "unknownItemsSkipped";
  file: string;
  count: number;
  detail: string;
};

/** Lo que hay en los ficheros, sin guardar nada. */
export type CueImportPreview = {
  items: CueItem[];
  rules: CuePlacementRule[];
  warnings: CueImportWarning[];
  /** Solo de un `.ltcues`. */
  scenes?: MixSceneSummary[];
  packName?: string | null;
};

/** Un elemento de la biblioteca y dónde colocarlo (tiempo de vista). */
export type CuePlacementRequest = {
  item: CueItem;
  atSeconds: number;
  packId?: string | null;
  ruleId?: string | null;
};

export type CueAssignmentKind = "track" | "marker" | "song" | "scene" | "pad";

/**
 * La decisión para una referencia sin casar. `choice` = id de la pista elegida
 * (se guarda el nombre como alias), de la escena o del pad ya existentes;
 * `null` = omitir esa acción. Vale para todo el lote. Marcas y canciones solo
 * se pueden omitir.
 */
export type CueAssignment = {
  kind: CueAssignmentKind;
  name: string;
  choice?: string | null;
};

/** Una referencia que hay que asignar antes de colocar. */
export type CueUnresolvedReport = {
  itemId: string;
  itemName: string;
  kind: CueAssignmentKind;
  name: string;
};

export type PlaceCueOutcome = {
  midiClipsPlaced: number;
  cuesPlaced: number;
  /** Pistas MIDI creadas porque ninguna casaba con el destino. */
  tracksCreated: string[];
  /** Ids de las escenas embebidas que se han creado. */
  scenesCreated: string[];
  /** Alias guardados en pistas por una asignación. */
  aliasesSaved: number;
  /** Si hay alguna, no se ha tocado nada: asignar y volver a llamar. */
  needsAssignment: CueUnresolvedReport[];
};

export type PlaceCueResult = {
  snapshot: TransportSnapshot;
  outcome: PlaceCueOutcome;
};

export type CuePlacedKind = "clip" | "cue";

/** Algo que el pack colocaría (segundos de fuente). */
export type CuePlannedPlacement = {
  itemId: string;
  itemName: string;
  ruleId: string;
  atSeconds: number;
  kind: CuePlacedKind;
};

/** Algo que ya está en la canción. */
export type CueExistingPlacement = {
  id: string;
  name: string;
  atSeconds: number;
  kind: CuePlacedKind;
};

export type CueSongPreview = {
  regionId: string;
  regionName: string;
  toPlace: CuePlannedPlacement[];
  /** Colocado antes por este pack y aún sin tocar: se sustituye. */
  toReplace: CueExistingPlacement[];
  /** Editado a mano: se queda y su hueco no se rellena. */
  kept: CueExistingPlacement[];
  /** Ninguna marca casa con las reglas: no se toca. */
  noMatch: boolean;
};

/** La misma referencia sin casar en varias canciones es una sola entrada. */
export type CueUnresolvedGroup = {
  kind: CueAssignmentKind;
  name: string;
  songs: number;
  itemNames: string[];
};

export type CuePackPreview = {
  songs: CueSongPreview[];
  unresolved: CueUnresolvedGroup[];
};

export type CueApplyPackResult = {
  snapshot: TransportSnapshot;
  outcome: PlaceCueOutcome;
  songsWithoutMatch: { regionId: string; regionName: string }[];
  kept: number;
  replaced: number;
};
