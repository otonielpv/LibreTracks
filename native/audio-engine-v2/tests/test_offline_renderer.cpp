#include <doctest/doctest.h>

#include "test_audio_fixtures.h"

#include <lt_engine/render/mixer.h>
#include <lt_engine/render/offline_renderer.h>
#include <lt_engine/render/track_eq.h>
#include <lt_engine/session/session_adapter.h>
#include <lt_engine/scheduler/jump_scheduler.h>
#include <lt_engine/transport/transport_clock.h>
#include <lt_engine/sources/audio_decoder.h>
#include <lt_engine/sources/source_manager.h>

#include <nlohmann/json.hpp>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <thread>
#include <vector>

// Plan track-eq 04-C3: hash del render offline anterior al paso.
#define LT_OFFLINE_EQ_BASELINE_HASH 4235357221005358289ull  // render de 359536da

using namespace lt;
using json = nlohmann::json;

namespace {

namespace fs = std::filesystem;

// Fresh scratch folder per test, removed on scope exit.
struct TempDir {
    fs::path path;
    TempDir() {
        path = fs::temp_directory_path() /
            ("lt_offline_render_" +
             std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
        fs::create_directories(path);
    }
    ~TempDir() {
        std::error_code ec;
        fs::remove_all(path, ec);
    }
    std::string file(const std::string& name) const {
        std::string s = (path / name).string();
        std::replace(s.begin(), s.end(), '\\', '/');
        return s;
    }
};

// Minimal 32-bit float WAV writer for fixtures.
void write_float_wav(const std::string& path, const std::vector<float>& interleaved,
                     int channels, int sample_rate) {
    std::ofstream out(path, std::ios::binary);
    auto u32 = [&](std::uint32_t v) { out.write(reinterpret_cast<const char*>(&v), 4); };
    auto u16 = [&](std::uint16_t v) { out.write(reinterpret_cast<const char*>(&v), 2); };
    const auto data_bytes = static_cast<std::uint32_t>(interleaved.size() * 4);
    out.write("RIFF", 4);
    u32(36 + data_bytes);
    out.write("WAVEfmt ", 8);
    u32(16);
    u16(3);
    u16(static_cast<std::uint16_t>(channels));
    u32(static_cast<std::uint32_t>(sample_rate));
    u32(static_cast<std::uint32_t>(sample_rate * channels * 4));
    u16(static_cast<std::uint16_t>(channels * 4));
    u16(32);
    out.write("data", 4);
    u32(data_bytes);
    out.write(reinterpret_cast<const char*>(interleaved.data()), data_bytes);
}

std::vector<float> stereo_sine_at(Frame frames, double hz, int sample_rate) {
    std::vector<float> out(static_cast<std::size_t>(frames) * 2);
    for (Frame f = 0; f < frames; ++f) {
        const float v = 0.5f * static_cast<float>(
            std::sin(2.0 * 3.14159265358979323846 * hz * static_cast<double>(f) / sample_rate));
        out[static_cast<std::size_t>(f) * 2] = v;
        out[static_cast<std::size_t>(f) * 2 + 1] = v;
    }
    return out;
}

std::vector<float> constant_stereo(Frame frames, float value) {
    return std::vector<float>(static_cast<std::size_t>(frames) * 2, value);
}

struct Decoded {
    int channels = 0;
    int sample_rate = 0;
    std::vector<float> interleaved;
    Frame frames() const { return channels ? static_cast<Frame>(interleaved.size()) / channels : 0; }
    float at(Frame frame, int channel) const {
        return interleaved[static_cast<std::size_t>(frame * channels + channel)];
    }
};

Decoded read_wav(const std::string& path) {
    Decoded d;
    auto decoder = make_decoder(path);
    REQUIRE(static_cast<bool>(decoder));
    REQUIRE(decoder->open(path).is_ok());
    const auto info = decoder->info();
    d.channels = info.channel_count;
    d.sample_rate = info.original_sample_rate;
    std::vector<float> chunk(4096 * static_cast<std::size_t>(std::max(1, d.channels)));
    while (true) {
        const int got = decoder->read_frames(chunk.data(), 4096);
        if (got <= 0) break;
        d.interleaved.insert(d.interleaved.end(), chunk.begin(),
                             chunk.begin() + static_cast<std::ptrdiff_t>(got) * d.channels);
    }
    decoder->close();
    return d;
}

json clip_json(const std::string& id, const std::string& track_id, const std::string& file,
               double start, double duration) {
    return {{"id", id}, {"trackId", track_id}, {"filePath", file},
            {"timelineStartSeconds", start}, {"sourceStartSeconds", 0.0},
            {"durationSeconds", duration}, {"gain", 1.0}};
}

json track_json(const std::string& id, double gain = 1.0, double pan = 0.0) {
    return {{"id", id}, {"name", id}, {"kind", "audio"}, {"gain", gain}, {"pan", pan}};
}

json song_json(json tracks, json clips, json regions = json::array()) {
    return {{"id", "song"}, {"title", "Song"}, {"bpm", 120.0}, {"timeSignature", "4/4"},
            {"durationSeconds", 10.0}, {"tracks", std::move(tracks)},
            {"clips", std::move(clips)}, {"regions", std::move(regions)}};
}

OfflineRenderRequest base_request(const json& song, double start, double end) {
    OfflineRenderRequest req;
    req.project_json = song.dump();
    req.sample_rate = 48000;
    req.start_seconds = start;
    req.end_seconds = end;
    req.format = OfflineSampleFormat::Float32;
    return req;
}

} // namespace

TEST_CASE("offline render mixes only the chosen tracks, with their gain and pan") {
    TempDir dir;
    const std::string a = dir.file("a.wav");
    const std::string b = dir.file("b.wav");
    write_float_wav(a, constant_stereo(48000, 0.1f), 2, 48000);
    write_float_wav(b, constant_stereo(48000, 0.2f), 2, 48000);
    const json song = song_json(
        json::array({track_json("ta", 0.5), track_json("tb", 1.0, -1.0)}),
        json::array({clip_json("ca", "ta", a, 0.5, 1.0), clip_json("cb", "tb", b, 0.5, 1.0)}));

    SUBCASE("one track: the other is absent, onset lands on the clip start") {
        auto req = base_request(song, 0.0, 2.0);
        req.outputs.push_back({dir.file("mix.wav"), {"ta"}});
        auto result = render_offline(req);
        REQUIRE_MESSAGE(result.is_ok(), (result.is_err() ? result.error() : ""));
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(out.channels == 2);
        CHECK(out.sample_rate == 48000);
        CHECK(out.frames() == 96000);
        CHECK(out.at(23999, 0) == doctest::Approx(0.0f));
        CHECK(out.at(24000, 0) == doctest::Approx(0.05f));   // 0.1 x track gain 0.5
        CHECK(out.at(24000, 1) == doctest::Approx(0.05f));
        CHECK(out.at(72000, 0) == doctest::Approx(0.0f));    // clip ended at 1.5 s
    }

    SUBCASE("both tracks sum, and a hard-left pan empties the right side") {
        auto req = base_request(song, 0.0, 2.0);
        req.outputs.push_back({dir.file("mix.wav"), {"ta", "tb"}});
        REQUIRE(render_offline(req).is_ok());
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(out.at(30000, 0) == doctest::Approx(0.25f));   // 0.05 + 0.2
        CHECK(out.at(30000, 1) == doctest::Approx(0.05f));   // tb panned hard left
    }

    SUBCASE("render track balance applies independently of mixer pan") {
        auto req = base_request(song, 0.0, 2.0);
        req.tracks_pan = 1.0f;
        req.outputs.push_back({dir.file("mix.wav"), {"ta"}});
        REQUIRE(render_offline(req).is_ok());
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(out.at(30000, 0) == doctest::Approx(0.0f));
        CHECK(out.at(30000, 1) == doctest::Approx(0.05f));
    }

    SUBCASE("raw stems ignore the mixer and write one file per track") {
        auto req = base_request(song, 0.0, 2.0);
        req.apply_mixer = false;
        req.outputs.push_back({dir.file("ta.wav"), {"ta"}});
        req.outputs.push_back({dir.file("tb.wav"), {"tb"}});
        auto result = render_offline(req);
        REQUIRE(result.is_ok());
        CHECK(result.unwrap().files.size() == 2);
        CHECK(read_wav(dir.file("ta.wav")).at(30000, 0) == doctest::Approx(0.1f));
        const auto tb = read_wav(dir.file("tb.wav"));
        CHECK(tb.at(30000, 0) == doctest::Approx(0.2f));
        CHECK(tb.at(30000, 1) == doctest::Approx(0.2f));
    }

    SUBCASE("a range starting inside the clip renders from that point") {
        auto req = base_request(song, 1.0, 1.25);
        req.outputs.push_back({dir.file("mix.wav"), {"ta"}});
        REQUIRE(render_offline(req).is_ok());
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(out.frames() == 12000);
        CHECK(out.at(0, 0) == doctest::Approx(0.05f));
    }

    SUBCASE("normalize brings the peak to the requested ceiling") {
        auto req = base_request(song, 0.0, 2.0);
        req.normalize = true;
        req.normalize_peak_db = -6.0;
        req.outputs.push_back({dir.file("mix.wav"), {"ta"}});
        REQUIRE(render_offline(req).is_ok());
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(out.at(30000, 0) == doctest::Approx(std::pow(10.0, -6.0 / 20.0)).epsilon(1e-4));
    }

    SUBCASE("mono output folds L and R") {
        auto req = base_request(song, 0.0, 2.0);
        req.channels = 1;
        req.outputs.push_back({dir.file("mix.wav"), {"ta", "tb"}});
        REQUIRE(render_offline(req).is_ok());
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(out.channels == 1);
        CHECK(out.at(30000, 0) == doctest::Approx(0.5f * (0.25f + 0.05f)));
    }

    SUBCASE("16-bit PCM quantises to the nearest step") {
        auto req = base_request(song, 0.0, 2.0);
        req.format = OfflineSampleFormat::Pcm16;
        req.dither = false;
        req.outputs.push_back({dir.file("mix.wav"), {"ta"}});
        REQUIRE(render_offline(req).is_ok());
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(fs::file_size(dir.file("mix.wav")) == 44u + 96000u * 2u * 2u);
        CHECK(out.at(30000, 0) == doctest::Approx(0.05f).epsilon(1e-3));
    }

    SUBCASE("unknown track ids are rejected before anything is written") {
        auto req = base_request(song, 0.0, 2.0);
        req.outputs.push_back({dir.file("mix.wav"), {"nope"}});
        CHECK(render_offline(req).is_err());
        CHECK_FALSE(fs::exists(dir.file("mix.wav")));
    }

    SUBCASE("cancelling stops and leaves no file behind") {
        auto req = base_request(song, 0.0, 2.0);
        req.outputs.push_back({dir.file("ta.wav"), {"ta"}});
        req.outputs.push_back({dir.file("tb.wav"), {"tb"}});
        int calls = 0;
        auto result = render_offline(req, [&](double fraction) {
            ++calls;
            return fraction < 0.6;   // let the first file finish, stop in the second
        });
        REQUIRE(result.is_err());
        CHECK(result.error() == "cancelled");
        CHECK(calls > 0);
        CHECK_FALSE(fs::exists(dir.file("ta.wav")));
        CHECK_FALSE(fs::exists(dir.file("tb.wav")));
    }
}

// Un estereo con un lado en silencio se respeta (no salta al centro) y un mono
// suena por los dos lados y lo mueve el paneo: la decision es por numero de
// canales de la fuente, igual que en la reproduccion.
TEST_CASE("offline render: stereo keeps a silent side, mono plays on both") {
    TempDir dir;
    const std::string left_only = dir.file("left_only.wav");
    const std::string mono = dir.file("mono.wav");
    std::vector<float> lo(static_cast<std::size_t>(48000) * 2, 0.0f);
    for (std::size_t f = 0; f < 48000; ++f) lo[f * 2] = 0.2f;
    write_float_wav(left_only, lo, 2, 48000);
    write_float_wav(mono, std::vector<float>(48000, 0.3f), 1, 48000);

    SUBCASE("stereo with the right side silent stays on the left") {
        const json song = song_json(json::array({track_json("t")}),
                                    json::array({clip_json("c", "t", left_only, 0.0, 1.0)}));
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"t"}});
        REQUIRE(render_offline(req).is_ok());
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(out.at(24000, 0) == doctest::Approx(0.2f));
        CHECK(out.at(24000, 1) == doctest::Approx(0.0f));
    }

    SUBCASE("mono plays on both sides, and the pan moves it") {
        const json song = song_json(
            json::array({track_json("c", 1.0, 0.0), track_json("r", 1.0, 1.0)}),
            json::array({clip_json("cc", "c", mono, 0.0, 1.0),
                         clip_json("cr", "r", mono, 0.0, 1.0)}));
        auto centred = base_request(song, 0.0, 1.0);
        centred.outputs.push_back({dir.file("centred.wav"), {"c"}});
        REQUIRE(render_offline(centred).is_ok());
        const auto c = read_wav(dir.file("centred.wav"));
        CHECK(c.at(24000, 0) == doctest::Approx(0.3f));
        CHECK(c.at(24000, 1) == doctest::Approx(0.3f));

        auto right = base_request(song, 0.0, 1.0);
        right.outputs.push_back({dir.file("right.wav"), {"r"}});
        REQUIRE(render_offline(right).is_ok());
        const auto r = read_wav(dir.file("right.wav"));
        CHECK(r.at(24000, 0) == doctest::Approx(0.0f));
        CHECK(r.at(24000, 1) == doctest::Approx(0.3f));
    }
}

