#include <doctest/doctest.h>
#include <lt_engine/render/pad_renderer.h>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <string>
#include <memory>
#include <vector>

using namespace lt;

namespace {

// Build a stereo clip with a constant value per channel, `frames` long.
std::shared_ptr<PadClip> make_clip(int frames, float left, float right,
                                   int key = 0, double sr = 48000.0) {
    auto clip = std::make_shared<PadClip>();
    clip->channels = 2;
    clip->sample_rate = sr;
    clip->key = key;
    clip->samples.assign(static_cast<std::size_t>(frames) * 2, 0.0f);
    for (int f = 0; f < frames; ++f) {
        clip->samples[static_cast<std::size_t>(f) * 2] = left;
        clip->samples[static_cast<std::size_t>(f) * 2 + 1] = right;
    }
    return clip;
}

// A clip whose recorded attack occupies only its first `silent_frames`. It
// makes it possible to verify that a live replacement inherits the old pad's
// playback position instead of restarting that attack.
std::shared_ptr<PadClip> make_attack_clip(int frames, int silent_frames,
                                          int key = 0,
                                          double sr = 48000.0) {
    auto clip = make_clip(frames, 1.0f, 1.0f, key, sr);
    for (int f = 0; f < std::min(frames, silent_frames); ++f) {
        clip->samples[static_cast<std::size_t>(f) * 2] = 0.0f;
        clip->samples[static_cast<std::size_t>(f) * 2 + 1] = 0.0f;
    }
    return clip;
}

// Render `num_frames` into a fresh stereo (or n-channel) buffer and return it as
// a channel-major vector of vectors.
std::vector<std::vector<float>> render_block(PadRenderer& pad, int num_channels,
                                             int num_frames, double sr = 48000.0) {
    std::vector<std::vector<float>> chans(
        static_cast<std::size_t>(num_channels),
        std::vector<float>(static_cast<std::size_t>(num_frames), 0.0f));
    std::vector<float*> ptrs;
    for (auto& c : chans) ptrs.push_back(c.data());
    pad.render(ptrs.data(), num_channels, num_frames, sr);
    return chans;
}

float max_abs(const std::vector<float>& v) {
    float p = 0.0f;
    for (float s : v) p = std::max(p, std::abs(s));
    return p;
}

} // namespace

TEST_CASE("pad is silent when disabled") {
    PadRenderer pad;
    pad.set_clip(make_clip(4800, 0.5f, 0.5f));
    // Not enabled → nothing written.
    auto out = render_block(pad, 2, 512);
    CHECK(max_abs(out[0]) == doctest::Approx(0.0f));
    CHECK(max_abs(out[1]) == doctest::Approx(0.0f));
    CHECK(pad.diagnostics().enabled == false);
}

TEST_CASE("pad plays and loops the clip when enabled") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    pad.set_config(cfg);
    // Short clip so a single block wraps it several times.
    pad.set_clip(make_clip(64, 0.5f, 0.5f));

    // Warm up the volume ramp AND the initial swap fade-in, then measure.
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);
    auto out = render_block(pad, 2, 256);
    // After ramp-in the constant clip should be clearly audible on both channels.
    CHECK(max_abs(out[0]) > 0.3f);
    CHECK(max_abs(out[1]) > 0.3f);
    CHECK(pad.diagnostics().clip_loaded == true);
}

TEST_CASE("pad volume scales the output") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.output_route = "master";
    cfg.volume = 0.25f;
    pad.set_config(cfg);
    pad.set_clip(make_clip(64, 1.0f, 1.0f));

    // Settle the gain ramp.
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);
    auto out = render_block(pad, 2, 256);
    // Constant 1.0 clip at 0.25 volume → ~0.25 peak (allow ramp slack).
    CHECK(max_abs(out[0]) == doctest::Approx(0.25f).epsilon(0.05));
}

