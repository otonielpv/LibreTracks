// Plan crossfade-shape, paso 02: curva y punto de cruce del crossfade.
//
// La tabla de referencia es la de docs/plans/crossfade-shape/00-DISENO.md §3
// (generada con Python a doble precision). Los tests de formula son puros; la
// suma de un clip usa `crossfade_mix_clip` sobre buffers reales.

#include <doctest/doctest.h>
#include <lt_engine/core/commands.h>
#include <lt_engine/render/crossfade.h>
#include <lt_engine/render/crossfade_clip_mix.h>
#include <lt_engine/session/session.h>
#include <lt_engine/session/session_adapter.h>

#include <cmath>
#include <string>
#include <vector>

using namespace lt;

namespace {

constexpr Frame kLen = 48000;

struct Row { int curve; float p; float out[7]; float in[7]; };
constexpr double kXs[7] = { 0.0, 0.25, 0.35, 0.5, 0.65, 0.75, 1.0 };

// curva, cruce, out en x = 0, .25, .35, .5, .65, .75, 1 y luego in.
const Row kTable[] = {
    { 0, 0.50f, {1, 0.923880f, 0.852640f, 0.707107f, 0.522499f, 0.382683f, 0},
                {0, 0.382683f, 0.522499f, 0.707107f, 0.852640f, 0.923880f, 1} },
    { 0, 0.35f, {1, 0.846724f, 0.707107f, 0.568065f, 0.410413f, 0.297503f, 0},
                {0, 0.532032f, 0.707107f, 0.822984f, 0.911900f, 0.954721f, 1} },
    { 0, 0.65f, {1, 0.954721f, 0.911900f, 0.822984f, 0.707107f, 0.532032f, 0},
                {0, 0.297503f, 0.410413f, 0.568065f, 0.707107f, 0.846724f, 1} },
    { 1, 0.50f, {1, 0.75f, 0.65f, 0.5f, 0.35f, 0.25f, 0},
                {0, 0.25f, 0.35f, 0.5f, 0.65f, 0.75f, 1} },
    { 1, 0.35f, {1, 0.642857f, 0.5f, 0.384615f, 0.269231f, 0.192308f, 0},
                {0, 0.357143f, 0.5f, 0.615385f, 0.730769f, 0.807692f, 1} },
    { 1, 0.65f, {1, 0.807692f, 0.730769f, 0.615385f, 0.5f, 0.357143f, 0},
                {0, 0.192308f, 0.269231f, 0.384615f, 0.5f, 0.642857f, 1} },
    { 2, 0.50f, {1, 0.970031f, 0.903653f, 0.707107f, 0.428265f, 0.242980f, 0},
                {0, 0.242980f, 0.428265f, 0.707107f, 0.903653f, 0.970031f, 1} },
    { 2, 0.35f, {1, 0.896957f, 0.707107f, 0.495452f, 0.276615f, 0.151348f, 0},
                {0, 0.442118f, 0.707107f, 0.868635f, 0.960981f, 0.988481f, 1} },
    { 2, 0.65f, {1, 0.988481f, 0.960981f, 0.868635f, 0.707107f, 0.442118f, 0},
                {0, 0.151348f, 0.276615f, 0.495452f, 0.707107f, 0.896957f, 1} },
};

Region make_region(const char* id, Frame s, Frame e) {
    Region r;
    r.id = id;
    r.name = id;
    r.start_frame = s;
    r.end_frame = e;
    return r;
}

} // namespace

TEST_CASE("crossfade shape: gains table") {
    for (const Row& row : kTable) {
        for (int i = 0; i < 7; ++i) {
            const Frame pos = static_cast<Frame>(kXs[i] * kLen);
            const auto g = crossfade_gains(pos, kLen, row.curve, row.p);
            INFO("curve " << row.curve << " p " << row.p << " x " << kXs[i]);
            CHECK(std::abs(g.out - (row.out[i])) <= 1e-6);
            CHECK(std::abs(g.in - (row.in[i])) <= 1e-6);
        }
    }
}

TEST_CASE("crossfade shape: the default shape is bit for bit the old equal power") {
    for (Frame pos = 0; pos <= kLen; pos += 97) {
        const double x = static_cast<double>(pos) / static_cast<double>(kLen);
        const double angle = x * 1.57079632679489661923;
        const auto g = crossfade_gains(pos, kLen);
        CHECK(g.out == static_cast<float>(std::cos(angle)));
        CHECK(g.in == static_cast<float>(std::sin(angle)));
        const auto h = crossfade_gains(pos, kLen, 0, 0.5f);
        CHECK(h.out == g.out);
        CHECK(h.in == g.in);
    }
}

