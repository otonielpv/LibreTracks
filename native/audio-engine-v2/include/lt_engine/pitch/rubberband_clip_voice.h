#pragma once

// ---------------------------------------------------------------------------
// RubberBandClipVoice
//
// Time-stretch + pitch-shift of one clip through Rubber Band's R3 ("Finer")
// engine. Used by the OFFLINE renderer only (the prepared-pitch bake and
// "Render audio"): R3 sounds closer to Elastique than Bungee but costs ~3x
// (fast profile) to ~8x (default profile) more CPU per voice, which the
// realtime mixer cannot afford for 9+ transposed tracks.
//
// Same contract as the Bungee path the offline renderer already has: the
// caller says how much source to hand over for the output it wants, and the
// voice derives the stretch from those two counts.
//
// Compiled to a stub that reports "unavailable" when LT_ENGINE_HAVE_RUBBERBAND
// is 0 (iOS, or a build without the vendored library).
// ---------------------------------------------------------------------------

#include <lt_engine/core/types.h>

#include <functional>
#include <memory>

namespace lt {

class RubberBandClipVoice {
public:
    // Reads `frames` source frames starting at `start` into into[0] / into[1]
    // (silence outside the file, as WindowedAudio::read does).
    using SourceReader = std::function<void(Frame start, int frames, float* const* into)>;

    RubberBandClipVoice();
    ~RubberBandClipVoice();
    RubberBandClipVoice(const RubberBandClipVoice&) = delete;
    RubberBandClipVoice& operator=(const RubberBandClipVoice&) = delete;

    static bool available() noexcept;

    // Builds the stretcher and primes it so the next render() call returns the
    // audio that belongs at `source_frame`. `time_ratio` is source frames
    // consumed per output frame (the engine's warp_time_ratio: 1.1 = plays
    // 10% faster), `pitch_scale` a frequency multiplier. False when the library is not compiled in.
    bool start(int sample_rate, double pitch_scale, double time_ratio,
               Frame source_frame, const SourceReader& read);

    // Produces `out_frames` frames. `source_through` is the source frame the
    // renderer wants fed up to for the END of this block (before the voice's
    // own lead is added). Missing output (never expected after priming) is
    // returned as silence.
    void render(const SourceReader& read, Frame source_through, int out_frames,
                double pitch_scale, float* out_l, float* out_r);

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace lt