TEST_CASE("pad routes to the monitor bus when available") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "monitor";
    pad.set_config(cfg);
    pad.set_clip(make_clip(64, 0.5f, 0.5f));

    // 4 channels → monitor is 2-3.
    for (int i = 0; i < 8; ++i) render_block(pad, 4, 256);
    auto out = render_block(pad, 4, 256);
    CHECK(max_abs(out[0]) == doctest::Approx(0.0f));  // main pair untouched
    CHECK(max_abs(out[1]) == doctest::Approx(0.0f));
    CHECK(max_abs(out[2]) > 0.3f);                    // monitor pair carries it
    CHECK(max_abs(out[3]) > 0.3f);
    CHECK(pad.diagnostics().route_resolved == "monitor");
}

TEST_CASE("pad clip swap resets the read cursor and updates diagnostics") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    pad.set_config(cfg);

    pad.set_clip(make_clip(64, 0.5f, 0.5f, /*key=*/0));
    render_block(pad, 2, 256);
    CHECK(pad.diagnostics().clip_key == 0);

    // Swap to a different key/clip; diagnostics reflect the newest clip
    // immediately (clip_key comes from set_clip). The renderer crossfades the
    // adoption over a short fade, so render enough frames to let the swap settle.
    pad.set_clip(make_clip(64, 0.5f, 0.5f, /*key=*/7));
    render_block(pad, 2, 4096);
    CHECK(pad.diagnostics().clip_key == 7);
    CHECK(pad.diagnostics().clip_loaded == true);
}

TEST_CASE("key swap is click-free (no abrupt sample jump)") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    pad.set_config(cfg);

    // Clip A: constant +0.8. Clip B: constant -0.8. A raw swap would jump 1.6
    // between adjacent samples; the swap fade must dip through silence instead.
    pad.set_clip(make_clip(2048, 0.8f, 0.8f, /*key=*/0));
    for (int i = 0; i < 12; ++i) render_block(pad, 2, 256);  // settle at +0.8

    pad.set_clip(make_clip(2048, -0.8f, -0.8f, /*key=*/1));

    // Render across the swap and check no single-sample delta exceeds a small
    // threshold (a hard swap would show ~1.6; the fade keeps steps tiny).
    float max_delta = 0.0f;
    float prev = 0.8f;  // last value before the swap block
    for (int b = 0; b < 16; ++b) {
        auto out = render_block(pad, 2, 256);
        for (float s : out[0]) {
            max_delta = std::max(max_delta, std::abs(s - prev));
            prev = s;
        }
    }
    CHECK(max_delta < 0.2f);  // smooth; no click
}

TEST_CASE("key swap settles in under 15 milliseconds") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    pad.set_config(cfg);

    pad.set_clip(make_clip(4096, 0.8f, 0.8f, /*key=*/0));
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);

    pad.set_clip(make_clip(4096, -0.8f, -0.8f, /*key=*/1));
    auto out = render_block(pad, 2, 720); // 15 ms at the test's 48 kHz rate.
    CHECK(out[0].back() < -0.75f);
}

TEST_CASE("key swap overlaps both pads without a silent gap") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    pad.set_config(cfg);

    pad.set_clip(make_clip(10000, 0.8f, 0.8f, /*key=*/0));
    for (int i = 0; i < 12; ++i) render_block(pad, 2, 256);

    pad.set_clip(make_clip(10000, 0.4f, 0.4f, /*key=*/7));
    auto out = render_block(pad, 2, 720);
    const float quietest = *std::min_element(out[0].begin(), out[0].end());
    CHECK(quietest > 0.35f);
}

