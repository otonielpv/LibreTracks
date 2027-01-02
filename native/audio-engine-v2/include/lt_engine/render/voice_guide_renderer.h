#pragma once

#include <lt_engine/core/types.h>
#include <lt_engine/session/session.h>
#include <lt_engine/session/custom_cue.h>
#include <utility>

#include <array>
#include <atomic>
#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

namespace lt {

// ---------------------------------------------------------------------------
// Voice-guide clip bank — decoded, in-memory mono audio for the spoken section
// announcements and the beat count-in. Built off the audio thread (see the
// loader); the renderer only ever reads it through a shared_ptr swap, so it is
// realtime-safe to consult from render().
//
// Layout mirrors the asset tree voices/<lang>/{sections,counts}:
//   sections[kind]  -> "Intro", "Verse", "Chorus", ...  (one per MarkerKind)
//   counts[n]       -> spoken number n ("two", "three", ...). Index by beat
//                      number; index 0 and 1 are unused (beat 1 is the section).
// A clip is "absent" when its samples vector is empty; the renderer then simply
// plays nothing for that slot (e.g. a Custom marker with no recording).
// ---------------------------------------------------------------------------
struct VoiceGuideClip {
    std::vector<float> samples;   // mono, at the bank's sample_rate
    // Sample that belongs on the beat. A number stressed past its first syllable
    // ("chotyry", four in Ukrainian) starts this many samples ahead of its beat.
    // Read from the first cue marker of the counts/<n>.wav file; 0 without one.
    int beat_offset = 0;
};

// A section type's clips: the unnumbered base plus numbered variants (Verse 2,
// Chorus 3, ...). variants[n] is the clip for "<kind>_<n>.wav"; index 0 unused.
struct VoiceGuideSection {
    static constexpr int kMaxVariant = 9;   // pack ships up to 6; headroom to 8
    VoiceGuideClip base;
    std::array<VoiceGuideClip, kMaxVariant> variants{};
};

struct VoiceGuideClipBank {
    static constexpr int kKindCount = 55;   // MarkerKind values incl. cues + Custom
    static constexpr int kMaxCount  = 17;   // supports up to 16-beat bars + slack

    double sample_rate = 0.0;               // sample rate the clips were decoded at
    std::array<VoiceGuideSection, kKindCount> sections{};
    std::array<VoiceGuideClip, kMaxCount>     counts{};
    // Dynamic-cue clips, indexed by MarkerKind value. Only cue kinds populate a
    // slot (sections/Custom stay empty); a one-shot spoken instruction with no
    // numbered variants and no count-in.
    std::array<VoiceGuideClip, kKindCount>    cues{};
    // Anuncios personalizados (MarkerKind::CustomCue), ordenados por nombre:
    // los WAV que el usuario metió en la carpeta de cues. Se buscan por el
    // nombre de la marca sin reservar memoria (búsqueda binaria).
    std::vector<std::pair<std::string, VoiceGuideClip>> custom_cues;

