#pragma once

#include <algorithm>

#include <lt_engine/session/session.h>

namespace lt {

/// How far behind its start a ramp still counts as "about to start": the
/// command reads the clock while a block is being rendered. Further back the
/// playhead jumped away and the change is done.
inline constexpr Frame kGainRampLookback = 24000;

/// The volume at `frame` of something heading for `target`.
inline float ramped_gain(float target, const GainRamp& ramp, Frame frame) noexcept {
    if (ramp.frames <= 0) return target;
    const Frame at = frame - ramp.start;
    if (at >= ramp.frames || at < -kGainRampLookback) return target;
    if (at <= 0) return ramp.from;
    return ramp.from
        + (target - ramp.from)
            * static_cast<float>(static_cast<double>(at) / static_cast<double>(ramp.frames));
}

/// Head for `target` from wherever the volume is at `now`.
inline void start_gain_ramp(float& gain, GainRamp& ramp, float target, Frame now, Frame frames) noexcept {
    ramp.from = ramped_gain(gain, ramp, now);
    ramp.start = now;
    ramp.frames = ramp.from == target ? 0 : std::max<Frame>(0, frames);
    gain = target;
}

/// Whether the change touches any of the `count` frames from `frame`.
inline bool gain_ramp_active(const GainRamp& ramp, Frame frame, int count) noexcept {
    return ramp.frames > 0 && frame < ramp.start + ramp.frames
        && frame + count > ramp.start - kGainRampLookback;
}

} // namespace lt