TEST_CASE("offline render: el modo de canal suena igual que en directo") {
    // L = 0.2 y R = 0.6 constantes: la misma tabla que "modo de canal: la
    // mezcla en directo da la tabla del diseno" en test_mixer_realtime_controls.
    TempDir dir;
    const std::string file = dir.file("lr.wav");
    std::vector<float> lr(static_cast<std::size_t>(48000) * 2);
    for (std::size_t f = 0; f < 48000; ++f) {
        lr[f * 2] = 0.2f;
        lr[f * 2 + 1] = 0.6f;
    }
    write_float_wav(file, lr, 2, 48000);
    struct Row { const char* mode; float l, r; };
    for (const Row row : {Row{"stereo", 0.2f, 0.6f}, Row{"mono", 0.4f, 0.4f},
                          Row{"left", 0.2f, 0.2f}, Row{"right", 0.6f, 0.6f}}) {
        CAPTURE(row.mode);
        json track = track_json("t");
        track["channelMode"] = row.mode;
        const json song = song_json(json::array({track}),
                                    json::array({clip_json("c", "t", file, 0.0, 1.0)}));
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"t"}});
        REQUIRE(render_offline(req).is_ok());
        const auto out = read_wav(dir.file("mix.wav"));
        CHECK(out.at(24000, 0) == doctest::Approx(row.l));
        CHECK(out.at(24000, 1) == doctest::Approx(row.r));
    }
}

TEST_CASE("offline render: sin apply_mixer el modo de canal se aplica igual") {
    // Lo que pide el analisis de cancion: apply_mixer=false y channels=1. Una
    // pista en Solo derecho con L = seno A y R = seno B tiene que dar solo B,
    // a la amplitud de B; ganancia, paneo y fundido siguen sin aplicarse.
    TempDir dir;
    const std::string file = dir.file("ab.wav");
    std::vector<float> ab(static_cast<std::size_t>(48000) * 2);
    for (std::size_t f = 0; f < 48000; ++f) {
        const double t = static_cast<double>(f) / 48000.0;
        ab[f * 2] = 0.5f * static_cast<float>(std::sin(2.0 * 3.14159265358979 * 440.0 * t));
        ab[f * 2 + 1] = 0.25f * static_cast<float>(std::sin(2.0 * 3.14159265358979 * 660.0 * t));
    }
    write_float_wav(file, ab, 2, 48000);
    const auto render = [&](const char* mode, double gain, double pan) {
        json track = track_json("t", gain, pan);
        track["channelMode"] = mode;
        const json song = song_json(json::array({track}),
                                    json::array({clip_json("c", "t", file, 0.0, 1.0)}));
        auto req = base_request(song, 0.0, 1.0);
        req.apply_mixer = false;
        req.channels = 1;
        req.outputs.push_back({dir.file(std::string(mode) + ".wav"), {"t"}});
        REQUIRE(render_offline(req).is_ok());
        return read_wav(dir.file(std::string(mode) + ".wav"));
    };

    SUBCASE("Right a mono = solo el derecho") {
        const auto out = render("right", 0.3, -1.0);
        REQUIRE(out.channels == 1);
        for (Frame f = 1000; f < 1100; ++f)
            CHECK(out.at(f, 0) == doctest::Approx(ab[static_cast<std::size_t>(f) * 2 + 1]).epsilon(1e-4));
    }
    SUBCASE("Left a mono = solo el izquierdo") {
        const auto out = render("left", 0.3, 1.0);
        for (Frame f = 1000; f < 1100; ++f)
            CHECK(out.at(f, 0) == doctest::Approx(ab[static_cast<std::size_t>(f) * 2]).epsilon(1e-4));
    }
    SUBCASE("Stereo a mono sigue siendo (L+R)/2, sin ganancia ni paneo") {
        const auto out = render("stereo", 0.3, 1.0);
        for (Frame f = 1000; f < 1100; ++f) {
            const auto i = static_cast<std::size_t>(f) * 2;
            CHECK(out.at(f, 0) == doctest::Approx(0.5f * (ab[i] + ab[i + 1])).epsilon(1e-4));
        }
    }
}

TEST_CASE("offline render: a folder expands to its tracks and carries its gain") {
    TempDir dir;
    const std::string a = dir.file("a.wav");
    write_float_wav(a, constant_stereo(48000, 0.4f), 2, 48000);
    json folder = {{"id", "f"}, {"name", "Folder"}, {"kind", "folder"}, {"gain", 0.5}};
    json child = track_json("child");
    child["parentTrackId"] = "f";
    const json song = song_json(json::array({folder, child}),
                                json::array({clip_json("c", "child", a, 0.0, 1.0)}));
    auto req = base_request(song, 0.0, 1.0);
    req.outputs.push_back({dir.file("mix.wav"), {"f"}});
    REQUIRE(render_offline(req).is_ok());
    CHECK(read_wav(dir.file("mix.wav")).at(1000, 0) == doctest::Approx(0.2f));
}