    // Resolve a section's clip for the given variant, falling back to the base
    // clip when the numbered variant is absent. `variant <= 0` means base.
    const VoiceGuideClip* section_for(MarkerKind kind, int variant) const noexcept;
    const VoiceGuideClip* count_for(int beat_number) const noexcept;
    // Resolve a dynamic cue's clip, or nullptr when the kind is not a cue or has
    // no recording in this bank (e.g. an English-only or Spanish-only cue).
    // `variant` matters only for Count, whose clip is counts[variant].
    const VoiceGuideClip* cue_for(MarkerKind kind, int variant = 0) const noexcept;
    // El clip de un anuncio personalizado por su nombre, o nullptr.
    const VoiceGuideClip* custom_cue_for(const std::string& name) const noexcept;
    // El clip que dice una marca de cue: el personalizado por su nombre o el
    // de su tipo. Es lo que deben preguntar quienes disparan cues.
    const VoiceGuideClip* cue_for_marker(const Marker& marker) const noexcept;
    // The same for a marker in the section row: a custom announcement says its
    // own recording there too, with the count-in after it.
    const VoiceGuideClip* section_for_marker(const Marker& marker) const noexcept;
};

// Decode one recording the way the bank does (mono, silence trimmed), for the
// preview. Empty when the file cannot be read.
std::vector<float> load_voice_guide_clip(const std::string& path, int target_sample_rate);

// Decode a language's voice bank from disk into memory. Expects the asset tree
//   <voices_dir>/<lang>/sections/<kind>.wav   (intro, verse, chorus, ...)
//   <voices_dir>/<lang>/counts/<n>.wav        (1..kMaxCount-1)
// Each file is decoded to `target_sample_rate` and downmixed to mono. Missing
// files are simply left empty (the renderer plays nothing for that slot), so a
// partial bank is valid. Runs off the audio thread. Returns a bank even if some
// clips are absent; returns nullptr only if the language directory is unusable.
std::shared_ptr<VoiceGuideClipBank> load_voice_guide_bank(
    const std::string& voices_dir, const std::string& lang, int target_sample_rate,
    const std::vector<CustomCueSource>& custom_cues = {});

// How the spoken count-in is laid out over the lead bars. The integer values
// cross the FFI (SetVoiceGuideConfig.count_style, region
// voice_guide_count_style), so never reorder them; append only.
//   Full         "1 2 3 4"            every beat of each lead bar (the original)
//   HalfThenFull "1 . 2 . | 1 2 3 4"  one bar counted in half notes, then the
//                                     lead bar(s) in full. What bands do at
//                                     fast tempos: the slow pair sets the pulse.
//   HalfTime     "1 . 2 . | 3 . 4 ."  the whole count at half speed (every
//                                     other beat), so it lasts twice as long.
// The half styles only make sense in simple meters with an even number of
// beats (2/4, 4/4, 2/2...). In 3/4, 6/8, 7/8... "every other beat" breaks the
// bar, so they fall back to Full there (like Ableton disabling metronome
// divisions that do not fit the bar).
enum class VoiceGuideCountStyle : int { Full = 0, HalfThenFull = 1, HalfTime = 2 };

// Clamp an integer coming from a command/JSON to a known style (unknown = Full).
VoiceGuideCountStyle voice_guide_count_style_from_int(int value) noexcept;

// The style actually used for a meter: the half styles degrade to Full when
// the bar can't be halved (odd beat count or compound/eighth-note meters).
VoiceGuideCountStyle effective_count_style(VoiceGuideCountStyle style,
                                           int beats_per_bar, int beat_unit) noexcept;

// Bars the spoken count occupies before the target downbeat:
//   Full = lead_bars, HalfThenFull = lead_bars + 1, HalfTime = 2 * lead_bars.
// `style` must already be the effective style.
int voice_guide_count_span_bars(VoiceGuideCountStyle style, int lead_bars) noexcept;

// Number spoken on beat `beat_index` (0-based from the start of the count
// span), or 0 when that beat is silent. `style` must be the effective style.
int voice_guide_count_number(VoiceGuideCountStyle style, int beats_per_bar,
                             int beat_index) noexcept;

struct VoiceGuideConfig {
    bool  enabled = false;
    float volume = 1.0f;
    std::string output_route = "monitor";  // defaults to the monitor bus
    int   lead_bars = 1;                    // bars of announcement before a marker
    bool  count_in_enabled = true;          // false = section name only, no count
    // Global count style; a song (region) may override it with its own
    // `voice_guide_count_style` (>= 0).
    VoiceGuideCountStyle count_style = VoiceGuideCountStyle::Full;
    // Solo en saltos (estilo AbleSet): la voz calla al tocar en orden y solo
    // anuncia los saltos programados; mientras anuncia uno, el mixer silencia
    // las pistas con rol Guide (la guia grabada de la secuencia).
    bool  jumps_only = false;
};

struct VoiceGuideDiagnostics {
    bool        enabled = false;
    float       volume = 0.f;
    std::string route_resolved = "monitor";
    int         lead_bars = 1;
    Frame       next_marker_frame = -1;
    std::string next_marker_kind;           // token, "" when none upcoming
    uint64_t    announcements_fired = 0;    // section clips started
    uint64_t    counts_fired = 0;           // count clips started
    std::string muted_reason;
    float       current_gain = 0.f;
    bool        bank_loaded = false;
};

// A target the voice guide should announce at a specific timeline frame,
// independent of the playhead's linear position. Used for scheduled jumps: the
// section the player is jumping TO is announced/counted before the jump fires
// at `at_frame`. The mixer fills this from the JumpScheduler each block.
struct VoiceGuideTarget {
    bool       active = false;     // false = no scheduled-jump announcement
    Frame      at_frame = 0;       // frame at which the section "lands" (jump fires)
    // Frame of the destination MARKER on the timeline. For a jump this differs
    // from `at_frame` (the trigger position): the count plays at `at_frame`, but
    // any dynamic cues attached to the destination marker live near
    // `destination_frame` and are chained into the announcement too.
    Frame      destination_frame = 0;
    MarkerKind kind = MarkerKind::Custom;
    int        variant = 0;
};

// ---------------------------------------------------------------------------
// VoiceGuideRenderer — Playback-style spoken section cue + beat count-in.
//
// Synchronised to the same tempo/time-signature grid the metronome uses. The
// lead bar(s) before a target carry a full spoken count "1..N"; the section
// name is placed to END right at the downbeat so it never overlaps the count.
// The target is normally the next marker ahead of the playhead, but a scheduled
// jump overrides it (announce the jump destination before the jump fires).
// Realtime-safe: render() takes no locks and allocates nothing; the clip bank
// is swapped via shared_ptr.
// ---------------------------------------------------------------------------
class VoiceGuideRenderer {
public:
    // Gain of every spoken clip at volume 1.0 (0 dB on the fader). The bundled
    // voices are recorded to -6 dBFS peak, so this lands them at -12 dBFS, the
    // same headroom as the click (MetronomeRenderer::kAccentPeak). It was 0.9
    // (~-7 dBFS) and, next to a click near 0 dBFS, made a desk at default trim
    // clip (field report 2026-12-06). The fader goes to +20 dB.
    static constexpr float kClipGain = 0.45f;