TEST_CASE("configured crossfade overlaps both keys for its duration, never silent") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.crossfade_seconds = 1.0f;
    // The entrance/exit fades must play no part in a key change.
    cfg.fade_in_seconds = 4.0f;
    cfg.fade_out_seconds = 4.0f;
    pad.set_config(cfg);
    pad.set_clip(make_clip(200000, 0.5f, 0.0f, /*key=*/0));
    render_block(pad, 2, 48000 * 5);

    // Old key on the left, new key on the right: their powers tell who sounds.
    pad.set_clip(make_clip(200000, 0.0f, 0.5f, /*key=*/7));
    auto out = render_block(pad, 2, 48000);
    CHECK(out[0][24000] == doctest::Approx(0.3536f).epsilon(0.01));
    CHECK(out[1][24000] == doctest::Approx(0.3536f).epsilon(0.01));
    float weakest = 1.0f;
    for (std::size_t f = 0; f < out[0].size(); ++f)
        weakest = std::min(weakest, out[0][f] * out[0][f] + out[1][f] * out[1][f]);
    CHECK(weakest > 0.24f);  // 0.5^2 all the way through
    auto after = render_block(pad, 2, 256);
    CHECK(after[0].back() == doctest::Approx(0.0f));
    CHECK(after[1].back() == doctest::Approx(0.5f));
}

TEST_CASE("a key change during a crossfade is click-free and ends on the last key") {
    for (const int interrupt_at : {4800, 36000}) {  // before and after the midpoint
        CAPTURE(interrupt_at);
        PadRenderer pad;
        PadConfig cfg;
        cfg.enabled = true;
        cfg.crossfade_seconds = 1.0f;
        pad.set_config(cfg);
        pad.set_clip(make_clip(200000, 0.8f, 0.8f, /*key=*/0));
        render_block(pad, 2, 4096);

        std::vector<float> heard;
        auto play = [&](int frames) {
            for (int done = 0; done < frames; done += 240) {
                auto out = render_block(pad, 2, 240);
                heard.insert(heard.end(), out[0].begin(), out[0].end());
            }
        };
        pad.set_clip(make_clip(200000, -0.8f, -0.8f, /*key=*/2));
        play(interrupt_at);
        pad.set_clip(make_clip(200000, 0.3f, 0.3f, /*key=*/4));
        play(48000 + 6000);

        float worst = 0.0f;
        for (std::size_t f = 1; f < heard.size(); ++f)
            worst = std::max(worst, std::abs(heard[f] - heard[f - 1]));
        CHECK(worst < 0.002f);
        CHECK(heard.back() == doctest::Approx(0.3f));
    }
}

TEST_CASE("a pad that comes back in another key never sounds the previous one") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.crossfade_seconds = 2.0f;
    pad.set_config(cfg);
    pad.set_clip(make_clip(200000, 0.8f, 0.0f, /*key=*/0));
    render_block(pad, 2, 4096);
    cfg.enabled = false;
    pad.set_config(cfg);
    render_block(pad, 2, 4096);

    // An automation cue: the new state first, the decoded clip a while later.
    cfg.enabled = true;
    cfg.key = 5;
    pad.set_config(cfg);
    auto waiting = render_block(pad, 2, 4096);
    CHECK(*std::max_element(waiting[0].begin(), waiting[0].end()) == 0.0f);
    pad.set_clip(make_clip(200000, 0.0f, 0.8f, /*key=*/5));
    auto out = render_block(pad, 2, 4096);
    CHECK(*std::max_element(out[0].begin(), out[0].end()) == 0.0f);
    CHECK(out[1].back() == doctest::Approx(0.8f));
}