TEST_CASE("offline render reports a missing file and renders the rest") {
    TempDir dir;
    const std::string a = dir.file("a.wav");
    write_float_wav(a, constant_stereo(48000, 0.1f), 2, 48000);
    const json song = song_json(
        json::array({track_json("ta"), track_json("tb")}),
        json::array({clip_json("ca", "ta", a, 0.0, 1.0),
                     clip_json("cb", "tb", dir.file("gone.wav"), 0.0, 1.0)}));
    auto req = base_request(song, 0.0, 1.0);
    req.outputs.push_back({dir.file("mix.wav"), {"ta", "tb"}});
    auto result = render_offline(req);
    REQUIRE(result.is_ok());
    CHECK(result.unwrap().missing_clips == 1);
    CHECK(read_wav(dir.file("mix.wav")).at(1000, 0) == doctest::Approx(0.1f));
}

// Points the engine's PCM cache at a scratch folder for one test.
struct ScopedCacheDir {
    explicit ScopedCacheDir(const std::string& dir) {
#ifdef _WIN32
        _putenv_s("LIBRETRACKS_CACHE_DIR", dir.c_str());
#else
        setenv("LIBRETRACKS_CACHE_DIR", dir.c_str(), 1);
#endif
    }
    ~ScopedCacheDir() {
#ifdef _WIN32
        _putenv_s("LIBRETRACKS_CACHE_DIR", "");
#else
        unsetenv("LIBRETRACKS_CACHE_DIR");
#endif
    }
};

TEST_CASE("offline render reads the engine's PCM cache instead of decoding again") {
    // The cache holds a different value than the original on purpose: the
    // output says which of the two was read.
    TempDir dir;
    ScopedCacheDir cache(dir.file("cache"));
    const std::string original = dir.file("a.mp3.wav");
    write_float_wav(original, constant_stereo(48000, 0.1f), 2, 48000);
    const std::string cached = pcm_cache_file_for(original, original, 48000);
    fs::create_directories(fs::path(cached).parent_path());
    const json song = song_json(json::array({track_json("t")}),
                                json::array({clip_json("c", "t", original, 0.0, 1.0)}));

    SUBCASE("a complete conversion is used") {
        write_float_wav(cached, constant_stereo(48000, 0.3f), 2, 48000);
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"t"}});
        REQUIRE(render_offline(req).is_ok());
        CHECK(read_wav(dir.file("mix.wav")).at(1000, 0) == doctest::Approx(0.3f));
    }

    SUBCASE("a conversion shorter than the clip is still used, as playback does") {
        // An MP3's decoded length is a few frames off the length the project
        // recorded; rejecting that is what made the cache miss on Android.
        write_float_wav(cached, constant_stereo(47000, 0.3f), 2, 48000);
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"t"}});
        REQUIRE(render_offline(req).is_ok());
        CHECK(read_wav(dir.file("mix.wav")).at(1000, 0) == doctest::Approx(0.3f));
    }

    SUBCASE("an empty conversion (write not finalised) is ignored") {
        write_float_wav(cached, {}, 2, 48000);
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"t"}});
        REQUIRE(render_offline(req).is_ok());
        CHECK(read_wav(dir.file("mix.wav")).at(1000, 0) == doctest::Approx(0.1f));
    }

    SUBCASE("a conversion at another rate is ignored") {
        write_float_wav(cached, constant_stereo(44100, 0.3f), 2, 44100);
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"t"}});
        REQUIRE(render_offline(req).is_ok());
        CHECK(read_wav(dir.file("mix.wav")).at(1000, 0) == doctest::Approx(0.1f));
    }
}

TEST_CASE("offline render resamples a 44.1 kHz source to the output rate") {
    TempDir dir;
    const std::string a = dir.file("a441.wav");
    write_float_wav(a, stereo_sine_at(44100, 441.0, 44100), 2, 44100);
    const json song = song_json(json::array({track_json("t")}),
                                json::array({clip_json("c", "t", a, 0.0, 1.0)}));
    auto req = base_request(song, 0.0, 1.0);
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(out.frames() == 48000);
    CHECK(test::estimate_frequency_hz(out.interleaved, 48000, 4800, 38400)
          == doctest::Approx(441.0).epsilon(0.01));
}

TEST_CASE("offline render follows the region transpose (varispeed without warp)") {
    TempDir dir;
    const std::string a = dir.file("sine.wav");
    write_float_wav(a, test::make_stereo_sine(96000, 441.0, 0.5f), 2, 48000);
    const json region = {{"id", "r"}, {"name", "R"}, {"startSeconds", 0.0},
                         {"endSeconds", 2.0}, {"transposeSemitones", 12}};
    const json song = song_json(json::array({track_json("t")}),
                                json::array({clip_json("c", "t", a, 0.0, 1.0)}),
                                json::array({region}));
    auto req = base_request(song, 0.0, 1.0);
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(test::estimate_frequency_hz(out.interleaved, 48000, 4800, 38400)
          == doctest::Approx(882.0).epsilon(0.01));
}

#if LT_ENGINE_HAVE_BUNGEE
TEST_CASE("offline render time-stretches a warped region through Bungee, keeping pitch") {
    TempDir dir;
    const std::string a = dir.file("two_tones.wav");
    // 2 s at 441 Hz, then 2 s at 661.5 Hz. At warp ratio 2 the render reaches
    // the second tone halfway through; without warp it never would.
    auto source = stereo_sine_at(96000, 441.0, 48000);
    const auto second = stereo_sine_at(96000, 661.5, 48000);
    source.insert(source.end(), second.begin(), second.end());
    write_float_wav(a, source, 2, 48000);
    // Source at 60 BPM on a 120 BPM timeline: twice as fast, same pitch.
    const json region = {{"id", "r"}, {"name", "R"}, {"startSeconds", 0.0},
                         {"endSeconds", 2.0}, {"warpEnabled", true}, {"warpSourceBpm", 60.0}};
    const json song = song_json(json::array({track_json("t")}),
                                json::array({clip_json("c", "t", a, 0.0, 2.0)}),
                                json::array({region}));
    auto req = base_request(song, 0.0, 2.0);
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    auto result = render_offline(req);
    REQUIRE_MESSAGE(result.is_ok(), (result.is_err() ? result.error() : ""));
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(out.frames() == 96000);
    // Audio from the very first block (the voice is primed, not warming up).
    float head_peak = 0.0f;
    for (Frame f = 0; f < 2400; ++f) head_peak = std::max(head_peak, std::abs(out.at(f, 0)));
    CHECK(head_peak > 0.2f);
    // Pitch kept (a varispeed would double it) and source consumed at 2x.
    CHECK(test::estimate_frequency_hz(out.interleaved, 48000, 9600, 28800)
          == doctest::Approx(441.0).epsilon(0.02));
    CHECK(test::estimate_frequency_hz(out.interleaved, 48000, 57600, 28800)
          == doctest::Approx(661.5).epsilon(0.02));
}
#endif

// A render must sound like playback: the song's fades come from the project JSON
// (SongMaster) and shape the tracks sample by sample.
TEST_CASE("offline render applies the song fade in and fade out") {
    TempDir dir;
    const std::string a = dir.file("flat.wav");
    write_float_wav(a, constant_stereo(96000, 0.5f), 2, 48000);
    const json region = {{"id", "r"}, {"name", "R"}, {"startSeconds", 0.0},
                         {"endSeconds", 2.0},
                         {"master", {{"gain", 1.0}, {"fadeInSeconds", 0.5},
                                     {"fadeOutSeconds", 0.5}}}};
    const json song = song_json(json::array({track_json("t")}),
                                json::array({clip_json("c", "t", a, 0.0, 2.0)}),
                                json::array({region}));
    auto req = base_request(song, 0.0, 2.0);
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));

    const float full = out.at(48000, 0);
    REQUIRE(full > 0.1f);
    CHECK(out.at(0, 0) == doctest::Approx(0.0f).epsilon(0.001));
    CHECK(out.at(12000, 0) / full == doctest::Approx(0.5f).epsilon(0.01));
    CHECK(out.at(24000, 0) / full == doctest::Approx(1.0f).epsilon(0.01));
    CHECK(out.at(84000, 0) / full == doctest::Approx(0.5f).epsilon(0.01));
}

TEST_CASE("offline render request JSON round trip") {
    const json j = {
        {"project_json", "{}"}, {"sample_rate", 44100}, {"start_seconds", 1.0},
        {"end_seconds", 3.0}, {"format", "pcm16"}, {"channels", 1},
        {"normalize", true}, {"apply_mixer", false},
        {"outputs", json::array({{{"path", "x.wav"}, {"track_ids", {"a", "b"}},
                                  {"include_metronome", true}}})},
        {"metronome", {{"volume", 0.5}, {"beat_preset", 3}}},
        {"pans", {{"tracks", -1.0}, {"metronome", 1.0}, {"voice_guide", 0.5}}},
    };
    auto parsed = offline_render_request_from_json(j.dump());
    REQUIRE(parsed.is_ok());
    const auto& r = parsed.unwrap();
    CHECK(r.sample_rate == 44100);
    CHECK(r.format == OfflineSampleFormat::Pcm16);
    CHECK(r.channels == 1);
    CHECK(r.normalize);
    CHECK_FALSE(r.apply_mixer);
    REQUIRE(r.outputs.size() == 1);
    CHECK(r.outputs[0].track_ids.size() == 2);
    CHECK(r.outputs[0].include_metronome);
    CHECK(r.metronome.beat_preset == 3);
    CHECK(r.tracks_pan == doctest::Approx(-1.0f));
    CHECK(r.metronome_pan == doctest::Approx(1.0f));
    CHECK(r.voice_guide_pan == doctest::Approx(0.5f));
    CHECK(offline_render_request_from_json(R"({"format":"mp3"})").is_err());
}

