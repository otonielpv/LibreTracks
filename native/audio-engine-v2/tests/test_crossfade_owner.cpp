// Plan crossfade, paso 04: el motor sabe de qué canción es cada clip.
//
// Dentro de la ventana de un crossfade dos regiones se solapan y la posición
// es ambigua: `region_at_frame` devuelve la primera. Estos tests fijan que el
// tono, el warp y NeverTranspose se resuelven por el DUEÑO del clip
// (`region_of_clip`) y que sin crossfade nada cambia.

#include <doctest/doctest.h>
#include <lt_engine/core/commands.h>
#include <lt_engine/diagnostics/rt_guard.h>
#include <lt_engine/render/pitch_resolution.h>
#include <lt_engine/session/session_adapter.h>

#include <string>

using namespace lt;

namespace {

constexpr Frame kEnd = 480000;

Region make_region(const char* id, Frame start, Frame end, Semitones transpose,
                   bool warp = false, double source_bpm = 0.0) {
    Region r;
    r.id = id;
    r.name = id;
    r.start_frame = start;
    r.end_frame = end;
    r.transpose_semitones = transpose;
    r.warp_enabled = warp;
    r.warp_source_bpm = source_bpm;
    return r;
}

Track make_track(TransposeBehavior behavior = TransposeBehavior::FollowsSongOrRegion) {
    Track t;
    t.id = "t";
    t.transpose_behavior = behavior;
    return t;
}

Clip make_clip(const char* id, Frame start, const char* owner = "") {
    Clip c;
    c.id = id;
    c.source_id = "src";
    c.timeline_start_frame = start;
    c.length_frames = 96000;
    c.owner_region_id = owner;
    return c;
}

// A: [0, 250000) +2 ; B: [200000, 480000) -3 con warp 100 -> 120 bpm. La
// ventana es [200000, 250000).
Song overlapped_song() {
    Song song;
    song.id = "song";
    song.end_frame = kEnd;
    song.bpm = 120.0;
    song.regions.push_back(make_region("A", 0, 250000, 2));
    song.regions.push_back(make_region("B", 200000, kEnd, -3, true, 100.0));
    song.regions[1].crossfade_in_frames = 50000;
    return song;
}

} // namespace

// C1 -- sin crossfade, region_of_clip es region_at_frame en cada fotograma y la
// decisión es la de siempre.
TEST_CASE("crossfade 04: without owners the resolution is exactly the positional one") {
    Song song;
    song.id = "song";
    song.end_frame = kEnd;
    song.bpm = 120.0;
    song.regions.push_back(make_region("A", 0, 200000, 2));
    song.regions.push_back(make_region("B", 200000, kEnd, -3, true, 100.0));
    const Track track = make_track();
    const Track never = make_track(TransposeBehavior::NeverTranspose);
    const Clip clip = make_clip("c", 0);

    for (Frame frame = 0; frame < kEnd + 2000; frame += 997) {
        CHECK(region_of_clip(song, clip, frame) == region_at_frame(song, frame));
        CHECK(resolve_region_transpose(song, clip, frame) == resolve_region_transpose(song, frame));
        CHECK(resolve_warp_time_ratio(song, clip, frame) == resolve_warp_time_ratio(song, frame));
        CHECK(warp_map_region_at(song, clip, frame) == warp_map_region_at(song, frame));
        for (const Track* t : {&track, &never}) {
            const auto d = resolve_pitch_render_decision(*t, clip, song, frame);
            CHECK(d.effective_semitones == resolve_effective_semitones(*t, clip, song, frame)
                  - 0 * 1);
        }
    }
}

// C2 -- un clip de B dentro de la ventana resuelve el tono y el warp de B; uno
// de A, los de A. `region_at_frame` devolvería A para los dos.
TEST_CASE("crossfade 04: inside the window each clip resolves its own song") {
    const Song song = overlapped_song();
    const Track track = make_track();
    const Frame inside = 225000;
    REQUIRE(region_at_frame(song, inside)->id == "A");   // el problema que se resuelve

    const Clip of_b = make_clip("cb", 200000, "B");
    const Clip of_a = make_clip("ca", 150000, "A");

    const auto db = resolve_pitch_render_decision(track, of_b, song, inside);
    CHECK(db.effective_semitones == -3);
    CHECK(db.warp_active);
    CHECK(db.warp_time_ratio == doctest::Approx(1.2));

    const auto da = resolve_pitch_render_decision(track, of_a, song, inside);
    CHECK(da.effective_semitones == 2);
    CHECK_FALSE(da.warp_active);

    // NeverTranspose + warp de B: ignora los semitonos de B, no los de A.
    const Track never = make_track(TransposeBehavior::NeverTranspose);
    CHECK(resolve_effective_semitones(never, of_b, song, inside) == 0);
    CHECK(resolve_effective_semitones(never, of_a, song, inside) == 2);
    CHECK(resolve_pitch_render_decision(never, of_b, song, inside).effective_semitones == 0);
}