TEST_CASE("the audio thread never frees a clip") {
    // Freeing a whole key (up to ~230 MB) at the end of the crossfade made the
    // phone's output crackle.
    bool rendering = false;
    int freed = 0;
    int freed_while_rendering = 0;
    auto tracked = [&](int key) {
        auto source = make_clip(200000, 0.5f, 0.5f, key);
        return std::shared_ptr<const PadClip>(
            new PadClip(*source), [&](const PadClip* clip) {
                ++freed;
                if (rendering) ++freed_while_rendering;
                delete clip;
            });
    };
    {
        PadRenderer pad;
        PadConfig config;
        config.enabled = true;
        config.crossfade_seconds = 0.1f;
        auto play = [&](int key, int blocks) {
            config.key = key;
            pad.set_config(config);
            rendering = true;
            for (int i = 0; i < blocks; ++i) render_block(pad, 2, 480);
            rendering = false;
        };
        pad.set_clip(tracked(0));
        play(0, 10);
        // A whole crossfade.
        pad.set_clip(tracked(5));
        play(5, 20);
        CHECK(freed == 0);
        pad.collect_retired();
        CHECK(freed == 1);
        // Turned off mid-crossfade, and back on in another key from silence.
        pad.set_clip(tracked(7));
        play(7, 3);
        config.enabled = false;
        play(7, 10);
        pad.set_clip(tracked(9));
        config.enabled = true;
        play(9, 20);
        pad.collect_retired();
        CHECK(freed == 3);
    }
    CHECK(freed == 4);
    CHECK(freed_while_rendering == 0);
}

TEST_CASE("key swap preserves the playing position instead of replaying the attack") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    pad.set_config(cfg);

    pad.set_clip(make_clip(10000, 0.5f, 0.5f, /*key=*/0));
    for (int i = 0; i < 12; ++i) render_block(pad, 2, 256);

    // The incoming clip is silent for its first 1000 frames. Since the old
    // voice is already beyond frame 3000, a legato swap must enter its audible
    // body rather than returning to frame zero.
    pad.set_clip(make_attack_clip(10000, 1000, /*key=*/7));
    auto out = render_block(pad, 2, 720);
    CHECK(out[0].back() > 0.9f);
}

TEST_CASE("failed replacement keeps the current pad audible") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    pad.set_config(cfg);

    pad.set_clip(make_clip(10000, 0.6f, 0.6f));
    for (int i = 0; i < 12; ++i) render_block(pad, 2, 256);

    pad.set_clip(std::make_shared<PadClip>());
    auto out = render_block(pad, 2, 720);
    CHECK(max_abs(out[0]) > 0.5f);
}

TEST_CASE("configured fade-in ramps the level up over its duration") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    cfg.fade_in_seconds = 1.0f;  // 1 s soft entrance at 48 kHz = 48000 frames
    pad.set_config(cfg);
    pad.set_clip(make_clip(4096, 1.0f, 1.0f));

    // Halfway through a 1 s fade (~24000 frames) the gain should be roughly
    // half, i.e. clearly below full but well above zero — proving the entrance
    // is a slow ramp, not the near-instant 5 ms default.
    auto early = render_block(pad, 2, 512);
    CHECK(max_abs(early[0]) < 0.1f);  // still ramping up right after enable

    for (int i = 0; i < 46; ++i) render_block(pad, 2, 512);  // ~24k frames total
    auto mid = render_block(pad, 2, 512);
    CHECK(mid[0].back() > 0.35f);
    CHECK(mid[0].back() < 0.75f);

    // After the full second it reaches (near) unity.
    for (int i = 0; i < 60; ++i) render_block(pad, 2, 512);
    auto late = render_block(pad, 2, 512);
    CHECK(late[0].back() > 0.95f);
}

TEST_CASE("configured fade-out ramps the level down over its duration") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.fade_out_seconds = 1.0f;
    pad.set_config(cfg);
    pad.set_clip(make_clip(4096, 1.0f, 1.0f));

    // Settle at full level (no fade-in configured → fast default ramp).
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 512);
    CHECK(render_block(pad, 2, 512)[0].back() > 0.95f);

    // Disable: the level must ease down over ~1 s rather than cut instantly.
    cfg.enabled = false;
    pad.set_config(cfg);
    auto just_after = render_block(pad, 2, 512);
    CHECK(just_after[0].back() > 0.85f);  // barely moved right after disable

    for (int i = 0; i < 120; ++i) render_block(pad, 2, 512);  // > 1 s
    auto out = render_block(pad, 2, 512);
    CHECK(max_abs(out[0]) < 0.02f);  // fully faded to silence
}

