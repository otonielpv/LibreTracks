// Cambios de tono audibles dentro de una canción: desde cada punto la región
// suena con otra transposición, sin cambiar de velocidad (va por Bungee).
#include <doctest/doctest.h>
#include <lt_engine/core/commands.h>
#include <lt_engine/render/pitch_resolution.h>

#include <variant>

using namespace lt;

namespace {
Song song_with_changes() {
    Song song;
    song.id = "s";
    song.end_frame = 480000;
    Region region;
    region.id = "r";
    region.start_frame = 0;
    region.end_frame = 480000;
    region.transpose_semitones = 0;
    region.warp_enabled = true;
    region.warp_source_bpm = 120.0;
    region.pitch_changes = {{96000, 2}, {240000, -1}};
    song.regions.push_back(region);
    return song;
}
Track track(TransposeBehavior behavior = TransposeBehavior::FollowsSongOrRegion) {
    Track t;
    t.id = "t";
    t.transpose_behavior = behavior;
    return t;
}
Clip clip() {
    Clip c;
    c.id = "c";
    c.source_id = "src";
    c.length_frames = 480000;
    return c;
}
} // namespace

TEST_CASE("pitch changes: la transposición sigue al último cambio") {
    const Song song = song_with_changes();
    CHECK(resolve_region_transpose(song, 0) == 0);
    CHECK(resolve_region_transpose(song, 95999) == 0);
    CHECK(resolve_region_transpose(song, 96000) == 2);
    CHECK(resolve_region_transpose(song, 300000) == -1);
    CHECK(resolve_effective_semitones(track(), clip(), song, 100000) == 2);
    // Una pista «no transponer» (clic, guía) los ignora, como siempre.
    CHECK(resolve_effective_semitones(track(TransposeBehavior::NeverTranspose), clip(), song, 100000) == 0);
}

TEST_CASE("pitch changes: la región nunca va por Direct aunque al principio no transponga") {
    const Song song = song_with_changes();
    CHECK_FALSE(is_neutral_warp(track(), clip(), song, 0));
    CHECK(resolve_pitch_render_decision(track(), clip(), song, 0).path == ClipPathKind::Stretched);
}

TEST_CASE("pitch changes: los comandos de regiones los llevan") {
    auto cmd = command_from_json(R"({"type":"SetSongRegions","song_id":"s","regions":[
        {"id":"r","start_frame":0,"end_frame":480000,"warp_enabled":true,"warp_source_bpm":120,
         "pitch_changes":[{"frame":240000,"semitones":-1},{"frame":96000,"semitones":2}]}]})");
    const auto& regions = std::get<CmdSetSongRegions>(cmd).regions;
    REQUIRE(regions.size() == 1);
    REQUIRE(regions[0].pitch_changes.size() == 2);
    CHECK(regions[0].pitch_changes[0].frame == 96000);
    CHECK(regions[0].pitch_changes[1].semitones == -1);
}
