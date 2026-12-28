#pragma once

// ---------------------------------------------------------------------------
// Session V2 model
//
// This is the engine's internal representation of a live-performance session.
// It is distinct from the project file format; a Rust adapter converts from
// libretracks-project to Session V2 before handing it to the engine.
// ---------------------------------------------------------------------------

#include <lt_engine/core/types.h>
#include <lt_engine/core/result.h>
#include <lt_engine/render/channel_mode.h>
#include <lt_engine/session/warp_map.h>
#include <lt_engine/session/pitch_change.h>
#include <cstdint>
#include <optional>

#include <lt_engine/render/track_eq_params.h>

#include <string>
#include <vector>

namespace lt {

// ---------------------------------------------------------------------------
// Source — a decoded audio file reference
// ---------------------------------------------------------------------------
enum class DecodeStatus { Unknown, Queued, Running, Ready, Failed };
enum class CacheStatus  { Uncached, Partial, Complete };

struct Source {
    Id              id;
    std::string     file_path;
    int             original_sample_rate = 0;
    int             channel_count        = 0;
    Frame           duration_frames      = 0;
    DecodeStatus    decode_status        = DecodeStatus::Unknown;
    CacheStatus     cache_status         = CacheStatus::Uncached;
};

// ---------------------------------------------------------------------------
// Clip — a region of a Source placed on a Track timeline
// ---------------------------------------------------------------------------
/// Live change of a volume whose field already holds the target: walked from
/// `from` in timeline frames, so it is sample accurate and stops with the
/// transport. Only the running session has it, never the project.
/// frames = 0: no change in progress. See ramped_gain (render/gain_ramp.h).
struct GainRamp {
    float from   = 1.0f;
    Frame start  = 0;
    Frame frames = 0;
};

struct Clip {
    Id    id;
    Id    source_id;

    Frame timeline_start_frame = 0;   // position in song timeline
    Frame source_start_frame   = 0;   // read offset inside source
    Frame length_frames        = 0;

