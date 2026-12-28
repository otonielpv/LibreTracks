#pragma once

// Song-master envelope: the per-song master gain times the song's fade in and
// fade out, sample by sample.
//
// Shared by the real-time mixer and the offline renderer so a render sounds
// exactly like playback. Header-only, no allocation, no locks: safe on the
// audio thread.
//
// The fades are positional, like clip fades: the gain depends on where the
// timeline frame sits inside the region, not on when playback started. A jump
// into the middle of a song is past the fade in and plays at full level;
// starting right at the song's first frame plays the fade in. Linear, the same
// curve as clip fades.

#include <algorithm>
#include <cmath>

#include <lt_engine/render/crossfade.h>
#include <lt_engine/render/gain_ramp.h>
#include <lt_engine/session/session.h>

namespace lt {

/// Frames processed per envelope chunk. Callers keep a scratch buffer of this
/// size and walk longer blocks chunk by chunk.
inline constexpr int kRegionEnvelopeChunk = 256;

/// The region whose [start, end) contains `frame`, or nullptr in a gap.
inline const Region* region_at_frame(const Session& session, Frame frame) noexcept {
    for (const auto& song : session.songs)
        for (const auto& region : song.regions)
            if (frame >= region.start_frame && frame < region.end_frame)
                return &region;
    return nullptr;
}

/// The song's volume at `frame`, with the live change in progress if any.
inline float region_master_gain_at(const Region& region, Frame frame) noexcept {
    return ramped_gain(region.master_gain, region.gain_ramp, frame);
}

/// A rebuilt region (an edit during playback) keeps the ramp of the one it
/// replaces while both head for the same volume.
inline void keep_region_gain_ramp(Region& region, const Session& previous) noexcept {
    for (const auto& song : previous.songs)
        for (const auto& old : song.regions)
            if (old.id == region.id && old.master_gain == region.master_gain) {
                region.gain_ramp = old.gain_ramp;
                return;
            }
}

/// Envelope value at `frame` inside `region`.
inline float region_gain_at_frame(const Region& region, Frame frame) noexcept {
    float gain = region_master_gain_at(region, frame);
    if (region.fade_in_frames > 0) {
        const Frame from_start = frame - region.start_frame;
        if (from_start < region.fade_in_frames)
            gain *= static_cast<float>(std::max<Frame>(0, from_start))
                / static_cast<float>(region.fade_in_frames);
    }
    if (region.fade_out_frames > 0) {
        // Distance to the region's last frame, so the final sample lands on 0.
        const Frame to_end = region.end_frame - 1 - frame;
        if (to_end < region.fade_out_frames)
            gain *= static_cast<float>(std::max<Frame>(0, to_end))
                / static_cast<float>(region.fade_out_frames);
    }
    return gain;
}

/// Fill `gains[0..count)` with the envelope from `start_frame` on. `count` must
/// be <= kRegionEnvelopeChunk. Frames outside every region get unity. Returns
/// true when every value is unity, so the caller can skip the multiply.
inline bool fill_region_envelope(const Session& session,
                                 Frame start_frame,
                                 int count,
                                 float* gains) noexcept {
    bool unity = true;
    const Region* region = region_at_frame(session, start_frame);
    // Plan crossfade (paso 05): dentro de una ventana el máster y los fundidos
    // de cada canción se aplican POR CLIP (track_renderer, con la curva), así
    // que el bus no los repite: unidad. Sin crossfades, `in_window` es siempre
    // falso y el camino es el de antes.
    CrossfadeWindow window;
    const bool has_window = crossfade_window_in_range(session, start_frame,
                                                      start_frame + count, window);
    for (int f = 0; f < count; ++f) {
        const Frame frame = start_frame + f;
        if (has_window && crossfade_window_contains(window, frame)) {
            gains[f] = 1.0f;
            continue;
        }
        // Re-resolve only on crossing a region boundary (or leaving a gap).
        if (!region || frame >= region->end_frame || frame < region->start_frame)
            region = region_at_frame(session, frame);
        const float gain = region ? region_gain_at_frame(*region, frame) : 1.0f;
        gains[f] = gain;
        if (std::abs(gain - 1.0f) > 0.000001f)
            unity = false;
    }
    return unity;
}

} // namespace lt