TEST_CASE("crossfade shape: constant power for equal power and S, constant sum for linear") {
    const float ps[] = { 0.25f, 0.35f, 0.5f, 0.65f, 0.75f };
    for (float p : ps) {
        for (int i = 0; i <= 200; ++i) {
            const Frame pos = kLen * i / 200;
            for (int curve : { 0, 2 }) {
                const auto g = crossfade_gains(pos, kLen, curve, p);
                CHECK(g.out * g.out + g.in * g.in == doctest::Approx(1.0).epsilon(1e-6));
            }
            const auto l = crossfade_gains(pos, kLen, 1, p);
            CHECK(l.out + l.in == doctest::Approx(1.0).epsilon(1e-6));
        }
    }
}

TEST_CASE("crossfade shape: the curves cross at the chosen point") {
    const Frame at = static_cast<Frame>(std::llround(0.35 * kLen));
    const auto g = crossfade_gains(at, kLen, 0, 0.35f);
    CHECK(std::abs(g.out - (0.707107f)) <= 1e-6);
    CHECK(std::abs(g.in - (0.707107f)) <= 1e-6);
}

TEST_CASE("crossfade shape: the sanitizers fall back to the defaults") {
    CHECK(sanitize_crossfade_curve(7) == 0);
    CHECK(sanitize_crossfade_curve(-1) == 0);
    CHECK(sanitize_crossfade_curve(1) == 1);
    CHECK(sanitize_crossfade_curve(2) == 2);
    CHECK(sanitize_crossfade_crossing(std::nan("")) == 0.5f);
    CHECK(sanitize_crossfade_crossing(2.0) == 0.75f);
    CHECK(sanitize_crossfade_crossing(-3.0) == 0.25f);
    CHECK(sanitize_crossfade_crossing(0.4) == doctest::Approx(0.4f));
}

namespace {

Song shaped_song(int curve, float crossing, Frame window = 96000) {
    Song song;
    song.id = "song";
    song.end_frame = 250000;
    song.regions.push_back(make_region("A", 0, 150000));
    song.regions.push_back(make_region("B", 54000, 250000));
    song.regions[1].crossfade_in_frames = window;
    song.regions[1].crossfade_curve = curve;
    song.regions[1].crossfade_crossing = crossing;
    return song;
}

} // namespace

// El corte en el codo mantiene la interpolacion por tramos fiel a la ganancia
// exacta por muestra.
TEST_CASE("crossfade shape: the clip mix follows the exact gain with a knee") {
    for (const char* owner_id : { "A", "B" }) {
        // El cruce se elige para que el codo NO caiga en la rejilla de 32
        // fotogramas: asi el corte es lo unico que evita el error.
        const Song song = shaped_song(2, 0.3512f);
        Clip clip;
        clip.id = "c";
        clip.owner_region_id = owner_id;
        clip.timeline_start_frame = 0;
        clip.length_frames = 250000;
        CrossfadeWindow w;
        REQUIRE(crossfade_window_in_range(song, 54000, 150000, w));
        const Region* owner = (std::string(owner_id) == "A") ? w.out : w.in;
        double worst = 0.0;
        constexpr int kBlock = 480;
        std::vector<float> ones(kBlock, 1.0f), l(kBlock), r(kBlock);
        for (Frame t0 = 54000 - kBlock; t0 < 150000 + kBlock; t0 += kBlock) {
            std::fill(l.begin(), l.end(), 0.0f);
            std::fill(r.begin(), r.end(), 0.0f);
            if (!crossfade_mix_clip(song, clip, t0, kBlock, 1.0f, ones.data(), ones.data(),
                                    l.data(), r.data()))
                continue;
            for (int f = 0; f < kBlock; ++f) {
                const Frame at = t0 + f;
                const float exact = (at >= w.start && at < w.end())
                    ? crossfade_owner_gain(w, *owner, at, 1.0f) : 1.0f;
                worst = std::max(worst, static_cast<double>(std::abs(l[f] - exact)));
            }
        }
        // Con el corte: ~2e-6 (curvatura de la S). Sin el: ~9e-5.
        CHECK(worst <= 5e-6);
    }
}

TEST_CASE("crossfade shape: short mode ignores the shape of the outgoing song") {
    const Song plain = shaped_song(0, 0.5f);
    const Song shaped = shaped_song(1, 0.65f);
    CrossfadeWindow wp, ws;
    REQUIRE(crossfade_window_in_range(plain, 60000, 60001, wp));
    REQUIRE(crossfade_window_in_range(shaped, 60000, 60001, ws));
    for (Frame f = 54000; f < 54000 + 30000; f += 251) {
        const float a = crossfade_owner_gain(wp, *wp.out, f, 1.0f, true, 24000);
        const float b = crossfade_owner_gain(ws, *ws.out, f, 1.0f, true, 24000);
        CHECK(a == b);
    }
}