// C3 -- el campo hace falta: sin dueño explícito un clip de A que empieza en la
// ventana se resuelve por posición (A, la primera) y el de B también.
TEST_CASE("crossfade 04: explicit owner wins, without it the position decides") {
    const Song song = overlapped_song();
    const Frame inside = 230000;

    const Clip explicit_a = make_clip("a", 210000, "A");
    const Clip explicit_b = make_clip("b", 210000, "B");
    const Clip positional = make_clip("p", 210000);
    CHECK(region_of_clip(song, explicit_a, inside)->id == "A");
    CHECK(region_of_clip(song, explicit_b, inside)->id == "B");
    CHECK(region_of_clip(song, positional, inside)->id == "A");   // primera que cubre

    // Un dueño que ya no existe cae a la posición, no a nullptr.
    const Clip stale = make_clip("s", 210000, "gone");
    CHECK(region_of_clip(song, stale, inside) == region_at_frame(song, inside));

    // Fuera de la ventana el dueño explícito sigue mandando.
    CHECK(region_of_clip(song, explicit_b, 300000)->id == "B");
}

TEST_CASE("crossfade 04: regions_at_frame returns outgoing then incoming") {
    const Song song = overlapped_song();
    const Region* out[2] = {nullptr, nullptr};
    CHECK(regions_at_frame(song, 100000, out) == 1);
    CHECK(out[0]->id == "A");
    CHECK(regions_at_frame(song, 230000, out) == 2);
    CHECK(out[0]->id == "A");
    CHECK(out[1]->id == "B");
    CHECK(regions_at_frame(song, 300000, out) == 1);
    CHECK(out[0]->id == "B");
    CHECK(regions_at_frame(song, kEnd + 10, out) == 0);

    // El orden no depende del orden del vector.
    Song reversed = song;
    std::swap(reversed.regions[0], reversed.regions[1]);
    CHECK(regions_at_frame(reversed, 230000, out) == 2);
    CHECK(out[0]->id == "A");
    CHECK(out[1]->id == "B");
}