TEST_CASE("transport gate silences the pad without clearing enabled") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    cfg.stop_with_transport = true;
    pad.set_config(cfg);
    pad.set_clip(make_clip(64, 1.0f, 1.0f));

    // Playing: the gate is open and the pad is audible.
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);
    CHECK(max_abs(render_block(pad, 2, 256)[0]) > 0.3f);

    // Transport stops → the gate closes and the pad fades to silence, but the
    // user's switch (what the UI shows) must stay on.
    pad.set_transport_gate(false);
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);
    CHECK(max_abs(render_block(pad, 2, 256)[0]) < 0.02f);
    CHECK(pad.config().enabled == true);
    CHECK(pad.stop_with_transport() == true);

    // Play again → it comes back on its own, no re-enable needed.
    pad.set_transport_gate(true);
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);
    CHECK(max_abs(render_block(pad, 2, 256)[0]) > 0.3f);
}

TEST_CASE("pad ignores the transport gate unless stop_with_transport is set") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    pad.set_config(cfg);  // stop_with_transport defaults to false
    pad.set_clip(make_clip(64, 1.0f, 1.0f));

    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);
    // The Mixer keeps the gate open in this mode, so the pad plays through a
    // stopped transport — the default decoupled behaviour.
    CHECK(pad.stop_with_transport() == false);
    CHECK(max_abs(render_block(pad, 2, 256)[0]) > 0.3f);
}

TEST_CASE("turning stop_with_transport off reopens a closed gate") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    cfg.stop_with_transport = true;
    pad.set_config(cfg);
    pad.set_clip(make_clip(64, 1.0f, 1.0f));

    // Silenced by a stopped transport…
    pad.set_transport_gate(false);
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);
    CHECK(max_abs(render_block(pad, 2, 256)[0]) < 0.02f);

    // …then the user unticks the option: the pad must not stay stuck silent.
    cfg.stop_with_transport = false;
    pad.set_config(cfg);
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256);
    CHECK(max_abs(render_block(pad, 2, 256)[0]) > 0.3f);
}

TEST_CASE("a pad enabled without a decoded clip stays silent") {
    // Pins the renderer half of the "pad is on, you hit play and nothing
    // sounds" report. set_config only publishes atomics — it never decodes.
    // With no clip installed the pad is correctly silent and says why, so the
    // caller MUST decode on a disabled->enabled transition. The desktop toggle
    // and the remote both do; the automation-cue path did not (it only decoded
    // when pad_id/pad_key changed), which is the actual defect.
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    pad.set_config(cfg);
    // No set_clip() — exactly the state a cue left behind when it enabled a pad
    // whose key had not changed.

    for (int i = 0; i < 8; ++i) render_block(pad, 2, 512);
    CHECK(max_abs(render_block(pad, 2, 512)[0]) == doctest::Approx(0.0f));
    CHECK(pad.diagnostics().enabled == true);      // the switch reads "on"...
    CHECK(pad.diagnostics().clip_loaded == false); // ...but there is nothing to play
    CHECK(std::string(pad.diagnostics().muted_reason) == "no_clip");

    // Once the clip finally arrives the pad sounds, with no further config push.
    pad.set_clip(make_clip(64, 1.0f, 1.0f));
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 512);
    CHECK(max_abs(render_block(pad, 2, 512)[0]) > 0.9f);
}

TEST_CASE("empty clip yields silence and a muted reason") {
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    pad.set_config(cfg);
    pad.set_clip(std::make_shared<PadClip>());  // empty

    auto out = render_block(pad, 2, 256);
    CHECK(max_abs(out[0]) == doctest::Approx(0.0f));
    CHECK(pad.diagnostics().clip_loaded == false);
}