    void set_config(const VoiceGuideConfig& config);
    void set_enabled(bool enabled);
    void set_volume(float volume);
    VoiceGuideConfig config() const;

    // Swap in a freshly-loaded clip bank (or nullptr to clear). Cheap; the old
    // bank is released once no render() is mid-read.
    void set_clip_bank(std::shared_ptr<const VoiceGuideClipBank> bank) noexcept;

    // Control thread: free the banks nothing plays any more. A bank is many MB
    // and grows with the custom announcements; the audio thread only ever
    // drops a reference (same as PadRenderer::collect_retired).
    void collect_retired();

    void render(float** output_channels,
                int num_channels,
                int num_frames,
                double sample_rate,
                Frame timeline_frame,
                const Session* session,
                const VoiceGuideTarget& jump_target = {},
                const int* active_output_channels = nullptr,
                int active_output_channel_count = 0) noexcept;

    VoiceGuideDiagnostics diagnostics() const;

    // True while the sequence's own guide tracks (TrackRole::Guide) must be
    // silenced: "jumps only" is on and `frame` sits inside the announcement of
    // the pending jump `jump_target` (from one bar before its count until the
    // jump fires). Realtime-safe.
    bool ducks_guide_tracks(const Session* session, const VoiceGuideTarget& jump_target,
                            Frame frame, double sample_rate) const noexcept;

private:
    enum class RouteMode : int { Master = 0, Monitor = 1, Ext = 2 };

    // One playing clip. Triggering a new clip "chokes" any still-playing voice
    // with a short fade-out so section/count announcements never overlap and
    // talk over each other (the Playback behaviour). The pool size lets the
    // fading tail of the previous voice ring out under the new one.
    struct Voice {
        const float* samples = nullptr; // points into a clip bank vector
        int total = 0;
        int index = 0;                  // next sample to read; index >= total == done
        float gain = 0.0f;
        // Choke fade: when >= 0, the voice is releasing — fade_remaining frames
        // left of a `fade_total`-frame linear ramp to silence, then it stops.
        int fade_remaining = -1;
        int fade_total = 0;
        // Pin the clip bank this voice reads from alive for the voice's whole
        // lifetime. Without this, replacing the bank (set_clip_bank, e.g. when
        // the voice guide is toggled or the language/sample-rate changes) could
        // free the sample buffer while `samples` still points into it — a
        // use-after-free on the audio thread. Holding the shared_ptr keeps the
        // old bank alive until this voice finishes, even after `bank_` is
        // swapped. Cleared when the voice stops so the old bank is released.
        std::shared_ptr<const VoiceGuideClipBank> bank;
        bool active() const noexcept { return samples != nullptr && index < total; }
    };
    static constexpr int kVoiceCount = 6;