TEST_CASE("offline render pans the metronome independently of tracks") {
    TempDir dir;
    const std::string source = dir.file("source.wav");
    write_float_wav(source, constant_stereo(48000, 0.1f), 2, 48000);
    const json song = song_json(json::array({track_json("t")}),
        json::array({clip_json("c", "t", source, 0.0, 1.0)}));
    auto req = base_request(song, 0.0, 1.0);
    req.tracks_pan = -1.0f;
    req.metronome_pan = 1.0f;
    req.outputs.push_back({dir.file("mix.wav"), {"t"}, true, false});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    float right_peak = 0.0f;
    float left_error = 0.0f;
    for (Frame frame = 0; frame < out.frames(); ++frame) {
        left_error = std::max(left_error, std::abs(out.at(frame, 0) - 0.1f));
        right_peak = std::max(right_peak, std::abs(out.at(frame, 1)));
    }
    CHECK(left_error < 0.0001f);
    CHECK(right_peak > 0.01f);
}

TEST_CASE("offline render preserves both stereo channels at extreme pan") {
    TempDir dir;
    const std::string source = dir.file("stereo.wav");
    std::vector<float> samples(48000 * 2, 0.0f);
    for (std::size_t frame = 0; frame < 48000; ++frame)
        samples[frame * 2 + 1] = 0.2f;
    write_float_wav(source, samples, 2, 48000);
    const json song = song_json(json::array({track_json("t")}),
        json::array({clip_json("c", "t", source, 0.0, 1.0)}));
    auto req = base_request(song, 0.0, 1.0);
    req.tracks_pan = -1.0f;
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(out.at(1000, 0) == doctest::Approx(0.1f));
    CHECK(out.at(1000, 1) == doctest::Approx(0.0f));
}

TEST_CASE("offline render pans the voice guide independently") {
    TempDir dir;
    json song = song_json(json::array(), json::array());
    song["sectionMarkers"] = json::array({{{"id", "m"}, {"name", "Chorus"},
                                           {"startSeconds", 4.0}, {"kind", "chorus"}}});
    auto req = base_request(song, 0.0, 5.0);
    req.voice_guide_dir = LT_VOICES_DIR;
    req.voice_guide_lang = "en";
    req.voice_guide_pan = -1.0f;
    req.outputs.push_back({dir.file("guide.wav"), {}, false, true});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("guide.wav"));
    float left_peak = 0.0f;
    float right_peak = 0.0f;
    for (Frame frame = 0; frame < out.frames(); ++frame) {
        left_peak = std::max(left_peak, std::abs(out.at(frame, 0)));
        right_peak = std::max(right_peak, std::abs(out.at(frame, 1)));
    }
    CHECK(left_peak > 0.01f);
    CHECK(right_peak == doctest::Approx(0.0f));
}

TEST_CASE("offline render: measure mode reports loudness and writes nothing") {
    TempDir dir;
    const std::string a = dir.file("a.wav");
    write_float_wav(a, stereo_sine_at(48000 * 8, 1000.0, 48000), 2, 48000);   // 0.5 peak
    const json song = song_json(json::array({track_json("ta", 1.0), track_json("tb", 2.0)}),
                                json::array({clip_json("ca", "ta", a, 0.0, 8.0),
                                             clip_json("cb", "tb", a, 0.0, 8.0)}));

    auto req = base_request(song, 0.0, 8.0);
    req.measure_loudness = true;
    req.outputs.push_back({"", {"ta"}});
    req.outputs.push_back({"", {"tb"}});
    auto result = render_offline(req);
    REQUIRE_MESSAGE(result.is_ok(), (result.is_err() ? result.error() : ""));
    const auto& files = result.unwrap().files;
    REQUIRE(files.size() == 2);
    REQUIRE(files[0].measured);
    REQUIRE(files[0].loudness.has_signal);
    // A 0.5-peak (-6.02 dBFS) stereo 1 kHz sine reads -6.02 LUFS.
    CHECK(std::abs(files[0].loudness.integrated_lufs + 6.02) < 0.15);
    // Track gain applies: x2 is +6.02 LU, and the peak is measured before any limiter.
    CHECK(files[1].loudness.loud_lufs - files[0].loudness.loud_lufs
          == doctest::Approx(6.02).epsilon(0.01));
    CHECK(files[1].loudness.sample_peak == doctest::Approx(1.0f).epsilon(1e-3));
    CHECK(std::distance(fs::directory_iterator(dir.path), fs::directory_iterator{}) == 1);   // only the fixture

    const json reported = json::parse(offline_render_result_to_json(result));
    CHECK(reported["files"][0]["loudness"]["has_signal"].get<bool>());
    CHECK(reported["files"][0]["loudness"].contains("loud_lufs"));
}

TEST_CASE("offline render: measure flag and empty paths cross the JSON boundary") {
    const json j = {{"project_json", "{}"}, {"start_seconds", 0.0}, {"end_seconds", 1.0},
                    {"measure_loudness", true},
                    {"outputs", json::array({{{"track_ids", json::array({"t"})}}})}};
    auto parsed = offline_render_request_from_json(j.dump());
    REQUIRE(parsed.is_ok());
    CHECK(parsed.unwrap().measure_loudness);
    CHECK(parsed.unwrap().outputs[0].path.empty());
}

// "Nivelar canciones" measures several songs at once, each on its own thread
// and reading the same files: the renderer must give the same figures as one
// at a time.
TEST_CASE("offline render: concurrent measurements match sequential ones") {
    TempDir dir;
    const std::string a = dir.file("a.wav");
    write_float_wav(a, stereo_sine_at(48000 * 6, 440.0, 48000), 2, 48000);
    const json song = song_json(json::array({track_json("ta", 1.0), track_json("tb", 0.25)}),
                                json::array({clip_json("ca", "ta", a, 0.0, 6.0),
                                             clip_json("cb", "tb", a, 0.0, 6.0)}));
    auto request_for = [&](const char* track) {
        auto req = base_request(song, 0.0, 6.0);
        req.measure_loudness = true;
        req.outputs.push_back({"", {track}});
        return req;
    };
    const auto seq_a = render_offline(request_for("ta"));
    const auto seq_b = render_offline(request_for("tb"));
    REQUIRE(seq_a.is_ok());
    REQUIRE(seq_b.is_ok());

    for (int round = 0; round < 4; ++round) {
        Result<OfflineRenderReport> par_a = Result<OfflineRenderReport>::err("not run");
        Result<OfflineRenderReport> par_b = Result<OfflineRenderReport>::err("not run");
        std::thread t1([&] { par_a = render_offline(request_for("ta")); });
        std::thread t2([&] { par_b = render_offline(request_for("tb")); });
        t1.join();
        t2.join();
        REQUIRE(par_a.is_ok());
        REQUIRE(par_b.is_ok());
        CHECK(par_a.unwrap().files[0].loudness.loud_lufs
              == seq_a.unwrap().files[0].loudness.loud_lufs);
        CHECK(par_b.unwrap().files[0].loudness.integrated_lufs
              == seq_b.unwrap().files[0].loudness.integrated_lufs);
    }
}

// Redundancy step 08: the pilot tone lives only in the live mixer. An export
// made while it is armed contains none of it.
TEST_CASE("offline render never contains the redundancy pilot tone") {
    TempDir dir;
    const std::string a = dir.file("a.wav");
    write_float_wav(a, constant_stereo(48000, 0.1f), 2, 48000);
    const json song = song_json(json::array({track_json("ta", 1.0)}),
                                json::array({clip_json("ca", "ta", a, 0.0, 1.0)}));

    // A live mixer with the tone armed on output 2 (the export's right side).
    SourceManager sources;
    TransportClock clock(48000);
    JumpScheduler scheduler;
    Mixer live(std::make_shared<Session>(), &sources, &clock, &scheduler);
    live.set_active_output_channels({0, 1});
    live.pilot_tone().configure(true, 2, 1000.0, -12.0f);

    auto req = base_request(song, 0.0, 1.0);
    req.outputs.push_back({dir.file("mix.wav"), {"ta"}});
    req.normalize = false;
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    // Constant 0.1 on both sides: no 1 kHz anywhere.
    for (Frame frame = 100; frame < out.frames() - 100; frame += 37) {
        CHECK(out.at(frame, 0) == doctest::Approx(0.1f));
        CHECK(out.at(frame, 1) == doctest::Approx(0.1f));
    }
}

// ── Automation ─────────────────────────────────────────────────────────────

