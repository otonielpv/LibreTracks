#pragma once

// ---------------------------------------------------------------------------
// Offline renderer — "Render audio" for a song (region).
//
// Bounces a timeline range to WAV files faster than realtime, WITHOUT touching
// the live engine: it builds its own Session from the same project JSON that
// LoadSession receives, decodes only the source windows the range needs, and
// renders on the calling thread. Playback keeps running while it works.
//
// What it must reproduce is what the user hears, so every rule comes from the
// realtime path rather than being restated:
//   - the per-clip path (Direct / Varispeed / Stretched) is
//     resolve_pitch_render_decision(), the same call TrackRenderer makes;
//   - Bungee voices are primed with voice_priming::warm/align_on_source, the
//     single implementation the realtime voice manager uses;
//   - pan law and limiter come from mix_math.h, shared with the Mixer;
//   - clip fades and the folder gain/pan chain mirror TrackRenderer and
//     Mixer::effective_controls_from_session line for line.
//
// Mute and solo are deliberately ignored: the caller names the tracks it wants
// in each output file, which is the whole point of the feature ("everything
// but the drums"), so a track muted for tonight's show is still exportable.
//
// With `automation` the render plays the song as its cues do (the caller —
// Rust's render_automation — has already played the cues ahead of time): it
// follows the jump segments in order and applies the per-track envelopes, the
// master fade around jumps, and the click / guide / pad changes. Mute and
// solo then count only for the tracks the automation gives keys to.
// ---------------------------------------------------------------------------

#include <lt_engine/core/result.h>
#include <lt_engine/core/types.h>
#include <lt_engine/render/loudness_meter.h>
#include <lt_engine/render/metronome_renderer.h>
#include <lt_engine/render/pad_renderer.h>
#include <lt_engine/render/track_eq_params.h>
#include <lt_engine/render/voice_guide_renderer.h>

#include <functional>
#include <optional>
#include <string>
#include <vector>

namespace lt {

enum class OfflineSampleFormat {
    Pcm16,
    Pcm24,
    Float32,
};

// One file to write. A mix is one output listing every chosen track; stems are
// one output per track. The metronome and voice guide are mixed into whichever
// outputs ask for them (a stems export gives them their own file).
struct OfflineRenderOutput {
    std::string      path;
    std::vector<Id>  track_ids;
    bool             include_metronome = false;
    bool             include_voice_guide = false;
    bool             include_pad = false;   // the pad the automation turns on
};

// A point of an automation envelope, in OUTPUT seconds (0 = first frame).
struct OfflineKey {
    double seconds = 0.0;
    float  value = 0.0f;
};

// A stretch of timeline, in seconds, the render plays.
struct OfflineSegment {
    double start_seconds = 0.0;
    double end_seconds = 0.0;
};

// Gain/pan: piecewise linear. Mute/solo (0/1): steps. Empty = not automated.
// Un cambio de EQ de una cue o una escena (plan track-eq-2, E4): en el segundo
// de salida `seconds`, el EQ va a `eq` (vacío = quitarlo) recorriéndose en
// `smoothing_seconds` (0 = el suavizado corto de siempre), como en directo.
struct OfflineEqChange {
    double seconds = 0.0;
    std::optional<TrackEqParams> eq;
    double smoothing_seconds = 0.0;
};

struct OfflineTrackAutomation {
    Id track_id;
    std::vector<OfflineKey> gain, pan, mute, solo;
    std::vector<OfflineEqChange> eq;   // en orden de `seconds`
};

struct OfflineMetronomeChange {
    double seconds = 0.0;
    MetronomeConfig config;     // `enabled` says whether the click sounds
};

struct OfflineVoiceGuideChange {
    double seconds = 0.0;
    VoiceGuideConfig config;    // `enabled` says whether the guide speaks
    std::string lang;
};

struct OfflinePadChange {
    double seconds = 0.0;
    PadConfig config;
};

struct OfflineAutomation {
    bool active = false;
    std::vector<OfflineSegment> segments;   // replaces [start, end) when active
    std::vector<OfflineTrackAutomation> tracks;
    std::vector<OfflineKey> master_gain;    // over every track, not click/guide/pad
    std::vector<OfflineMetronomeChange> metronome;
    std::vector<OfflineVoiceGuideChange> voice_guide;
    std::vector<OfflinePadChange> pad;
    std::string pads_dir;
};

// Which stretcher renders clips that need pitch or warp. Bungee is the
// realtime engine and the default; Rubber Band R3 sounds closer to Elastique
// but is too heavy for the audio callback, so only the offline path uses it.
enum class OfflinePitchEngine { Bungee, RubberBand };

struct OfflineRenderRequest {
    std::string project_json;               // same payload as LoadSession
    int         sample_rate = 48000;        // output rate; the session is built at it
    double      start_seconds = 0.0;        // timeline range (the song region)
    double      end_seconds = 0.0;
    std::vector<OfflineRenderOutput> outputs;

    OfflineSampleFormat format = OfflineSampleFormat::Pcm24;
    int    channels = 2;                    // 1 = mono (L+R)/2, 2 = stereo
    bool   normalize = false;               // scale each file's peak to normalize_peak_db
    double normalize_peak_db = -0.3;
    // true: track/folder gain + pan, mono switch and song master volume apply,
    // exactly as in playback. false: every track at unity, centred — raw stems.
    bool   apply_mixer = true;
    bool   dither = true;                   // TPDF, 16-bit only
    // Measure instead of writing: no file is created (output paths may be
    // empty), the limiter is skipped and each output's loudness is reported.
    // "Level songs" uses it to compare songs as they reach the desk.
    bool   measure_loudness = false;
    OfflinePitchEngine pitch_engine = OfflinePitchEngine::Bungee;

    float tracks_pan = 0.0f;
    float metronome_pan = 0.0f;
    float voice_guide_pan = 0.0f;

    MetronomeConfig  metronome;             // used by outputs with include_metronome
    VoiceGuideConfig voice_guide;           // used by outputs with include_voice_guide
    std::string      voice_guide_dir;
    std::string      voice_guide_lang;
    // Anuncios personalizados (ver session/custom_cue.h).
    std::vector<CustomCueSource> voice_guide_custom_cues;

    OfflineAutomation automation;
};

struct OfflineRenderedFile {
    std::string path;
    Frame       frames = 0;
    float       peak = 0.0f;                // linear peak BEFORE normalize/limiter
    bool        measured = false;           // loudness filled (measure_loudness)
    LoudnessStats loudness;
};

struct OfflineRenderReport {
    std::vector<OfflineRenderedFile> files;
    // Clips inside the range whose audio file could not be opened. Playback
    // plays them as silence; the export does the same and says so.
    int missing_clips = 0;
    std::vector<std::string> missing_files;
};

// `fraction` in [0,1]. Return false to cancel; the render then stops, deletes
// the files it had started and returns an error whose text is "cancelled".
using OfflineRenderProgress = std::function<bool(double fraction)>;

Result<OfflineRenderReport> render_offline(const OfflineRenderRequest& request,
                                           const OfflineRenderProgress& progress = {});

// JSON boundary used by the C ABI (lt_audio_engine_render_offline).
Result<OfflineRenderRequest> offline_render_request_from_json(const std::string& json);
std::string offline_render_result_to_json(const Result<OfflineRenderReport>& result);

} // namespace lt