TEST_CASE("pad source signature tracks the key file the loader would decode") {
    namespace fs = std::filesystem;
    const fs::path root = fs::temp_directory_path() / "lt_pad_signature_test";
    std::error_code ec;
    fs::remove_all(root, ec);
    fs::create_directories(root / "warm");
    const std::string dir = root.string();

    // No file for the key: nothing to compare, the engine always decodes.
    CHECK(pad_clip_source_signature(dir, "warm", 0).empty());
    CHECK(pad_clip_source_signature(dir, "missing", 0).empty());

    auto write = [&](const char* name, std::size_t bytes) {
        std::ofstream out(root / "warm" / name, std::ios::binary | std::ios::trunc);
        out << std::string(bytes, 'x');
    };
    write("C.mp3", 10);
    const std::string mp3 = pad_clip_source_signature(dir, "warm", 0);
    CHECK_FALSE(mp3.empty());
    CHECK(pad_clip_source_signature(dir, "warm", 0) == mp3);  // stable
    CHECK(pad_clip_source_signature(dir, "warm", 1).empty());  // other key

    // A re-download / re-assigned key changes it, so a stale clip is not kept.
    write("C.mp3", 20);
    CHECK(pad_clip_source_signature(dir, "warm", 0) != mp3);

    // The WAV the download installs wins over the compressed source.
    write("C.wav", 30);
    CHECK(pad_clip_source_signature(dir, "warm", 0).find("C.wav") != std::string::npos);

    fs::remove_all(root, ec);
}

TEST_CASE("a clip at another rate is played at its own speed, interpolated") {
    // The clip stays at its file's rate (no offline resample at load): a 24 kHz
    // clip on a 48 kHz device must advance half a clip frame per output frame.
    PadRenderer pad;
    PadConfig cfg;
    cfg.enabled = true;
    cfg.volume = 1.0f;
    cfg.output_route = "master";
    pad.set_config(cfg);

    constexpr int kFrames = 48000;  // 2 s at 24 kHz
    auto clip = std::make_shared<PadClip>();
    clip->channels = 2;
    clip->sample_rate = 24000.0;
    clip->samples.resize(static_cast<std::size_t>(kFrames) * 2);
    for (int f = 0; f < kFrames; ++f) {
        clip->samples[static_cast<std::size_t>(f) * 2] = static_cast<float>(f) / kFrames;
        clip->samples[static_cast<std::size_t>(f) * 2 + 1] = 0.5f;
    }
    pad.set_clip(clip);

    // Settle the gain ramp and the first fade-in: 8 x 256 output frames.
    for (int i = 0; i < 8; ++i) render_block(pad, 2, 256, 48000.0);
    auto out = render_block(pad, 2, 256, 48000.0);

    // 2048 output frames in → clip frame 1024, i.e. value 1024 / kFrames.
    CHECK(out[0][0] == doctest::Approx(1024.0f / kFrames).epsilon(0.001));
    // Each output frame moves half a clip frame, and the in-between frames are
    // interpolated rather than held (a linear ramp stays linear).
    for (int i = 1; i < 256; ++i) {
        CHECK(out[0][i] - out[0][i - 1] ==
              doctest::Approx(0.5f / kFrames).epsilon(0.01));
    }
    CHECK(out[1][100] == doctest::Approx(0.5f).epsilon(0.001));
}

TEST_CASE("pad key load time on a real pack (LT_PAD_BENCH_DIR)") {
    // Manual measurement: set LT_PAD_BENCH_DIR to an installed pads folder and
    // LT_PAD_BENCH_ID to a pack in it. Skipped otherwise.
    const char* dir = std::getenv("LT_PAD_BENCH_DIR");
    const char* id = std::getenv("LT_PAD_BENCH_ID");
    if (!dir || !id) return;
    const auto start = std::chrono::steady_clock::now();
    auto clip = load_pad_clip(dir, id, 0, 48000);
    const double ms = std::chrono::duration<double, std::milli>(
        std::chrono::steady_clock::now() - start).count();
    REQUIRE(clip);
    CHECK_FALSE(clip->empty());
    MESSAGE("pad key load: " << ms << " ms, " << clip->sample_rate << " Hz, "
            << clip->samples.size() / 2 << " frames");
}