namespace {

// A clip whose sample value tells where in the source it was read:
// 0.1 per second.
std::vector<float> position_ramp(Frame frames, int sample_rate) {
    std::vector<float> out(static_cast<std::size_t>(frames) * 2);
    for (Frame f = 0; f < frames; ++f) {
        const float v = 0.1f * static_cast<float>(f) / static_cast<float>(sample_rate);
        out[static_cast<std::size_t>(f) * 2] = v;
        out[static_cast<std::size_t>(f) * 2 + 1] = v;
    }
    return out;
}

float peak_in(const Decoded& out, double from_seconds, double to_seconds) {
    float peak = 0.0f;
    const Frame a = static_cast<Frame>(from_seconds * out.sample_rate);
    const Frame b = std::min(out.frames(), static_cast<Frame>(to_seconds * out.sample_rate));
    for (Frame f = a; f < b; ++f)
        peak = std::max(peak, std::max(std::abs(out.at(f, 0)), std::abs(out.at(f, 1))));
    return peak;
}

} // namespace

TEST_CASE("offline render with automation plays the jump segments in order") {
    TempDir dir;
    const std::string source = dir.file("ramp.wav");
    write_float_wav(source, position_ramp(4 * 48000, 48000), 2, 48000);
    const json song = song_json(json::array({track_json("t")}),
        json::array({clip_json("c", "t", source, 0.0, 4.0)}));
    auto req = base_request(song, 0.0, 4.0);
    req.automation.active = true;
    req.automation.segments = {{0.0, 2.0}, {1.0, 3.0}};
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    auto result = render_offline(req);
    REQUIRE_MESSAGE(result.is_ok(), (result.is_err() ? result.error() : ""));
    CHECK(result.unwrap().files[0].frames == 4 * 48000);
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(out.frames() == 4 * 48000);
    CHECK(out.at(24000, 0) == doctest::Approx(0.05f).epsilon(1e-3));    // source 0.5 s
    CHECK(out.at(95999, 0) == doctest::Approx(0.2f).epsilon(1e-2));     // just before the cut
    CHECK(out.at(96000, 0) == doctest::Approx(0.1f).epsilon(1e-3));     // landed on 1 s
    CHECK(out.at(120000, 0) == doctest::Approx(0.15f).epsilon(1e-3));   // source 1.5 s
}

TEST_CASE("offline render applies the track envelopes and mute on the output timeline") {
    TempDir dir;
    const std::string source = dir.file("c.wav");
    write_float_wav(source, constant_stereo(4 * 48000, 0.2f), 2, 48000);
    const json song = song_json(json::array({track_json("t", 0.5)}),
        json::array({clip_json("c", "t", source, 0.0, 4.0)}));
    auto req = base_request(song, 0.0, 4.0);
    req.automation.active = true;
    req.automation.segments = {{0.0, 4.0}};
    OfflineTrackAutomation track;
    track.track_id = "t";
    track.gain = {{0.0, 1.0f}, {1.0, 1.0f}, {2.0, 0.5f}};
    track.mute = {{0.0, 0.0f}, {3.0, 1.0f}};
    req.automation.tracks.push_back(track);
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    // The key replaces the session gain (0.5).
    CHECK(out.at(24000, 0) == doctest::Approx(0.2f).epsilon(1e-3));
    CHECK(out.at(72000, 0) == doctest::Approx(0.15f).epsilon(1e-3));    // halfway down the ramp
    CHECK(out.at(120000, 0) == doctest::Approx(0.1f).epsilon(1e-3));
    CHECK(peak_in(out, 3.01, 4.0) < 1e-6f);                             // muted
}

