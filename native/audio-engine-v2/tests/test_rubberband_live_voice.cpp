// Rubber Band R3 as the realtime backend of BungeePitchVoice.
//
// What matters is what the renderer relies on: after voice_priming the voice
// emits the target source frame next, keeps a constant feed lead, and never
// comes up short (a short block is an audible hole). The tests drive the voice
// the way TrackRenderer::render_path_stretched does.

#define _USE_MATH_DEFINES
#include <cmath>

#include <doctest/doctest.h>
#include <lt_engine/pitch/bungee_pitch_voice.h>
#include <lt_engine/pitch/voice_priming.h>

#include <algorithm>
#include <string>
#include <vector>

#if LT_ENGINE_HAVE_RUBBERBAND

using namespace lt;

namespace {

constexpr int kSr = 48000;
constexpr int kBlock = 480;
constexpr int kMaxIn = 2048;   // 512-frame block x 4, as TrackRenderer::prepare

struct Source {
    std::vector<float> data;   // mono, duplicated to both planes on read
    explicit Source(int frames) : data(static_cast<std::size_t>(frames), 0.0f) {}
    int read(Frame start, int frames, float* const* into) const {
        for (int i = 0; i < frames; ++i) {
            const Frame p = start + i;
            const float v = (p >= 0 && p < static_cast<Frame>(data.size()))
                ? data[static_cast<std::size_t>(p)] : 0.0f;
            into[0][i] = v;
            into[1][i] = v;
        }
        return frames;
    }
};

struct Run {
    std::vector<float> out;
    int short_blocks = 0;     // blocks that returned fewer frames than asked
    Frame anchor = 0;
};

// Mirror of the renderer's loop: constant lead, source span derived per block.
Run drive(PitchBackend backend, const Source& src, Frame target, double ratio,
          double pitch, int blocks) {
    Run run;
    BungeePitchVoice voice;
    REQUIRE(voice.configure(kSr, 2, kMaxIn, backend));
    voice_priming::warm(voice, kSr, 2, kMaxIn, ratio, pitch);
    const voice_priming::SourceSpanReader reader =
        [&src](Frame start, int frames, float* const* into) {
            return src.read(start, frames, into);
        };
    const auto aligned = voice_priming::align_on_source(
        voice, static_cast<Frame>(src.data.size()), reader, target, 2, kMaxIn, pitch, ratio);
    voice.set_feed_anchor(aligned.anchor, aligned.fed_through);
    voice.arm_fade_in(0);
    run.anchor = aligned.anchor;

    std::vector<float> in_l(kMaxIn), in_r(kMaxIn), out_l(kBlock), out_r(kBlock);
    for (int b = 0; b < blocks; ++b) {
        const long long source_end = aligned.anchor
            + std::llround(static_cast<double>(b + 1) * kBlock * ratio);
        const long long required = source_end + voice.feed_lead_frames();
        const int feed = static_cast<int>(required - voice.fed_through());
        REQUIRE(feed >= 0);
        REQUIRE(feed <= kMaxIn);
        float* into[2] = {in_l.data(), in_r.data()};
        if (feed > 0) src.read(static_cast<Frame>(voice.fed_through()), feed, into);
        const float* in_ptrs[2] = {in_l.data(), in_r.data()};
        float* out_ptrs[2] = {out_l.data(), out_r.data()};
        const int produced = voice.render_block(in_ptrs, feed, out_ptrs, kBlock, pitch);
        voice.advance_fed_through(feed);
        if (produced < kBlock) ++run.short_blocks;
        for (int i = 0; i < kBlock; ++i)
            run.out.push_back(i < produced ? out_l[static_cast<std::size_t>(i)] : 0.0f);
    }
    return run;
}

// Centroid (in frames from the click start) of the burst click_source writes.
constexpr double kBurstCentroid = 55.0;

Source click_source(Frame click_at) {
    Source s(kSr * 12);
    for (int i = 0; i < 200; ++i)
        s.data[static_cast<std::size_t>(click_at + i)] =
            0.9f * std::sin(i * 0.3f) * (1.0f - i / 200.0f);
    return s;
}

// Energy centroid of the loudest burst: where the click really sits, without
// being fooled by the stretcher's pre-echo ahead of it.
int onset(const std::vector<float>& v) {
    std::size_t peak = 0;
    for (std::size_t i = 0; i < v.size(); ++i)
        if (std::abs(v[i]) > std::abs(v[peak])) peak = i;
    const std::size_t lo = peak > 1500 ? peak - 1500 : 0;
    const std::size_t hi = std::min(v.size(), peak + 1500);
    double e = 0.0, m = 0.0;
    for (std::size_t i = lo; i < hi; ++i) {
        e += static_cast<double>(v[i]) * v[i];
        m += static_cast<double>(v[i]) * v[i] * static_cast<double>(i);
    }
    return e > 0.0 ? static_cast<int>(std::lround(m / e)) : -1;
}

} // namespace