    Gain  gain          = 1.0f;
    Frame fade_in_frames  = 0;
    Frame fade_out_frames = 0;
    // Control point of each fade's curve, in the fade's own unit square
    // ((0.5, 0.5) = straight). See render/fade_curve.h.
    float fade_in_curve_x  = 0.5f;
    float fade_in_curve_y  = 0.5f;
    float fade_out_curve_x = 0.5f;
    float fade_out_curve_y = 0.5f;
    Semitones semitones = 0;
    // Audio con tono/warp preparado (ajuste «cambio de tono preparado»): la
    // fuente ya trae la transposición y el ratio de warp de su región
    // renderizados, a 1:1 con la línea de tiempo. resolve_pitch_render_decision
    // lo manda por Direct y Bungee no le crea voz. Lo pone Rust solo en clips
    // que caben enteros en una región con warp.
    bool prerendered = false;
    // Plan crossfade (paso 04): id de la región dueña del clip cuando está
    // dentro de la ventana de un crossfade, donde la posición es ambigua
    // (las dos canciones suenan a la vez). Vacío = el dueño es la región que
    // cubre su posición, como siempre. Lo calcula Rust (Clip::owner_region_id).
    Id owner_region_id;
    // Live change of `gain`.
    GainRamp gain_ramp;
};

// ---------------------------------------------------------------------------
// Track
// ---------------------------------------------------------------------------

// Whether pitch transposition is applied to this track.
enum class TransposeBehavior {
    FollowsSongOrRegion,   // normal tracks: follow whatever is active
    NeverTranspose,        // click, cue — always play at original pitch
};

// Semantic role of the track, used for routing and behaviour decisions.
enum class TrackRole {
    Normal,
    Click,
    Guide,
    Cue,
    Backing,
    Other,
};

// Semantic kind of the track in the hierarchy.
enum class TrackKind {
    Audio,
    Folder,
};

struct Track {
    Id                  id;
    std::string         name;
    Gain                gain               = 1.0f;
    float               pan                = 0.0f;
    std::string         audio_to           = "master";
    // Que canales de la fuente suenan, antes del paneo (channel_mode.h). No
    // toca el fichero. Por defecto Stereo, asi que una sesion guardada antes
    // de que existiera suena igual.
    TrackChannelMode    channel_mode       = TrackChannelMode::Stereo;
    bool                mute               = false;
    bool                solo               = false;
    TransposeBehavior   transpose_behavior = TransposeBehavior::FollowsSongOrRegion;
    TrackRole           role               = TrackRole::Normal;
    TrackKind           kind               = TrackKind::Audio;
    Id                  parent_track_id;      // empty if top-level
    std::vector<Clip>   clips;
    // Ecualizador de la pista (plan track-eq). Vacío = nunca ha tenido EQ, que
    // es lo que leen las sesiones anteriores: coste cero en el mezclador.
    std::optional<TrackEqParams> eq;
};

// ---------------------------------------------------------------------------
// Marker — a named position within a Song
// ---------------------------------------------------------------------------
// Semantic section type, mirrors Rust `MarkerKind` / TS `MarkerKind`. Drives
// the voice-guide announcement clip. Order must match the Rust enum's intent
// but the engine only ever sets it from the parsed `kind` string, so the
// integer values are an engine-internal detail (Custom is the default/fallback).
// Integer values index the voice-guide clip bank, so they ARE part of the
// engine ABI — append new variants before Custom, never reorder.
enum class MarkerKind : int {
    Intro = 0,
    Verse = 1,
    PreChorus = 2,
    Chorus = 3,
    PostChorus = 4,
    Bridge = 5,
    Breakdown = 6,
    Drop = 7,
    Solo = 8,
    Outro = 9,
    Acapella = 10,
    Instrumental = 11,
    Interlude = 12,
    Refrain = 13,
    Tag = 14,
    Vamp = 15,
    Ending = 16,
    Exhortation = 17,
    Rap = 18,
    Turnaround = 19,
    // Dynamic guide cues (one-shot spoken instructions within a section, no
    // count-in). Appended after the section kinds; these integers index the
    // voice-guide cue clip bank — append before Custom, never reorder.
    AdLib = 20,
    AllIn = 21,
    Bass = 22,
    BigEnding = 23,
    Break = 24,
    Build = 25,
    DrumsIn = 26,
    Drums = 27,
    Guitar = 28,
    Hits = 29,
    Hold = 30,
    KeyChangeDown = 31,
    KeyChangeUp = 32,
    Keys = 33,
    LastTime = 34,
    SlowlyBuild = 35,
    Softly = 36,
    Swell = 37,
    WorshipFreely = 38,
    // Appended after the first cue block per the ABI rule above. NextSong is a
    // *section* despite sitting among cues — see marker_kind_is_cue.
    EaseDown = 39,
    GetReady = 40,
    NextSong = 41,
    // Instrument solos: sections, appended per the ABI rule.
    DrumSolo = 42,
    BassSolo = 43,
    GuitarSolo = 44,
    // Tempo cues (one-shot warnings; the tempo does not change).
    TempoUp = 45,
    TempoDown = 46,
    // Spoken count ("one", "two", ...): a cue whose variant is the number. It
    // plays the counts/<n> clip on its own frame, so a guide's bare count-in
    // ("1 . 2 . | 1 2 3 4") is one marker per number, each on its beat.
    Count = 47,
    // Spoken cues: Count it (ES "Marcar"), Silence, Loud, Here we go.
    CountIt = 48,
    Silence = 49,
    Loud = 50,
    HereWeGo = 51,
    // Horns (ES "Metales"): instrument cue like Drums or Keys.
    Horns = 52,
    // Anuncio personalizado: un WAV de la carpeta de cues, por su nombre
    // (Marker::custom_cue). Un cue más; el clip sale del banco por nombre.
    CustomCue = 53,
    Custom = 54,
};

// Map a serialized snake_case kind token (as sent by Rust/TS) to the enum.
// Unknown or empty tokens fall back to Custom.
MarkerKind marker_kind_from_string(const std::string& token) noexcept;

// True when the kind is a dynamic cue (Build, All In, ...) rather than a song
// section. Cues are announced as one-shots without a count-in.
bool marker_kind_is_cue(MarkerKind kind) noexcept;

// Category a marker was explicitly dragged into, or Inherit when the user never
// moved it and the kind decides. Stored (unlike the kind-derived category) so a
// Chorus can fire as a one-shot, or a Build get a count-in.
enum class MarkerCategoryOverride : std::uint8_t {
    Inherit = 0,
    Section = 1,
    Cue     = 2,
};

// Map the serialized token ("section"/"cue") to the enum; anything else,
// including the empty string older callers send, means Inherit.
MarkerCategoryOverride marker_category_override_from_string(const std::string& token) noexcept;

struct Marker {
    Id          id;
    std::string name;
    Frame       frame = 0;
    MarkerKind  kind = MarkerKind::Custom;
    // Numbered section variant (Verse 2, Chorus 3); 0 = unnumbered base.
    int         variant = 0;
    MarkerCategoryOverride category_override = MarkerCategoryOverride::Inherit;
    // Solo con kind == CustomCue: el nombre del WAV (sin extensión) que dice.
    std::string custom_cue;
    // Plan crossfade: region duena cuando la marca cae en la ventana de un
    // crossfade (vacio = posicional: la entrante). La voz guia no dice las de
    // la saliente mientras dura la ventana.
    Id owner_region_id;