TEST_CASE("offline render: an automated solo silences the rest, the master fade every track") {
    TempDir dir;
    const std::string a = dir.file("a.wav");
    const std::string b = dir.file("b.wav");
    write_float_wav(a, constant_stereo(3 * 48000, 0.1f), 2, 48000);
    write_float_wav(b, constant_stereo(3 * 48000, 0.2f), 2, 48000);
    const json song = song_json(json::array({track_json("ta"), track_json("tb")}),
        json::array({clip_json("ca", "ta", a, 0.0, 3.0), clip_json("cb", "tb", b, 0.0, 3.0)}));
    auto req = base_request(song, 0.0, 3.0);
    req.automation.active = true;
    req.automation.segments = {{0.0, 3.0}};
    OfflineTrackAutomation ta;
    ta.track_id = "ta";
    ta.solo = {{0.0, 0.0f}, {1.0, 1.0f}};
    OfflineTrackAutomation tb;
    tb.track_id = "tb";
    tb.solo = {{0.0, 0.0f}};
    req.automation.tracks = {ta, tb};
    req.automation.master_gain = {{0.0, 1.0f}, {2.0, 1.0f}, {2.0, 0.5f}};
    req.outputs.push_back({dir.file("mix.wav"), {"ta", "tb"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(out.at(24000, 0) == doctest::Approx(0.3f).epsilon(1e-3));     // both
    CHECK(out.at(72000, 0) == doctest::Approx(0.1f).epsilon(1e-3));     // ta soloed
    CHECK(out.at(120000, 0) == doctest::Approx(0.05f).epsilon(1e-3));   // master at half
}

TEST_CASE("offline render: a song volume cue moves the mix but not the raw stems") {
    TempDir dir;
    const std::string a = dir.file("a.wav");
    write_float_wav(a, constant_stereo(3 * 48000, 0.2f), 2, 48000);
    const json song = song_json(json::array({track_json("ta")}),
        json::array({clip_json("ca", "ta", a, 0.0, 3.0)}));
    auto req = base_request(song, 0.0, 3.0);
    req.automation.active = true;
    req.automation.segments = {{0.0, 3.0}};
    req.automation.song_gain = {{0.0, 0.5f}, {1.0, 0.5f}, {2.0, 1.0f}};
    req.outputs.push_back({dir.file("mix.wav"), {"ta"}});
    REQUIRE(render_offline(req).is_ok());
    const auto mix = read_wav(dir.file("mix.wav"));
    CHECK(mix.at(24000, 0) == doctest::Approx(0.1f).epsilon(1e-3));
    CHECK(mix.at(72000, 0) == doctest::Approx(0.15f).epsilon(1e-3));   // half way up
    CHECK(mix.at(120000, 0) == doctest::Approx(0.2f).epsilon(1e-3));

    req.apply_mixer = false;
    req.outputs = {{dir.file("raw.wav"), {"ta"}}};
    REQUIRE(render_offline(req).is_ok());
    CHECK(read_wav(dir.file("raw.wav")).at(24000, 0) == doctest::Approx(0.2f).epsilon(1e-3));
}

TEST_CASE("offline render: a metronome change switches the click off on its frame") {
    TempDir dir;
    const std::string source = dir.file("silence.wav");
    write_float_wav(source, constant_stereo(2 * 48000, 0.0f), 2, 48000);
    const json song = song_json(json::array({track_json("t")}),
        json::array({clip_json("c", "t", source, 0.0, 2.0)}));
    auto req = base_request(song, 0.0, 2.0);
    req.automation.active = true;
    req.automation.segments = {{0.0, 2.0}};
    OfflineMetronomeChange off;
    off.seconds = 1.2;
    off.config.enabled = false;
    req.automation.metronome.push_back(off);
    req.outputs.push_back({dir.file("mix.wav"), {"t"}, true, false});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(peak_in(out, 0.0, 1.0) > 0.01f);     // clicks at 120 bpm
    CHECK(peak_in(out, 1.3, 2.0) < 1e-6f);     // off from 1.2 s
}

TEST_CASE("offline render automation crosses the JSON boundary") {
    const json j = {
        {"project_json", "{}"}, {"start_seconds", 0.0}, {"end_seconds", 10.0},
        {"outputs", json::array({{{"path", "x.wav"}, {"track_ids", {"a"}},
                                  {"include_pad", true}}})},
        {"automation", {
            {"segments", json::array({{{"start_seconds", 0.0}, {"end_seconds", 4.0}},
                                      {{"start_seconds", 2.0}, {"end_seconds", 10.0}}})},
            {"tracks", json::array({{{"track_id", "a"},
                                     {"gain", json::array({{{"seconds", 1.0}, {"value", 0.5}}})},
                                     {"solo", json::array({{{"seconds", 0.0}, {"value", 1.0}}})}}})},
            {"master_gain", json::array({{{"seconds", 3.0}, {"value", 0.0}}})},
            {"song_gain", json::array({{{"seconds", 4.0}, {"value", 0.5}}})},
            {"metronome", json::array({{{"seconds", 2.0}, {"enabled", false},
                                        {"config", {{"volume", 0.5}, {"subdivision", 2}}}}})},
            {"voice_guide", json::array({{{"seconds", 1.0}, {"enabled", true},
                                          {"lead_bars", 2}, {"count_in_enabled", false},
                                          {"count_style", 1}, {"lang", "en"}}})},
            {"pad", json::array({{{"seconds", 0.5}, {"enabled", true}, {"pad_id", "warm"},
                                  {"key", 4}, {"volume", 0.7}, {"fade_in_seconds", 2.0},
                                  {"fade_out_seconds", 1.0}}})},
            {"pads_dir", "/pads"},
        }},
    };
    auto parsed = offline_render_request_from_json(j.dump());
    REQUIRE_MESSAGE(parsed.is_ok(), (parsed.is_err() ? parsed.error() : ""));
    const auto& a = parsed.unwrap().automation;
    CHECK(parsed.unwrap().outputs[0].include_pad);
    CHECK(a.active);
    REQUIRE(a.segments.size() == 2);
    CHECK(a.segments[1].start_seconds == doctest::Approx(2.0));
    REQUIRE(a.tracks.size() == 1);
    CHECK(a.tracks[0].gain[0].value == doctest::Approx(0.5f));
    CHECK(a.tracks[0].solo.size() == 1);
    CHECK(a.master_gain.size() == 1);
    REQUIRE(a.song_gain.size() == 1);
    CHECK(a.song_gain[0].value == doctest::Approx(0.5f));
    REQUIRE(a.metronome.size() == 1);
    CHECK_FALSE(a.metronome[0].config.enabled);
    CHECK(a.metronome[0].config.subdivision == 2);
    REQUIRE(a.voice_guide.size() == 1);
    CHECK(a.voice_guide[0].config.lead_bars == 2);
    CHECK(a.voice_guide[0].lang == "en");
    REQUIRE(a.pad.size() == 1);
    CHECK(a.pad[0].config.key == 4);
    CHECK(a.pad[0].config.fade_in_seconds == doctest::Approx(2.0f));
    CHECK(a.pads_dir == "/pads");
    // Without the key, the render runs as before.
    json plain = j;
    plain.erase("automation");
    CHECK_FALSE(offline_render_request_from_json(plain.dump()).unwrap().automation.active);
}

TEST_CASE("offline render: the automation's pad sounds from its cue, in its own file") {
    TempDir dir;
    const std::string source = dir.file("silence.wav");
    write_float_wav(source, constant_stereo(3 * 48000, 0.0f), 2, 48000);
    fs::create_directories(dir.path / "pads" / "warm");
    write_float_wav(dir.file("pads/warm/E.wav"), constant_stereo(10 * 48000, 0.25f), 2, 48000);
    const json song = song_json(json::array({track_json("t")}),
        json::array({clip_json("c", "t", source, 0.0, 3.0)}));
    auto req = base_request(song, 0.0, 3.0);
    req.automation.active = true;
    req.automation.segments = {{0.0, 2.0}, {0.0, 1.0}};   // a jump does not restart it
    req.automation.pads_dir = dir.file("pads");
    OfflinePadChange on;
    on.seconds = 1.0;
    on.config.enabled = true;
    on.config.pad_id = "warm";
    on.config.key = 4;   // E
    on.config.volume = 0.5f;
    req.automation.pad.push_back(on);
    OfflineRenderOutput pad_only;
    pad_only.path = dir.file("pad.wav");
    pad_only.include_pad = true;
    req.outputs.push_back(pad_only);
    req.outputs.push_back({dir.file("tracks.wav"), {"t"}});
    auto result = render_offline(req);
    REQUIRE_MESSAGE(result.is_ok(), (result.is_err() ? result.error() : ""));
    CHECK(result.unwrap().missing_files.empty());
    const auto pad = read_wav(dir.file("pad.wav"));
    CHECK(peak_in(pad, 0.0, 0.99) < 1e-6f);
    CHECK(pad.at(static_cast<Frame>(2.5 * 48000), 0) == doctest::Approx(0.125f).epsilon(1e-3));
    CHECK(peak_in(read_wav(dir.file("tracks.wav")), 0.0, 3.0) < 1e-6f);
}

// ---------------------------------------------------------------------------
// Plan track-eq, paso 04: el render offline aplica el EQ igual que el directo.
// ---------------------------------------------------------------------------

namespace {

json peak_eq_json(double hz, double gain_db, double q) {
    return {{"enabled", true},
            {"bands", json::array({{{"enabled", true}, {"kind", "peak"}, {"frequencyHz", hz},
                                    {"gainDb", gain_db}, {"q", q}, {"slope", 12}}})}};
}

std::vector<float> left_of(const Decoded& d, Frame from, Frame to) {
    std::vector<float> out;
    for (Frame f = from; f < to; ++f) out.push_back(d.at(f, 0));
    return out;
}

std::uint64_t fnv_hash(const std::vector<float>& samples) {
    std::uint64_t hash = 1469598103934665603ull;
    for (float sample : samples) {
        std::uint32_t bits;
        std::memcpy(&bits, &sample, sizeof bits);
        for (int byte = 0; byte < 4; ++byte) {
            hash ^= (bits >> (byte * 8)) & 0xffu;
            hash *= 1099511628211ull;
        }
    }
    return hash;
}

} // namespace

TEST_CASE("offline render eq C1: the same session with eq matches the live mixer sample by sample") {
    constexpr int kSR = 48000;
    constexpr int kBlock = 512;
    constexpr Frame kFrames = kSR;
    TempDir dir;
    const std::string file = dir.file("tone.wav");
    const auto source = stereo_sine_at(kFrames, 700.0, kSR);
    write_float_wav(file, source, 2, kSR);

    auto compare = [&](bool with_eq) {
        json track = track_json("t", 0.8, 0.0);
        if (with_eq) track["eq"] = peak_eq_json(700.0, 6.0, 1.5);
        const json song = song_json(json::array({track}),
                                    json::array({clip_json("c", "t", file, 0.0, 1.0)}));
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"t"}});
        REQUIRE(render_offline(req).is_ok());
        const auto offline = read_wav(dir.file("mix.wav"));

        auto parsed = session_from_project_json(song.dump(), kSR);
        REQUIRE(parsed.is_ok());
        auto session = std::make_shared<const Session>(parsed.take());
        REQUIRE(session->songs[0].tracks[0].eq.has_value() == with_eq);
        SourceManager sm;
        const Id source_id = session->songs[0].tracks[0].clips[0].source_id;
        sm.register_source(source_id, "");
        REQUIRE(sm.store_decoded_source(source_id, source, 2, kSR, kFrames).is_ok());
        TransportClock clock(kSR);
        JumpScheduler scheduler;
        Mixer mixer(session, &sm, &clock, &scheduler);
        mixer.prepare_render_resources(kBlock);
        mixer.set_active_output_channels({0, 1});
        clock.play();
        clock.clear_pending_start();
        std::vector<float> l(kBlock), r(kBlock), live;
        float* out[2] = {l.data(), r.data()};
        for (int b = 0; b < 80; ++b) {
            std::fill(l.begin(), l.end(), 0.0f);
            std::fill(r.begin(), r.end(), 0.0f);
            mixer.render(out, 2, kBlock, clock.sample_rate());
            live.insert(live.end(), l.begin(), l.end());
        }
        // Desde el bloque 8: los dos caminos ya están en régimen.
        float worst = 0.0f;
        for (std::size_t i = kBlock * 8; i < live.size(); ++i)
            worst = std::max(worst, std::abs(live[i] - offline.at(static_cast<Frame>(i), 0)));
        return worst;
    };
    const float without_eq = compare(false);
    const float with_eq = compare(true);
    CAPTURE(without_eq);
    CAPTURE(with_eq);
    // Sin EQ, los dos caminos coinciden hoy bit a bit; con EQ también.
    CHECK(without_eq == 0.0f);
    CHECK(with_eq <= 1e-6f);
}

TEST_CASE("offline render eq C2: the first block is already equalised, with no fade in") {
    constexpr int kSR = 48000;
    TempDir dir;
    const std::string file = dir.file("tone.wav");
    // 0,1 de pico: con +12 dB queda en 0,4, lejos del limitador de salida.
    auto source = stereo_sine_at(kSR, 1000.0, kSR);
    for (auto& v : source) v *= 0.2f;
    write_float_wav(file, source, 2, kSR);
    json track = track_json("t");
    track["eq"] = peak_eq_json(1000.0, 12.0, 1.0);
    const json song = song_json(json::array({track}),
                                json::array({clip_json("c", "t", file, 0.0, 1.0)}));
    auto req = base_request(song, 0.0, 1.0);
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));

    // Lo esperado: el mismo EQ ya asentado procesando la fuente desde cero.
    TrackEqParams params;
    params.enabled = true;
    params.band_count = 1;
    params.bands[0] = {true, EqBandKind::Peak, 1000.0f, 12.0f, 1.0f, 12};
    TrackEq eq;
    eq.prepare(kSR);
    eq.set_target(params);
    eq.snap_to_target();
    std::vector<float> el(1024), er(1024);
    for (std::size_t f = 0; f < el.size(); ++f) {
        el[f] = source[f * 2];
        er[f] = source[f * 2 + 1];
    }
    eq.process(el.data(), er.data(), el.size());
    float worst = 0.0f;
    for (std::size_t f = 0; f < el.size(); ++f)
        worst = std::max(worst, std::abs(el[f] - out.at(static_cast<Frame>(f), 0)));
    CAPTURE(worst);
    CHECK(worst <= 1e-6f);
}