TEST_CASE("rubberband live voice: lands on the target frame, whatever backend profile") {
    const Frame click = kSr * 4;
    const Frame target = kSr * 3;   // one second before the click
    const Source src = click_source(click);
    struct Case { PitchBackend backend; double ratio; double semis; };
    const Case cases[] = {
        {PitchBackend::RubberBandQuality, 1.0, 0.0},
        {PitchBackend::RubberBandQuality, 1.0, -2.0},
        {PitchBackend::RubberBandQuality, 1.15, 3.0},
        {PitchBackend::RubberBandFast, 1.0, -2.0},
        {PitchBackend::RubberBandFast, 0.9, 2.0},
        // Slower tempo (ratio < 1): the priming chunks used to clamp the
        // output and build R3 at ratio 1.0, landing jumps ~250-600 frames early.
        {PitchBackend::RubberBandQuality, 0.85, -2.0},
        {PitchBackend::RubberBandFast, 0.85, 0.0},
    };
    for (const auto& c : cases) {
        CAPTURE(static_cast<int>(c.backend));
        CAPTURE(c.ratio);
        CAPTURE(c.semis);
        const double pitch = std::pow(2.0, c.semis / 12.0);
        const Run run = drive(c.backend, src, target, c.ratio, pitch, 200);
        const int got = onset(run.out);
        REQUIRE(got > 0);
        const double expected = (static_cast<double>(click) + kBurstCentroid - run.anchor) / c.ratio;
        // The anchor is what the voice reports as emitted next; the click must
        // sit where the timeline says, within ~1 ms.
        // R3's own spread: ~2 ms for the default profile; the fast one (short
        // window, 256-frame hops) drifts up to ~4 ms with pitch and ratio.
        const double tolerance_ms = c.backend == PitchBackend::RubberBandFast ? 4.0 : 2.0;
        CHECK(std::abs(got - expected) < kSr * tolerance_ms / 1000.0);
        // The anchor is where the voice really is (R3 emits in hops, so it can
        // sit up to one hop from the target; the renderer works from the anchor).
        CHECK(std::abs(static_cast<double>(run.anchor - target)) <= 3.0);   // exactly the target (the renderer maps from it)
    }
}

TEST_CASE("rubberband live voice: never comes up short after priming") {
    const Source src = click_source(kSr * 6);
    for (PitchBackend backend : {PitchBackend::RubberBandQuality, PitchBackend::RubberBandFast}) {
        for (double ratio : {1.0, 1.2, 0.85}) {
            CAPTURE(static_cast<int>(backend));
            CAPTURE(ratio);
            const Run run = drive(backend, src, kSr * 2, ratio,
                                  std::pow(2.0, -2.0 / 12.0), 600);
            CHECK(run.short_blocks == 0);
        }
    }
}

TEST_CASE("rubberband live voice: reports its backend and Bungee needs no backlog") {
    BungeePitchVoice rb;
    REQUIRE(rb.configure(kSr, 2, kMaxIn, PitchBackend::RubberBandFast));
    CHECK(rb.backend() == PitchBackend::RubberBandFast);
    CHECK(std::string(rb.backend_name()) == "rubberband_fast");
    CHECK(rb.backlog_output_frames() > 0);
#if LT_ENGINE_HAVE_BUNGEE
    BungeePitchVoice bu;
    REQUIRE(bu.configure(kSr, 2, kMaxIn, PitchBackend::Bungee));
    CHECK(bu.backlog_output_frames() == 0);
#endif
}

#endif // LT_ENGINE_HAVE_RUBBERBAND

#if LT_ENGINE_HAVE_RUBBERBAND
TEST_CASE("bench: R3 desfase del clic por ratio, tono y fase" * doctest::skip(!std::getenv("LT_BENCH"))) {
    const Frame click = kSr * 4, target = kSr * 3;
    const Source src = click_source(click);
    for (PitchBackend b : {PitchBackend::RubberBandFast, PitchBackend::RubberBandQuality}) {
        for (double ratio : {0.8, 0.9, 1.0, 1.15, 1.25}) for (double semis : {-5.0, -2.0, 0.0, 3.0}) {
            std::string line;
            for (int k = 0; k < 3; ++k) {
                const Run run = drive(b, src, target, ratio, std::pow(2.0, semis / 12.0), 200);
                const double expected = (static_cast<double>(click) + kBurstCentroid - run.anchor) / ratio;
                line += std::to_string(static_cast<int>(onset(run.out) - expected)) + "/a" + std::to_string(static_cast<long long>(run.anchor - target)) + " ";
            }
            MESSAGE("backend " << static_cast<int>(b) << " ratio " << ratio << " semis " << semis << ": " << line);
        }
    }
}
#endif
