#pragma once

// ---------------------------------------------------------------------------
// PitchBackend: which stretcher the realtime voices run.
//
//   Bungee            phase vocoder, ~120 us per voice per 480-frame block.
//                     The default: cheapest and the one every latency
//                     decision in the engine was tuned on.
//   RubberBandFast    Rubber Band R3 with the short-window / high-speed
//                     profile: close to Bungee's cost x3 per voice.
//   RubberBandQuality Rubber Band R3 with its default profile: the best
//                     quality, about x8 Bungee's cost per voice.
//
// A process-wide setting read when a voice is CONFIGURED (control thread).
// Existing voices keep the backend they were built with; the engine rebuilds
// them when the app changes it (CmdSetPitchBackend).
// ---------------------------------------------------------------------------

#include <atomic>

namespace lt {

enum class PitchBackend : int {
    Bungee = 0,
    RubberBandFast = 1,
    RubberBandQuality = 2,
};

namespace pitch_backend {

inline std::atomic<int>& storage() noexcept {
    static std::atomic<int> value{static_cast<int>(PitchBackend::Bungee)};
    return value;
}

inline PitchBackend current() noexcept {
    const int v = storage().load(std::memory_order_relaxed);
    return v == 1 ? PitchBackend::RubberBandFast
         : v == 2 ? PitchBackend::RubberBandQuality
                  : PitchBackend::Bungee;
}

inline void set(PitchBackend backend) noexcept {
    storage().store(static_cast<int>(backend), std::memory_order_relaxed);
}

inline bool is_rubberband(PitchBackend b) noexcept { return b != PitchBackend::Bungee; }

} // namespace pitch_backend
} // namespace lt