// Hash grabado con el render offline anterior al paso 04 (commit 359536da).
TEST_CASE("offline render eq C3: a session without eq renders exactly as before the eq existed") {
    constexpr int kSR = 48000;
    TempDir dir;
    const std::string a = dir.file("a.wav");
    const std::string b = dir.file("b.wav");
    write_float_wav(a, stereo_sine_at(kSR * 2, 330.0, kSR), 2, kSR);
    write_float_wav(b, stereo_sine_at(kSR * 2, 95.0, kSR), 2, kSR);
    json ta = track_json("ta", 0.7, -0.4);
    json tb = track_json("tb", 0.5, 0.6);
    tb["channelMode"] = "mono";
    const json song = song_json(json::array({ta, tb}),
                                json::array({clip_json("ca", "ta", a, 0.0, 2.0),
                                             clip_json("cb", "tb", b, 0.5, 1.5)}));
    auto req = base_request(song, 0.0, 2.0);
    req.outputs.push_back({dir.file("mix.wav"), {"ta", "tb"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    const std::uint64_t hash = fnv_hash(out.interleaved);
    MESSAGE("offline baseline hash = " << hash);
    CHECK(hash == LT_OFFLINE_EQ_BASELINE_HASH);
}

// ---------------------------------------------------------------------------
// Plan track-eq-2, paso 04: un cambio de EQ con rampa de una cue suena igual
// en el render que en directo.
// ---------------------------------------------------------------------------

TEST_CASE("offline render eq ramp C2: a ramped eq change matches the live mixer sample by sample") {
    constexpr int kSR = 48000;
    constexpr int kBlock = 512;
    constexpr Frame kFrames = kSR;
    constexpr int kChangeBlock = 24;   // 12288 frames, en un límite de bloque
    const double change_seconds = static_cast<double>(kChangeBlock * kBlock) / kSR;
    TempDir dir;
    const std::string file = dir.file("tone.wav");
    auto source = stereo_sine_at(kFrames, 1000.0, kSR);
    for (auto& v : source) v *= 0.2f;
    write_float_wav(file, source, 2, kSR);

    json track = track_json("t", 0.8, 0.0);
    track["eq"] = peak_eq_json(1000.0, 0.0, 1.0);
    const json song = song_json(json::array({track}),
                                json::array({clip_json("c", "t", file, 0.0, 1.0)}));
    TrackEqParams boosted;
    boosted.enabled = true;
    boosted.band_count = 1;
    boosted.bands[0] = {true, EqBandKind::Peak, 1000.0f, 12.0f, 1.0f, 12};

    auto req = base_request(song, 0.0, 1.0);
    req.automation.active = true;
    req.automation.segments = {{0.0, 1.0}};
    OfflineTrackAutomation keys;
    keys.track_id = "t";
    keys.eq.push_back({change_seconds, boosted, 0.5});
    req.automation.tracks.push_back(keys);
    req.outputs.push_back({dir.file("mix.wav"), {"t"}});
    auto result = render_offline(req);
    REQUIRE_MESSAGE(result.is_ok(), (result.is_err() ? result.error() : ""));
    const auto offline = read_wav(dir.file("mix.wav"));

    auto parsed = session_from_project_json(song.dump(), kSR);
    REQUIRE(parsed.is_ok());
    auto session = std::make_shared<const Session>(parsed.take());
    SourceManager sm;
    const Id source_id = session->songs[0].tracks[0].clips[0].source_id;
    sm.register_source(source_id, "");
    REQUIRE(sm.store_decoded_source(source_id, source, 2, kSR, kFrames).is_ok());
    TransportClock clock(kSR);
    JumpScheduler scheduler;
    Mixer mixer(session, &sm, &clock, &scheduler);
    mixer.prepare_render_resources(kBlock);
    mixer.set_active_output_channels({0, 1});
    clock.play();
    clock.clear_pending_start();
    std::vector<float> l(kBlock), r(kBlock), live;
    float* out[2] = {l.data(), r.data()};
    for (int b = 0; b < 90; ++b) {
        if (b == kChangeBlock)
            mixer.set_track_eq("t", boosted, 500.0);
        std::fill(l.begin(), l.end(), 0.0f);
        std::fill(r.begin(), r.end(), 0.0f);
        mixer.render(out, 2, kBlock, clock.sample_rate());
        live.insert(live.end(), l.begin(), l.end());
    }
    float worst = 0.0f;
    for (std::size_t i = kBlock * 8; i < live.size(); ++i)
        worst = std::max(worst, std::abs(live[i] - offline.at(static_cast<Frame>(i), 0)));
    CAPTURE(worst);
    CHECK(worst <= 1e-6f);
    // Y la rampa ha hecho algo: al final suena ~+12 dB más que antes del cambio.
    const auto level = [&](std::size_t from) {
        double sum = 0.0;
        for (std::size_t i = from; i < from + 4800; ++i) sum += double(live[i]) * live[i];
        return 10.0 * std::log10(sum / 4800.0);
    };
    CHECK(level(80 * kBlock) - level(10 * kBlock) == doctest::Approx(12.0).epsilon(0.03));
    // A mitad de la rampa (0,25 s tras el cambio) está a medio camino.
    CHECK(level(kChangeBlock * kBlock + 12000 - 2400) - level(10 * kBlock)
          == doctest::Approx(6.0).epsilon(0.15));
}

// ---------------------------------------------------------------------------
// Plan track-eq-2, paso 08: el render offline aplica el EQ de carpeta igual
// que el directo.
// ---------------------------------------------------------------------------

TEST_CASE("offline render folder eq C5: a folder with eq matches the live mixer sample by sample") {
    constexpr int kSR = 48000;
    constexpr int kBlock = 512;
    constexpr Frame kFrames = kSR;
    TempDir dir;
    const std::string f1 = dir.file("a.wav");
    const std::string f2 = dir.file("b.wav");
    const auto s1 = stereo_sine_at(kFrames, 523.25, kSR);
    auto s2 = stereo_sine_at(kFrames, 880.0, kSR);
    for (auto& v : s2) v *= 0.7f;
    write_float_wav(f1, s1, 2, kSR);
    write_float_wav(f2, s2, 2, kSR);

    auto make_song = [&](bool folder_eq) {
        json folder = {{"id", "f"}, {"name", "f"}, {"kind", "folder"}, {"gain", 0.9}, {"pan", 0.0}};
        if (folder_eq) folder["eq"] = peak_eq_json(700.0, 9.0, 1.0);
        json a = track_json("a", 0.5, -0.4);
        a["parentTrackId"] = "f";
        a["audioTo"] = "inherit";
        json b = track_json("b", 0.6, 0.3);
        b["parentTrackId"] = "f";
        b["audioTo"] = "inherit";
        return song_json(json::array({folder, a, b}),
                         json::array({clip_json("ca", "a", f1, 0.0, 1.0),
                                      clip_json("cb", "b", f2, 0.0, 1.0)}));
    };

    auto compare = [&](bool folder_eq) {
        const json song = make_song(folder_eq);
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"a", "b"}});
        auto rendered = render_offline(req);
        REQUIRE_MESSAGE(rendered.is_ok(), (rendered.is_err() ? rendered.error() : ""));
        const auto offline = read_wav(dir.file("mix.wav"));

        auto parsed = session_from_project_json(song.dump(), kSR);
        REQUIRE(parsed.is_ok());
        auto session = std::make_shared<const Session>(parsed.take());
        REQUIRE(session->songs[0].tracks[0].eq.has_value() == folder_eq);
        SourceManager sm;
        for (std::size_t t = 1; t <= 2; ++t) {
            const Id source_id = session->songs[0].tracks[t].clips[0].source_id;
            sm.register_source(source_id, "");
            REQUIRE(sm.store_decoded_source(source_id, t == 1 ? s1 : s2, 2, kSR, kFrames).is_ok());
        }
        TransportClock clock(kSR);
        JumpScheduler scheduler;
        Mixer mixer(session, &sm, &clock, &scheduler);
        mixer.prepare_render_resources(kBlock);
        mixer.set_active_output_channels({0, 1});
        clock.play();
        clock.clear_pending_start();
        std::vector<float> l(kBlock), r(kBlock), live;
        float* out[2] = {l.data(), r.data()};
        for (int b = 0; b < 80; ++b) {
            std::fill(l.begin(), l.end(), 0.0f);
            std::fill(r.begin(), r.end(), 0.0f);
            mixer.render(out, 2, kBlock, clock.sample_rate());
            live.insert(live.end(), l.begin(), l.end());
        }
        float worst = 0.0f;
        for (std::size_t i = kBlock * 8; i < live.size(); ++i)
            worst = std::max(worst, std::abs(live[i] - offline.at(static_cast<Frame>(i), 0)));
        return std::make_pair(worst, offline);
    };
    const auto [without_eq, plain] = compare(false);
    const auto [with_eq, equalised] = compare(true);
    CAPTURE(without_eq);
    CAPTURE(with_eq);
    CHECK(without_eq <= 1e-6f);
    CHECK(with_eq <= 1e-5f);
    // El EQ ha sonado en el render.
    float differs = 0.0f;
    for (Frame f = kBlock * 8; f < kFrames; ++f)
        differs = std::max(differs, std::abs(plain.at(f, 0) - equalised.at(f, 0)));
    CHECK(differs > 0.01f);

    // El stem de una hija suelta no lleva el EQ de su carpeta; el de la
    // carpeta sí.
    const json song = make_song(true);
    auto req = base_request(song, 0.0, 1.0);
    req.outputs.push_back({dir.file("stem-a-eq.wav"), {"a"}});
    req.outputs.push_back({dir.file("stem-f.wav"), {"f"}});
    REQUIRE(render_offline(req).is_ok());
    auto plain_req = base_request(make_song(false), 0.0, 1.0);
    plain_req.outputs.push_back({dir.file("stem-a.wav"), {"a"}});
    REQUIRE(render_offline(plain_req).is_ok());
    const auto stem_a_eq = read_wav(dir.file("stem-a-eq.wav"));
    const auto stem_a = read_wav(dir.file("stem-a.wav"));
    const auto stem_f = read_wav(dir.file("stem-f.wav"));
    float stem_diff = 0.0f;
    float folder_diff = 0.0f;
    for (Frame f = 0; f < kFrames; ++f) {
        stem_diff = std::max(stem_diff, std::abs(stem_a_eq.at(f, 0) - stem_a.at(f, 0)));
        folder_diff = std::max(folder_diff, std::abs(stem_f.at(f, 0) - equalised.at(f, 0)));
    }
    CHECK(stem_diff == 0.0f);
    CHECK(folder_diff <= 1e-6f);
}

