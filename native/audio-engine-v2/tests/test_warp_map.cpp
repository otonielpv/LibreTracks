// Automatización de tempo dentro de una canción: marcas que cambian la
// velocidad del audio. Rust calcula los tramos (libretracks_core::warp_map) y
// el motor los usa para decidir qué parte de la grabación lee en cada bloque.
// Estas pruebas fijan la fórmula del motor (session/warp_map.h) con los mismos
// casos que las de Rust, y que todos los lectores comparten la regla.
#include <doctest/doctest.h>
#include <lt_engine/core/commands.h>
#include <lt_engine/render/pitch_resolution.h>
#include <lt_engine/session/warp_map.h>

#include <string>
#include <variant>
#include <vector>

using namespace lt;

namespace {

constexpr double kSR = 48000.0;

WarpSegment segment(double view_start_s, double view_end_s, double source_start_s,
                    double source_end_s, double t0, double t1, double s0, double s1) {
    WarpSegment s;
    s.view_start = view_start_s * kSR;
    s.view_end = view_end_s * kSR;
    s.source_start = source_start_s * kSR;
    s.source_end = source_end_s * kSR;
    s.target = {s.view_start, s.view_end, t0, t1};
    s.source = {s.source_start, s.source_end, s0, s1};
    return s;
}

// Grabada a 120; hasta el segundo 30 suena igual, desde ahí a 60 (al 50 %):
// los 30 s grabados que quedan duran 60.
std::vector<WarpSegment> slow_down_at_30() {
    return {
        segment(0.0, 30.0, 0.0, 30.0, 120.0, 120.0, 120.0, 120.0),
        segment(30.0, 90.0, 30.0, 60.0, 60.0, 60.0, 120.0, 120.0),
    };
}

Song song_with_region(std::vector<WarpSegment> segments) {
    Song song;
    song.id = "song";
    song.start_frame = 0;
    song.end_frame = static_cast<Frame>(90.0 * kSR);
    Region region;
    region.id = "r";
    region.start_frame = 0;
    region.end_frame = static_cast<Frame>(90.0 * kSR);
    region.warp_enabled = true;
    region.warp_source_bpm = 120.0;
    region.warp_segments = std::move(segments);
    song.regions.push_back(region);
    return song;
}

Clip clip_at(double start_s) {
    Clip clip;
    clip.id = "clip";
    clip.source_id = "source";
    clip.timeline_start_frame = static_cast<Frame>(start_s * kSR);
    clip.length_frames = static_cast<Frame>(90.0 * kSR);
    return clip;
}

Track track() {
    Track t;
    t.id = "track";
    return t;
}

} // namespace

TEST_CASE("warp map: un cambio de velocidad lee la grabación al ritmo nuevo") {
    const auto segments = slow_down_at_30();
    CHECK(warp_map_source_at_view(segments, 20.0 * kSR) == doctest::Approx(20.0 * kSR));
    CHECK(warp_map_source_at_view(segments, 50.0 * kSR) == doctest::Approx(40.0 * kSR));
    CHECK(warp_map_source_at_view(segments, 90.0 * kSR) == doctest::Approx(60.0 * kSR));
    // Después del último tramo, ritmo 1 desde su borde.
    CHECK(warp_map_source_at_view(segments, 100.0 * kSR) == doctest::Approx(70.0 * kSR));
    CHECK(warp_map_ratio_at_view(segments, 10.0 * kSR) == doctest::Approx(1.0));
    CHECK(warp_map_ratio_at_view(segments, 50.0 * kSR) == doctest::Approx(0.5));
    // Fuera de los tramos el llamante usa su ritmo de siempre.
    CHECK(warp_map_ratio_at_view(segments, 95.0 * kSR) == 0.0);
}

TEST_CASE("warp map: en una rampa el clic y la grabación llevan los mismos pulsos") {
    // Grabada a 120; el tempo que suena baja en rampa de 120 a 60 sobre 20
    // pulsos grabados (10 s): dura 20·60/90 = 13,33 s.
    const double length = 20.0 * 60.0 / 90.0;
    const std::vector<WarpSegment> segments = {
        segment(0.0, length, 0.0, 10.0, 120.0, 60.0, 120.0, 120.0)};
    const auto& s = segments.front();
    for (double source_s : {0.0, 1.0, 3.7, 6.2, 9.99}) {
        // Busca el instante de vista que lleva esos pulsos y vuelve.
        const double quarters = source_s * 2.0;
        const double view = s.target.seconds_after(s.view_start, quarters * kSR);
        CHECK(warp_map_source_at_view(segments, view) == doctest::Approx(source_s * kSR).epsilon(1e-9));
    }
    CHECK(warp_map_ratio_at_view(segments, 0.0) == doctest::Approx(1.0));
    CHECK(warp_map_ratio_at_view(segments, length * kSR - 1.0) == doctest::Approx(0.5).epsilon(1e-4));
}