    void trigger_clip(const VoiceGuideClip* clip, float gain, double sample_rate,
                      const std::shared_ptr<const VoiceGuideClipBank>& bank,
                      int from_sample = 0) noexcept;
    void choke_active_voices(double sample_rate) noexcept;
    // Release every sounding announcement over the choke ramp and clear the
    // fire history. Called on a timeline discontinuity (seek / jump / vamp
    // wrap), so it needs the sample rate to size the ramp.
    void reset_voices(double sample_rate) noexcept;

    // Resolve the first SECTION marker at or after `frame` (non-Custom, not a
    // cue). This is the count-in downbeat target. Returns nullptr if none.
    static const Marker* upcoming_marker(const Song* song, Frame frame) noexcept;

    // Resolve the first dynamic-CUE marker at or after `frame`. Cues are
    // announced as one-shots (or chained into a nearby section's lead-in).
    static const Marker* upcoming_cue(const Song* song, Frame frame) noexcept;

    std::atomic<bool> enabled_{false};
    std::atomic<float> volume_{1.0f};
    std::atomic<int> lead_bars_{1};
    std::atomic<bool> count_in_enabled_{true};
    std::atomic<int> count_style_{static_cast<int>(VoiceGuideCountStyle::Full)};
    std::atomic<bool> jumps_only_{false};
    std::atomic<int> route_mode_{static_cast<int>(RouteMode::Monitor)};
    std::atomic<int> route_start_{2};
    std::atomic<int> route_end_{3};
    std::array<char, 64> output_route_{};

    // En MSVC usamos std::atomic<std::shared_ptr> porque las funciones libres
    // std::atomic_load/store comparten un spinlock GLOBAL DEL PROCESO
    // (microsoft/STL#86) que el hilo de audio acaba disputando con cualquier
    // otro shared_ptr atómico del programa, incluidos los de hilos
    // BELOW_NORMAL. Se lee una vez por bloque dentro de render(), o sea en el
    // callback. Mismo arreglo que el puntero de sesión (mixer.h) y que el mapa
    // de voces del warp (paso 05).
    // Apple libc++ y GCC 11 no ofrecen la especialización C++20, así que fuera
    // de MSVC conservamos el shared_ptr normal y usamos las funciones libres.
#if !defined(_MSC_VER)
    std::shared_ptr<const VoiceGuideClipBank> bank_;
#else
    std::atomic<std::shared_ptr<const VoiceGuideClipBank>> bank_;
#endif
    std::atomic<bool> bank_present_{false};
    std::mutex kept_banks_mutex_;
    std::vector<std::shared_ptr<const VoiceGuideClipBank>> kept_banks_;

    Frame last_render_end_ = -1;
    // The beat frame at which we last started the section clip and each count,
    // so a clip fires exactly once even across block boundaries.
    Frame last_section_frame_ = -1;
    Frame last_count_frame_ = -1;
    // The frame at which we last started a one-shot cue, so a loose cue fires
    // exactly once across block boundaries (chained cues key off the section).
    Frame last_cue_frame_ = -1;
    // Frame of the most recent cue chained into a section's lead-in, so the
    // same cue is not also fired as a loose one-shot.
    Frame last_chained_cue_frame_ = -1;
    // Frame of a cue chained into a JUMP destination's announcement. Unlike the
    // fields above, this SURVIVES reset_voices() (which fires on the post-jump
    // discontinuity): after jumping to a section whose cue was already spoken in
    // the lead-in, the linear pass over that cue's real position must NOT
    // re-announce it. Cleared once that position is passed so a later loop says
    // it again normally.
    Frame jump_chained_cue_frame_ = -1;
    std::array<Voice, kVoiceCount> voices_{};
    float current_output_gain_ = 0.0f;

    std::atomic<Frame> next_marker_frame_{-1};
    std::array<char, 32> next_marker_kind_{};
    std::atomic<uint64_t> announcements_fired_{0};
    std::atomic<uint64_t> counts_fired_{0};
    std::array<char, 64> muted_reason_{};
    std::array<char, 64> route_resolved_{};
};

} // namespace lt