    // Whether this marker behaves as a dynamic cue: the lane the user dragged it
    // into wins, falling back to what its kind implies. Every count-in /
    // one-shot decision must ask the marker, not marker_kind_is_cue(kind).
    bool is_cue() const noexcept {
        switch (category_override) {
            case MarkerCategoryOverride::Cue:     return true;
            case MarkerCategoryOverride::Section: return false;
            case MarkerCategoryOverride::Inherit: break;
        }
        return marker_kind_is_cue(kind);
    }
};

struct TempoMarker {
    Id     id;
    Frame  frame = 0;
    double bpm = 120.0;
    // Glides to the next tempo marker's bpm, reached there (see tempo_ramp.h).
    bool   ramp = false;
};

struct TimeSignatureMarker {
    Id     id;
    Frame  frame = 0;
    int    beats_per_bar = 4;
    int    beat_unit = 4;
};

// ---------------------------------------------------------------------------
// Region — a named sub-range of a Song that can carry its own transpose
// ---------------------------------------------------------------------------
struct Region {
    Id          id;
    std::string name;
    Frame       start_frame = 0;
    Frame       end_frame   = 0;
    Semitones   transpose_semitones = 0;

    // Per-region warp configuration. When enabled, the renderer time-stretches
    // every clip overlapping this region so the audio at `warp_source_bpm`
    // aligns with the timeline's effective tempo. Pitch is preserved.
    // `warp_source_bpm <= 0` (or NaN) is treated as "no warp" by the renderer
    // regardless of `warp_enabled`, mirroring the Rust validation.
    bool   warp_enabled    = false;
    double warp_source_bpm = 0.0;
    // Automatización de tempo dentro de la región (marcas que cambian la
    // velocidad del audio): tramos ordenados en fotogramas de la línea de
    // tiempo. Vacío = un solo ritmo para toda la región, como siempre. Ver
    // session/warp_map.h; lo calcula Rust (libretracks_core::warp_map).
    std::vector<WarpSegment> warp_segments;
    // Cambios de tono audibles dentro de la región: desde `frame` (línea de
    // tiempo) suena transpuesta `semitones` en lugar de transpose_semitones.
    // Ordenados por frame. Vacío = una sola transposición, como siempre.
    std::vector<PitchChangePoint> pitch_changes;

    // Per-song master fader. The mixer multiplies the post-mix bus by this
    // value while the playhead lies inside the region. Defaults to unity.
    float master_gain = 1.0f;
    // EQ de máster de la canción (plan track-eq-2, E10): sobre la mezcla de
    // pistas que sale por `master`, tras la ganancia y los fundidos de la
    // canción. Vacío = sin EQ (coste cero).
    std::optional<TrackEqParams> master_eq;

    // Song fade in / fade out, in timeline frames from the region's start and
    // up to its end. 0 = no fade. Applied with the master gain, so they touch
    // the tracks only, never the click or the voice guide. See
    // render/region_envelope.h.
    Frame fade_in_frames  = 0;
    Frame fade_out_frames = 0;

    // Voice-guide count-in style for this song (VoiceGuideCountStyle value),
    // or -1 to follow the global setting. Only the voice guide reads it.
    int voice_guide_count_style = -1;

    // La canción sigue de corrido en la siguiente (forma un medley con ella):
    // «pausa al final de la canción» y el vamp entre canciones no paran aquí.
    bool flows_into_next = false;

    // Plan crossfade (paso 04): longitud en fotogramas de la ventana en la que
    // esta región (la ENTRANTE) se solapa con la anterior; empieza en
    // start_frame. 0 = sin crossfade. El motor ve siempre la forma de trabajo
    // (regiones solapadas), nunca la de fichero. Va al final para no mover los
    // inicializadores posicionales de Region.
    Frame crossfade_in_frames = 0;

    // Plan crossfade-shape: forma de ese crossfade. Curva 0 potencia igual,
    // 1 lineal, 2 en S; cruce = punto de la ventana (0..1) donde las dos
    // curvas valen lo mismo. Con (0, 0.5) el motor ejecuta literalmente la
    // curva de siempre. Van al final, tras crossfade_in_frames.
    int   crossfade_curve = 0;
    float crossfade_crossing = 0.5f;

    // Live change of `master_gain`, see GainRamp.
    GainRamp gain_ramp;
};


// ---------------------------------------------------------------------------
// Song
// ---------------------------------------------------------------------------
struct Song {
    Id                    id;
    std::string           name;
    Frame                 start_frame = 0;
    Frame                 end_frame   = 0;
    double                bpm = 120.0;
    int                   beats_per_bar = 4;
    int                   beat_unit = 4;
    Semitones             transpose_semitones = 0;
    std::vector<Track>    tracks;
    std::vector<Marker>   markers;
    std::vector<TempoMarker> tempo_markers;
    std::vector<TimeSignatureMarker> time_signature_markers;
    std::vector<Region>   regions;
};

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------
struct Session {
    Id                    id;
    std::string           name;
    int                   sample_rate = 48000;
    std::vector<Song>     songs;
    std::vector<Source>   sources;
};

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------
Result<void> validate_session(const Session& session);

// ---------------------------------------------------------------------------
// JSON round-trip (for diagnostics and command embedding, not performance path)
// ---------------------------------------------------------------------------
std::string session_to_json(const Session& session);
Result<Session> session_from_json(const std::string& json);

} // namespace lt
