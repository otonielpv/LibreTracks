// Numbers whose stress is not on the first syllable ("chotyry"): the clip starts
// ahead of its beat so that the marked sample, not the first one, lands on it.
#include <doctest/doctest.h>
#include <lt_engine/render/voice_guide_renderer.h>
#include <lt_engine/session/session.h>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <memory>
#include <string>
#include <vector>

using namespace lt;

namespace {

namespace fs = std::filesystem;
constexpr int kSampleRate = 48000;
constexpr int kPickup = 7200;   // 150 ms before the beat
constexpr float kGain = VoiceGuideRenderer::kClipGain;

// 120 BPM, 4/4: a beat every 0.5 s.
Session make_session() {
    Session session;
    session.sample_rate = kSampleRate;
    Song song;
    song.id = "song";
    song.end_frame = static_cast<Frame>(kSampleRate) * 16;
    song.bpm = 120.0;
    song.beats_per_bar = 4;
    song.beat_unit = 4;
    session.songs.push_back(song);
    return session;
}

void add_marker(Session& session, MarkerKind kind, double seconds, int variant = 0) {
    Marker marker;
    marker.id = "m" + std::to_string(session.songs[0].markers.size());
    marker.kind = kind;
    marker.variant = variant;
    marker.frame = static_cast<Frame>(std::llround(seconds * kSampleRate));
    session.songs[0].markers.push_back(marker);
}

// A number with an unstressed start at 0.2 and the stressed part at 0.8.
VoiceGuideClip number_with_pickup() {
    VoiceGuideClip clip;
    clip.samples.assign(kPickup, 0.2f);
    clip.samples.insert(clip.samples.end(), 2400, 0.8f);
    clip.beat_offset = kPickup;
    return clip;
}

// Sections at 0.5, plain numbers at 0.1, all 10 ms long.
std::shared_ptr<VoiceGuideClipBank> make_bank(int number_with_offset) {
    auto bank = std::make_shared<VoiceGuideClipBank>();
    bank->sample_rate = kSampleRate;
    for (auto& section : bank->sections) section.base.samples.assign(480, 0.5f);
    for (auto& count : bank->counts) count.samples.assign(480, 0.1f);
    bank->counts[static_cast<std::size_t>(number_with_offset)] = number_with_pickup();
    return bank;
}

struct Rendered {
    std::vector<float> samples;   // from `from` on
    VoiceGuideDiagnostics diagnostics;
    Frame from = 0;
    float at(double seconds, int offset = 0) const {
        const Frame frame = static_cast<Frame>(std::llround(seconds * kSampleRate)) + offset;
        return samples[static_cast<std::size_t>(frame - from)] / kGain;
    }
};

Rendered render(std::shared_ptr<VoiceGuideClipBank> bank, const Session& session,
                double from_seconds = 0.0, bool count_in = true,
                VoiceGuideTarget jump = {}) {
    constexpr int kBlock = 512;
    VoiceGuideRenderer renderer;
    renderer.set_clip_bank(std::move(bank));
    renderer.set_config({true, 1.0f, "master", 1, count_in});
    // Let the output gain settle before the part under test.
    std::vector<float> left(kBlock), right(kBlock);
    float* out[2] = {left.data(), right.data()};
    const Session silent = make_session();
    for (int i = 0; i < 20; ++i)
        renderer.render(out, 2, kBlock, kSampleRate, i * kBlock, &silent);

    Rendered result;
    result.from = static_cast<Frame>(std::llround(from_seconds * kSampleRate));
    for (Frame at = result.from; at < 6 * kSampleRate; at += kBlock) {
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
        renderer.render(out, 2, kBlock, kSampleRate, at, &session, jump);
        result.samples.insert(result.samples.end(), left.begin(), left.end());
    }
    result.diagnostics = renderer.diagnostics();
    return result;
}

struct TempPack {
    fs::path root = fs::temp_directory_path()
        / ("lt_beat_offset_" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    TempPack() { fs::create_directories(root / "xx" / "counts"); }
    ~TempPack() { std::error_code ec; fs::remove_all(root, ec); }

    // 16-bit mono WAV, with a cue marker after the audio unless cue_frame < 0.
    void write_count(int number, int rate, const std::vector<std::int16_t>& pcm, int cue_frame) const {
        std::ofstream out(root / "xx" / "counts" / (std::to_string(number) + ".wav"), std::ios::binary);
        auto u32 = [&](std::uint32_t v) { out.write(reinterpret_cast<const char*>(&v), 4); };
        auto u16 = [&](std::uint16_t v) { out.write(reinterpret_cast<const char*>(&v), 2); };
        const auto data_bytes = static_cast<std::uint32_t>(pcm.size() * 2);
        out.write("RIFF", 4);
        u32(36 + data_bytes + (cue_frame >= 0 ? 36 : 0));
        out.write("WAVEfmt ", 8);
        u32(16); u16(1); u16(1); u32(static_cast<std::uint32_t>(rate));
        u32(static_cast<std::uint32_t>(rate) * 2); u16(2); u16(16);
        out.write("data", 4);
        u32(data_bytes);
        out.write(reinterpret_cast<const char*>(pcm.data()), data_bytes);
        if (cue_frame < 0) return;
        out.write("cue ", 4);
        u32(28); u32(1);
        u32(1); u32(static_cast<std::uint32_t>(cue_frame));
        out.write("data", 4);
        u32(0); u32(0); u32(static_cast<std::uint32_t>(cue_frame));
    }
    std::shared_ptr<VoiceGuideClipBank> load(int rate) const {
        return load_voice_guide_bank(root.generic_string(), "xx", rate);
    }
};

} // namespace

TEST_CASE("beat offset: the stressed part of a counted number lands on the beat") {
    auto session = make_session();
    add_marker(session, MarkerKind::Chorus, 4.0);   // counts at 2.0, 2.5, 3.0, 3.5
    const auto out = render(make_bank(4), session);

    CHECK(out.at(3.5, 20) == doctest::Approx(0.8f).epsilon(0.02));
    CHECK(out.at(3.5, -20) == doctest::Approx(0.2f).epsilon(0.02));
    CHECK(out.at(3.5, -kPickup + 20) == doctest::Approx(0.2f).epsilon(0.02));
    CHECK(out.at(3.5, -kPickup - 20) == doctest::Approx(0.0f));
    // The plain numbers stay on their beats, and each is said once.
    CHECK(out.at(3.0, 20) == doctest::Approx(0.1f).epsilon(0.02));
    CHECK(out.at(3.0, -20) == doctest::Approx(0.0f));
    CHECK(out.diagnostics.counts_fired == 4);
}

TEST_CASE("beat offset: playback started on the beat says the number from its stress") {
    auto session = make_session();
    add_marker(session, MarkerKind::Chorus, 4.0);
    const auto out = render(make_bank(4), session, 3.5);

    CHECK(out.at(3.5, 20) == doctest::Approx(0.8f).epsilon(0.02));
    CHECK(out.diagnostics.counts_fired == 1);
}

TEST_CASE("beat offset: the section name ends before a first number that starts early") {
    auto session = make_session();
    add_marker(session, MarkerKind::Chorus, 4.0);
    const auto out = render(make_bank(1), session);

    CHECK(out.at(2.0, 20) == doctest::Approx(0.8f).epsilon(0.02));
    CHECK(out.at(2.0, -kPickup + 20) == doctest::Approx(0.2f).epsilon(0.02));
    CHECK(out.at(2.0, -kPickup - 20) == doctest::Approx(0.5f).epsilon(0.02));
    CHECK(out.diagnostics.counts_fired == 4);
}

TEST_CASE("beat offset: a number starting under the section name is left out") {
    auto session = make_session();
    add_marker(session, MarkerKind::Chorus, 2.0);   // counts at 0.0, 0.5, 1.0, 1.5
    auto bank = make_bank(4);
    bank->sections[static_cast<std::size_t>(MarkerKind::Chorus)].base.samples.assign(
        static_cast<std::size_t>(kSampleRate * 1.4), 0.5f);
    const auto out = render(bank, session);

    CHECK(out.at(1.4, -20) == doctest::Approx(0.5f).epsilon(0.02));
    CHECK(out.at(1.5, 20) == doctest::Approx(0.0f));
    CHECK(out.diagnostics.counts_fired == 0);
}

TEST_CASE("beat offset: a count marker lands its stressed part on its own beat") {
    auto session = make_session();
    add_marker(session, MarkerKind::Count, 2.0, 4);
    const auto out = render(make_bank(4), session);

    CHECK(out.at(2.0, 20) == doctest::Approx(0.8f).epsilon(0.02));
    CHECK(out.at(2.0, -kPickup + 20) == doctest::Approx(0.2f).epsilon(0.02));
    CHECK(out.diagnostics.announcements_fired == 1);

    const auto from_beat = render(make_bank(4), session, 2.0);
    CHECK(from_beat.at(2.0, 20) == doctest::Approx(0.8f).epsilon(0.02));
    CHECK(from_beat.diagnostics.announcements_fired == 1);
}

TEST_CASE("beat offset: it is read from the WAV's cue marker, in samples of the trimmed clip") {
    TempPack pack;
    // 100 ms of silence, 100 ms quiet, then loud from 200 ms on: marked there.
    std::vector<std::int16_t> pcm(24000, 0);
    for (std::size_t i = 4800; i < 19200; ++i)
        pcm[i] = static_cast<std::int16_t>((i < 9600 ? 6000 : 24000) * ((i / 24) % 2 ? 1 : -1));
    pack.write_count(3, kSampleRate, pcm, -1);
    pack.write_count(4, kSampleRate, pcm, 9600);

    for (int rate : {48000, 44100}) {
        CAPTURE(rate);
        auto bank = pack.load(rate);
        REQUIRE(static_cast<bool>(bank));
        const auto& four = bank->counts[4];
        // The trim keeps 10 ms ahead of the sound: 110 ms from there to the mark.
        CHECK(std::abs(four.beat_offset - rate * 110 / 1000) <= rate / 1000);
        const auto level = [&](int offset) {
            float peak = 0.0f;
            for (int i = 0; i < rate / 100; ++i)
                peak = std::max(peak, std::abs(four.samples[static_cast<std::size_t>(four.beat_offset + offset + i)]));
            return peak;
        };
        CHECK(level(rate / 200) > 0.6f);
        CHECK(level(-rate / 50) < 0.3f);
        CHECK(bank->counts[3].beat_offset == 0);
    }
}

TEST_CASE("beat offset: a count marker past a pending jump does not start before it") {
    auto session = make_session();
    add_marker(session, MarkerKind::Count, 2.0, 4);
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = 2 * kSampleRate;   // the loop wraps right on the marker
    jump.destination_frame = kSampleRate / 2;
    jump.kind = MarkerKind::Custom;
    const auto out = render(make_bank(4), session, 0.0, /*count_in=*/false, jump);

    CHECK(out.at(2.0, -kPickup + 20) == doctest::Approx(0.0f));
}

TEST_CASE("beat offset: the cue marker is read from a path with accents") {
    TempPack pack;
    std::vector<std::int16_t> pcm(24000, 0);
    for (std::size_t i = 4800; i < 19200; ++i)
        pcm[i] = static_cast<std::int16_t>((i < 9600 ? 6000 : 24000) * ((i / 24) % 2 ? 1 : -1));
    pack.write_count(4, kSampleRate, pcm, 9600);
    const std::string utf8 = pack.root.generic_string() + "_Jos\xC3\xA9";
    const fs::path accented = fs::u8path(utf8);
    fs::copy(pack.root, accented, fs::copy_options::recursive);
    auto bank = load_voice_guide_bank(utf8, "xx", kSampleRate);
    std::error_code ec; fs::remove_all(accented, ec);
    REQUIRE(static_cast<bool>(bank));
    CHECK(bank->counts[4].samples.size() > 0);
    CHECK(bank->counts[4].beat_offset > 0);
}