// C4 -- parsers: con y sin los campos, null y campos desconocidos.
TEST_CASE("crossfade 04: every region and clip parser reads the new fields") {
    const std::string region_with =
        R"({"id":"B","name":"B","start_frame":200000,"end_frame":480000,
            "crossfade_in_frames":50000,"unknown_future_field":{"x":1}})";
    const std::string region_null =
        R"({"id":"B","name":"B","start_frame":200000,"end_frame":480000,"crossfade_in_frames":null})";
    const std::string region_without =
        R"({"id":"B","name":"B","start_frame":200000,"end_frame":480000})";
    const std::string tail = R"(,"markers":[],"bpm":128.0,"beats_per_bar":4,"beat_unit":4,
                                "tempo_markers":[],"time_signature_markers":[]})";

    auto regions_of = [&](const std::string& region) {
        std::vector<Frame> values;
        auto a = command_from_json(
            std::string(R"({"type":"SetSongRegions","song_id":"s","regions":[)") + region + "]}");
        values.push_back(std::get<CmdSetSongRegions>(a).regions.at(0).crossfade_in_frames);
        auto b = command_from_json(
            std::string(R"({"type":"SetSongTimelineWindow","song_id":"s","clips":[],"regions":[)")
            + region + "]" + tail);
        values.push_back(std::get<CmdSetSongTimelineWindow>(b).regions.at(0).crossfade_in_frames);
        auto c = command_from_json(
            std::string(R"({"type":"UpsertSongTracks","song_id":"s","tracks":[],"sources":[],"regions":[)")
            + region + "]" + tail);
        values.push_back(std::get<CmdUpsertSongTracks>(c).regions.at(0).crossfade_in_frames);
        return values;
    };
    for (Frame v : regions_of(region_with)) CHECK(v == 50000);
    for (Frame v : regions_of(region_without)) CHECK(v == 0);
    // `null` en el campo: el lector tolerante lo trata como ausente o lo
    // rechaza igual en los tres; lo que no puede es dar tres respuestas.
    // (nlohmann::value() con null devuelve el valor por defecto.)
    for (Frame v : regions_of(region_null)) CHECK(v == 0);

    const std::string clip_with =
        R"({"id":"c","track_id":"t","source_id":"s","timeline_start_frame":0,"source_start_frame":0,
            "length_frames":100,"owner_region_id":"B","unknown":1})";
    const std::string clip_without =
        R"({"id":"c","track_id":"t","source_id":"s","timeline_start_frame":0,"source_start_frame":0,
            "length_frames":100})";
    auto owners_of = [&](const std::string& clip) {
        std::vector<std::string> values;
        auto a = command_from_json(
            std::string(R"({"type":"SetSongClips","song_id":"s","clips":[)") + clip + "]}");
        values.push_back(std::get<CmdSetSongClips>(a).clips.at(0).owner_region_id);
        auto b = command_from_json(
            std::string(R"({"type":"SetSongTimelineWindow","song_id":"s","clips":[)") + clip
            + R"(],"regions":[])" + tail);
        values.push_back(std::get<CmdSetSongTimelineWindow>(b).clips.at(0).owner_region_id);
        auto c = command_from_json(
            std::string(R"({"type":"UpsertSongTracks","song_id":"s","tracks":[{"id":"t","clips":[)")
            + clip + R"(]}],"sources":[],"regions":[])" + tail);
        values.push_back(std::get<CmdUpsertSongTracks>(c).tracks.at(0).clips.at(0).owner_region_id);
        return values;
    };
    for (const auto& v : owners_of(clip_with)) CHECK(v == "B");
    for (const auto& v : owners_of(clip_without)) CHECK(v.empty());
}

TEST_CASE("crossfade 04: the session adapter reads crossfadeSeconds and ownerRegionId") {
    auto result = session_from_project_json(R"({
      "id": "project",
      "songs": [{
        "id": "song",
        "duration_seconds": 10.0,
        "regions": [
          {"id":"A","name":"A","startSeconds":0.0,"endSeconds":6.0,"transposeSemitones":2},
          {"id":"B","name":"B","startSeconds":4.0,"endSeconds":10.0,"transposeSemitones":-3,
           "crossfadeSeconds":2.0,"somethingNew":[1,2]}
        ],
        "tracks": [{
          "id": "track",
          "clips": [
            {"id":"ca","sourceId":"s","filePath":"s.wav","timelineStartSeconds":0.0,"duration_seconds":6.0,
             "ownerRegionId":"A"},
            {"id":"cb","sourceId":"s","filePath":"s.wav","timelineStartSeconds":4.0,"duration_seconds":6.0,
             "ownerRegionId":null}
          ]
        }]
      }]
    })", 48000);
    REQUIRE(result.is_ok());
    const auto session = result.take();
    const auto& song = session.songs[0];
    REQUIRE(song.regions.size() == 2);
    CHECK(song.regions[0].crossfade_in_frames == 0);
    CHECK(song.regions[1].crossfade_in_frames == 96000);
    const auto& clips = song.tracks[0].clips;
    REQUIRE(clips.size() == 2);
    CHECK(clips[0].owner_region_id == "A");
    CHECK(clips[1].owner_region_id.empty());
}

// C5 -- las dos funciones nuevas no asignan memoria en el hilo de audio.
TEST_CASE("crossfade 04: regions_at_frame and region_of_clip never allocate") {
    const Song song = overlapped_song();
    const Clip owned = make_clip("o", 210000, "B");
    const Clip positional = make_clip("p", 210000);
    const Track track = make_track();
    volatile int sink = 0;

    lt::rt::reset_violations();
    {
        lt::rt::ScopedRealtimeSection section;
        const Region* out[2];
        for (Frame frame = 0; frame < kEnd; frame += 1013) {
            sink = sink + regions_at_frame(song, frame, out);
            sink = sink + (region_of_clip(song, owned, frame) != nullptr);
            sink = sink + (region_of_clip(song, positional, frame) != nullptr);
            sink = sink + resolve_pitch_render_decision(track, owned, song, frame).effective_semitones;
        }
    }
    const auto found = lt::rt::violations();
    CHECK(found.allocations == 0);
    CHECK(found.deallocations == 0);
}