TEST_CASE("crossfade shape: the master eq changes at the crossing point") {
    Session session;
    session.songs.push_back(shaped_song(0, 0.35f));
    const Frame cross = 54000 + static_cast<Frame>(std::llround(96000 * 0.35f));
    CHECK(master_eq_region_at(session, cross - 1)->id == "A");
    CHECK(master_eq_region_at(session, cross)->id == "B");
    Session centre;
    centre.songs.push_back(shaped_song(0, 0.5f));
    CHECK(master_eq_region_at(centre, 54000 + 48000 - 1)->id == "A");
    CHECK(master_eq_region_at(centre, 54000 + 48000)->id == "B");
}

TEST_CASE("crossfade shape: the three command parsers carry the shape and clean junk") {
    const std::string tail = R"(,"markers":[],"bpm":128.0,"beats_per_bar":4,"beat_unit":4,
                                "tempo_markers":[],"time_signature_markers":[]})";
    auto region = [](const std::string& extra) {
        return std::string(R"({"id":"B","name":"B","start_frame":0,"end_frame":100,)") + extra + "}";
    };
    auto regions_of = [&](const std::string& item) {
        std::vector<std::pair<int, float>> values;
        auto a = command_from_json(
            std::string(R"({"type":"SetSongRegions","song_id":"s","regions":[)") + item + "]}");
        auto& ra = std::get<CmdSetSongRegions>(a).regions.at(0);
        values.emplace_back(ra.crossfade_curve, ra.crossfade_crossing);
        auto b = command_from_json(
            std::string(R"({"type":"SetSongTimelineWindow","song_id":"s","clips":[],"regions":[)")
            + item + "]" + tail);
        auto& rb = std::get<CmdSetSongTimelineWindow>(b).regions.at(0);
        values.emplace_back(rb.crossfade_curve, rb.crossfade_crossing);
        auto c = command_from_json(
            std::string(R"({"type":"UpsertSongTracks","song_id":"s","tracks":[],"sources":[],"regions":[)")
            + item + "]" + tail);
        auto& rc = std::get<CmdUpsertSongTracks>(c).regions.at(0);
        values.emplace_back(rc.crossfade_curve, rc.crossfade_crossing);
        return values;
    };
    for (auto [curve, crossing] : regions_of(region(R"("crossfade_curve":2,"crossfade_crossing":0.35)"))) {
        CHECK(curve == 2);
        CHECK(crossing == doctest::Approx(0.35f));
    }
    for (auto [curve, crossing] : regions_of(region(R"("crossfade_curve":7,"crossfade_crossing":"x")"))) {
        CHECK(curve == 0);
        CHECK(crossing == 0.5f);
    }
    for (auto [curve, crossing] : regions_of(region(R"("crossfade_curve":1,"crossfade_crossing":2)"))) {
        CHECK(curve == 1);
        CHECK(crossing == 0.75f);
    }
    for (auto [curve, crossing] : regions_of(region(R"("crossfade_curve":null,"crossfade_crossing":null)"))) {
        CHECK(curve == 0);
        CHECK(crossing == 0.5f);
    }
    for (auto [curve, crossing] : regions_of(region(R"("x":1)"))) {
        CHECK(curve == 0);
        CHECK(crossing == 0.5f);
    }
}

TEST_CASE("crossfade shape: the session adapter reads the shape and tolerates junk") {
    auto load = [](const std::string& extra) {
        const std::string json = std::string(R"({"id":"p","songs":[{"id":"s","duration_seconds":20.0,"regions":[)")
            + R"({"id":"A","name":"A","startSeconds":0.0,"endSeconds":10.0},)"
            + R"({"id":"B","name":"B","startSeconds":8.0,"endSeconds":20.0,"crossfadeSeconds":2.0)" + extra
            + "}]}]}";
        auto result = session_from_project_json(json, 48000);
        REQUIRE(result.is_ok());
        return result.take().songs.at(0).regions.at(1);
    };
    auto good = load(R"(,"crossfadeCurve":1,"crossfadeCrossing":0.35)");
    CHECK(good.crossfade_curve == 1);
    CHECK(good.crossfade_crossing == doctest::Approx(0.35f));
    auto junk = load(R"(,"crossfadeCurve":9,"crossfadeCrossing":"x")");
    CHECK(junk.crossfade_curve == 0);
    CHECK(junk.crossfade_crossing == 0.5f);
    auto wild = load(R"(,"crossfadeCrossing":3)");
    CHECK(wild.crossfade_crossing == 0.75f);
    auto none = load("");
    CHECK(none.crossfade_curve == 0);
    CHECK(none.crossfade_crossing == 0.5f);
}