// ---------------------------------------------------------------------------
// Plan track-eq-2, paso 09: EQ de máster por canción, render vs directo.
// ---------------------------------------------------------------------------

TEST_CASE("offline render master eq C4: song master eq with a song fade matches the live mixer") {
    constexpr int kSR = 48000;
    constexpr int kBlock = 512;
    constexpr Frame kFrames = kSR;
    TempDir dir;
    const std::string file = dir.file("tone.wav");
    auto source = stereo_sine_at(kFrames, 700.0, kSR);
    for (auto& v : source) v *= 0.4f;
    write_float_wav(file, source, 2, kSR);

    auto compare = [&](bool master_eq) {
        json master = {{"gain", 0.8}, {"fadeInSeconds", 0.25}};
        if (master_eq) master["eq"] = peak_eq_json(700.0, 6.0, 1.0);
        const json regions = json::array({{{"id", "r1"}, {"name", "Song"}, {"startSeconds", 0.0},
                                           {"endSeconds", 1.0}, {"master", master}}});
        const json song = song_json(json::array({track_json("t", 0.9, 0.2)}),
                                    json::array({clip_json("c", "t", file, 0.0, 1.0)}), regions);
        auto req = base_request(song, 0.0, 1.0);
        req.outputs.push_back({dir.file("mix.wav"), {"t"}});
        auto rendered = render_offline(req);
        REQUIRE_MESSAGE(rendered.is_ok(), (rendered.is_err() ? rendered.error() : ""));
        const auto offline = read_wav(dir.file("mix.wav"));

        auto parsed = session_from_project_json(song.dump(), kSR);
        REQUIRE(parsed.is_ok());
        auto session = std::make_shared<const Session>(parsed.take());
        REQUIRE(session->songs[0].regions.size() == 1);
        REQUIRE(session->songs[0].regions[0].master_eq.has_value() == master_eq);
        SourceManager sm;
        const Id source_id = session->songs[0].tracks[0].clips[0].source_id;
        sm.register_source(source_id, "");
        REQUIRE(sm.store_decoded_source(source_id, source, 2, kSR, kFrames).is_ok());
        TransportClock clock(kSR);
        JumpScheduler scheduler;
        Mixer mixer(session, &sm, &clock, &scheduler);
        mixer.prepare_render_resources(kBlock);
        mixer.set_active_output_channels({0, 1});
        clock.play();
        clock.clear_pending_start();
        std::vector<float> l(kBlock), r(kBlock), live;
        float* out[2] = {l.data(), r.data()};
        for (int b = 0; b < 80; ++b) {
            std::fill(l.begin(), l.end(), 0.0f);
            std::fill(r.begin(), r.end(), 0.0f);
            mixer.render(out, 2, kBlock, clock.sample_rate());
            live.insert(live.end(), l.begin(), l.end());
        }
        float worst = 0.0f;
        for (std::size_t i = kBlock * 8; i < live.size(); ++i)
            worst = std::max(worst, std::abs(live[i] - offline.at(static_cast<Frame>(i), 0)));
        return std::make_pair(worst, offline);
    };
    const auto [without_eq, plain] = compare(false);
    const auto [with_eq, equalised] = compare(true);
    CAPTURE(without_eq);
    CAPTURE(with_eq);
    CHECK(without_eq <= 1e-6f);
    CHECK(with_eq <= 1e-5f);
    float differs = 0.0f;
    for (Frame f = kBlock * 8; f < kFrames; ++f)
        differs = std::max(differs, std::abs(plain.at(f, 0) - equalised.at(f, 0)));
    CHECK(differs > 0.01f);
}

// ───────────── Plan crossfade, paso 07: la ventana en el render offline ─────────────
//
// A [0, 3) s con 0.4 constante, B [1, 5) s con 0.2 constante, ventana de 2 s en
// [1, 3). El render offline usa crossfade.h (la misma curva y resolución de
// dueño que el mezclador en vivo), así que en cada punto vale
// 0.4·cos(x·π/2) + 0.2·sin(x·π/2) con x = posición dentro de la ventana.
namespace {

json crossfade_song(double crossfade_seconds) {
    const json a_clip = {{"id", "ca"}, {"trackId", "ta"}, {"filePath", ""},
                         {"timelineStartSeconds", 0.0}, {"sourceStartSeconds", 0.0},
                         {"durationSeconds", 3.0}, {"gain", 1.0}, {"ownerRegionId", "A"}};
    const json b_clip = {{"id", "cb"}, {"trackId", "tb"}, {"filePath", ""},
                         {"timelineStartSeconds", 1.0}, {"sourceStartSeconds", 0.0},
                         {"durationSeconds", 4.0}, {"gain", 1.0}, {"ownerRegionId", "B"}};
    json b_region = {{"id", "B"}, {"name", "B"}, {"startSeconds", 1.0}, {"endSeconds", 5.0}};
    if (crossfade_seconds > 0.0) b_region["crossfadeSeconds"] = crossfade_seconds;
    json song = song_json(json::array({track_json("ta"), track_json("tb")}),
                          json::array({a_clip, b_clip}),
                          json::array({json{{"id", "A"}, {"name", "A"}, {"startSeconds", 0.0},
                                            {"endSeconds", 3.0}}, b_region}));
    return song;
}

void fill_crossfade_files(json& song, const TempDir& dir) {
    const std::string a = dir.file("xa.wav");
    const std::string b = dir.file("xb.wav");
    write_float_wav(a, constant_stereo(48000 * 3, 0.4f), 2, 48000);
    write_float_wav(b, constant_stereo(48000 * 4, 0.2f), 2, 48000);
    song["clips"][0]["filePath"] = a;
    song["clips"][1]["filePath"] = b;
}

double expected_at(double seconds_in_window) {
    const double x = seconds_in_window / 2.0;
    const double half_pi = 1.5707963267948966;
    return 0.4 * std::cos(x * half_pi) + 0.2 * std::sin(x * half_pi);
}

} // namespace

TEST_CASE("offline render: la ventana de crossfade da la curva de potencia constante") {
    TempDir dir;
    json song = crossfade_song(2.0);
    fill_crossfade_files(song, dir);
    auto req = base_request(song, 0.0, 5.0);
    req.outputs.push_back({dir.file("mix.wav"), {"ta", "tb"}});
    auto result = render_offline(req);
    REQUIRE_MESSAGE(result.is_ok(), (result.is_err() ? result.error() : ""));
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(out.at(24000, 0) == doctest::Approx(0.4f));                      // solo A
    CHECK(out.at(48000 + 1, 0) == doctest::Approx(0.4f).epsilon(1e-3));    // inicio de la ventana
    for (const double t : {0.25, 0.5, 1.0, 1.5, 1.75}) {
        CAPTURE(t);
        CHECK(out.at(static_cast<Frame>((1.0 + t) * 48000), 0)
              == doctest::Approx(expected_at(t)).epsilon(2e-3));
    }
    CHECK(out.at(4 * 48000, 0) == doctest::Approx(0.2f));                  // solo B
}

TEST_CASE("offline render: un rango que empieza dentro de la ventana usa la curva de esa posición") {
    TempDir dir;
    json song = crossfade_song(2.0);
    fill_crossfade_files(song, dir);
    auto req = base_request(song, 2.0, 4.0);   // arranca a mitad de la ventana
    req.outputs.push_back({dir.file("mix.wav"), {"ta", "tb"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(out.at(8, 0) == doctest::Approx(expected_at(1.0)).epsilon(2e-3));
    CHECK(out.at(24000, 0) == doctest::Approx(expected_at(1.5)).epsilon(2e-3));
    // El rango dura 2 s (96000 frames): a 1,5 s ya pasó la ventana, solo B.
    CHECK(out.at(72000, 0) == doctest::Approx(0.2f));
}

TEST_CASE("offline render: sin crossfade las regiones solapadas siguen sumando como antes") {
    TempDir dir;
    json song = crossfade_song(0.0);
    fill_crossfade_files(song, dir);
    auto req = base_request(song, 0.0, 5.0);
    req.outputs.push_back({dir.file("mix.wav"), {"ta", "tb"}});
    REQUIRE(render_offline(req).is_ok());
    const auto out = read_wav(dir.file("mix.wav"));
    CHECK(out.at(2 * 48000, 0) == doctest::Approx(0.6f));   // 0.4 + 0.2 sin curva
}
