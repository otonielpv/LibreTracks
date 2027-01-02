#pragma once

// Plays one recorded announcement on its own, so the user can hear it before
// choosing it: with the transport stopped and the voice guide off too. It goes
// out through the voice guide's output at its volume, never through the
// system's default device (on stage that is the PA).
//
// Audio thread: no locks, no allocations, no frees (RtPublisher).

#include <lt_engine/render/output_route.h>
#include <lt_engine/render/rt_publisher.h>

#include <algorithm>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>
#include <utility>
#include <vector>

namespace lt {

class CuePreviewPlayer {
public:
    // ── Command thread ──────────────────────────────────────────────────
    /// Plays `mono` (already at the device rate) instead of whatever was
    /// being previewed. Empty = stop.
    void play(std::vector<float> mono) {
        auto clip = std::make_unique<Clip>();
        clip->samples = std::move(mono);
        clip->serial = published_.load(std::memory_order_relaxed) + 1;
        published_.store(clip->serial, std::memory_order_release);
        clip_.publish(std::move(clip));
    }

    void set_output(const std::string& route, float gain) {
        const AuxRoute parsed = parse_aux_route(normalize_aux_route(route));
        route_mode_.store(static_cast<int>(parsed.mode), std::memory_order_release);
        route_start_.store(parsed.start, std::memory_order_release);
        route_end_.store(parsed.end, std::memory_order_release);
        gain_.store(gain, std::memory_order_release);
    }

    void collect_retired() { clip_.collect_retired(); }

    // ── Any thread ──────────────────────────────────────────────────────
    bool wants_audio() const noexcept {
        return published_.load(std::memory_order_acquire) != finished_.load(std::memory_order_acquire);
    }

    // ── Audio thread ────────────────────────────────────────────────────
    void render(float** output_channels, int num_channels, int num_frames, double sample_rate,
                const int* active_output_channels, int active_output_channel_count) noexcept {
        if (num_frames <= 0 || num_channels <= 0 || sample_rate <= 0.0) return;
        if (!wants_audio() && tail_ == 0.0f) return;
        const Clip* clip = clip_.acquire();
        if (clip && clip->serial != serial_) {
            serial_ = clip->serial;
            position_ = 0;
            // What was sounding may be freed from here on: fade its last
            // sample out instead of cutting it.
            tail_ = last_;
        }
        const ResolvedAuxRoute route = resolve_aux_route(
            static_cast<AuxRouteMode>(route_mode_.load(std::memory_order_acquire)),
            route_start_.load(std::memory_order_acquire), route_end_.load(std::memory_order_acquire),
            num_channels, active_output_channels, active_output_channel_count);
        const float gain = gain_.load(std::memory_order_acquire);
        const float decay = 1.0f - static_cast<float>(std::min(1.0, 1.0 / (sample_rate * 0.002)));
        const std::size_t total = clip ? clip->samples.size() : 0;
        for (int f = 0; f < num_frames; ++f) {
            last_ = position_ < total ? clip->samples[position_++] * gain : 0.0f;
            const float sample = last_ + tail_;
            tail_ *= decay;
            if (tail_ < 1.0e-5f && tail_ > -1.0e-5f) tail_ = 0.0f;
            output_channels[route.left][f] += sample;
            if (route.right != route.left) output_channels[route.right][f] += sample;
        }
        if (clip && position_ >= total) finished_.store(serial_, std::memory_order_release);
        clip_.end_block();
    }

private:
    struct Clip {
        std::vector<float> samples;
        std::uint64_t serial = 0;
    };

    RtPublisher<Clip> clip_;
    std::atomic<std::uint64_t> published_{0};
    std::atomic<std::uint64_t> finished_{0};
    std::atomic<int> route_mode_{static_cast<int>(AuxRouteMode::Monitor)};
    std::atomic<int> route_start_{2};
    std::atomic<int> route_end_{3};
    std::atomic<float> gain_{0.45f};

    // Audio thread only.
    std::uint64_t serial_ = 0;
    std::size_t position_ = 0;
    float last_ = 0.0f;
    float tail_ = 0.0f;
};

} // namespace lt