TEST_CASE("warp map: el clip lee por el mapa de su región, no con un ritmo fijo") {
    const Song song = song_with_region(slow_down_at_30());
    const Clip clip = clip_at(0.0);
    // A los 50 s de vista el clip ha consumido 40 s de grabación, no 50.
    CHECK(clip_source_offset_frames(song, clip, static_cast<Frame>(50.0 * kSR), 1.0)
          == doctest::Approx(40.0 * kSR));
    // Un clip que empieza tarde cuenta desde su propio arranque.
    const Clip late = clip_at(40.0);
    CHECK(clip_source_offset_frames(song, late, static_cast<Frame>(50.0 * kSR), 1.0)
          == doctest::Approx(5.0 * kSR));
    // El ritmo que ve Bungee es el del instante.
    CHECK(resolve_warp_time_ratio(song, static_cast<Frame>(10.0 * kSR)) == doctest::Approx(1.0));
    CHECK(resolve_warp_time_ratio(song, static_cast<Frame>(50.0 * kSR)) == doctest::Approx(0.5));
}

TEST_CASE("warp map: un clip en una región con automatización nunca va por Direct") {
    // Aunque al principio el ritmo sea 1, Direct leería la fuente como si no
    // fuera a cambiar de velocidad.
    const Song song = song_with_region(slow_down_at_30());
    const Clip clip = clip_at(0.0);
    CHECK_FALSE(is_neutral_warp(track(), clip, song, 0));
    const auto decision = resolve_pitch_render_decision(track(), clip, song, 0);
    CHECK(decision.path == ClipPathKind::Stretched);
    // La voz se prepara con el ritmo del inicio de la región, sea donde sea el
    // cabezal: moverlo no parece un cambio de mapeo.
    CHECK(stable_warp_ratio(song, static_cast<Frame>(50.0 * kSR), 0.5) == doctest::Approx(1.0));
}

TEST_CASE("warp map: sin tramos todo sigue con el ritmo único") {
    Song song = song_with_region({});
    song.bpm = 132.0;
    const Clip clip = clip_at(0.0);
    CHECK(clip_source_offset_frames(song, clip, static_cast<Frame>(10.0 * kSR), 1.1)
          == doctest::Approx(11.0 * kSR));
    CHECK(stable_warp_ratio(song, 0, 1.1) == doctest::Approx(1.1));
}

TEST_CASE("warp map: todos los lectores de regiones conservan los tramos") {
    const char* region = R"({"id":"r","name":"A","start_frame":0,"end_frame":4320000,
        "warp_enabled":true,"warp_source_bpm":120.0,
        "warp_segments":[
          {"view_start":1440000,"view_end":4320000,"source_start":1440000,"source_end":2880000,
           "target_start_bpm":60,"target_end_bpm":60,"source_start_bpm":120,"source_end_bpm":120},
          {"view_start":0,"view_end":1440000,"source_start":0,"source_end":1440000,
           "target_start_bpm":120,"target_end_bpm":120,"source_start_bpm":120,"source_end_bpm":120},
          {"view_start":10,"view_end":5,"source_start":0,"source_end":1,
           "target_start_bpm":120,"target_end_bpm":120,"source_start_bpm":120,"source_end_bpm":120}
        ]})";
    auto check = [](const auto& regions) {
        REQUIRE(regions.size() == 1);
        const auto& segments = regions[0].warp_segments;
        // El tramo inválido se descarta y los demás quedan ordenados.
        REQUIRE(segments.size() == 2);
        CHECK(segments[0].view_start == 0.0);
        CHECK(segments[1].target.start_bpm == 60.0);
        CHECK(segments[1].source.start_bpm == 120.0);
        // 75 s de vista: 30 s a ritmo 1 y 45 s a la mitad = 52,5 s grabados.
        CHECK(warp_map_source_at_view(segments, 3600000.0) == doctest::Approx(2520000.0));
    };
    const std::string tail = R"(,"markers":[],"bpm":120.0,"beats_per_bar":4,"beat_unit":4,
                                "tempo_markers":[],"time_signature_markers":[]})";
    auto regions_cmd = command_from_json(
        std::string(R"({"type":"SetSongRegions","song_id":"s","regions":[)") + region + "]}");
    check(std::get<CmdSetSongRegions>(regions_cmd).regions);
    auto window_cmd = command_from_json(
        std::string(R"({"type":"SetSongTimelineWindow","song_id":"s","clips":[],"regions":[)")
        + region + "]" + tail);
    check(std::get<CmdSetSongTimelineWindow>(window_cmd).regions);
    auto upsert_cmd = command_from_json(
        std::string(R"({"type":"UpsertSongTracks","song_id":"s","tracks":[],"sources":[],"regions":[)")
        + region + "]" + tail);
    check(std::get<CmdUpsertSongTracks>(upsert_cmd).regions);
}
