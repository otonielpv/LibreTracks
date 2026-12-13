// bungee_voice_manager_tests.cpp
//
// Phase 2 tests: the voice manager correctly builds, finds, and rebuilds
// voices in response to session/seek/transpose events.

#include "test_audio_fixtures.h"

#include <doctest/doctest.h>
#include <lt_engine/pitch/bungee_voice_manager.h>
#include <lt_engine/session/session.h>
#include <lt_engine/sources/source_manager.h>

#include <vector>
#include <thread>
#include <chrono>

using namespace lt;

namespace {

constexpr int kSR       = test::kFixtureSampleRate;
constexpr int kChannels = 2;
constexpr int kBlock    = 480;

Session make_one_transposed_clip_session(Semitones semitones) {
    Session s;
    s.id          = "s";
    s.sample_rate = kSR;
    Source src;
    src.id        = "src1";
    src.file_path = "";
    s.sources.push_back(src);
    Song song;
    song.id          = "song1";
    song.name        = "song";
    song.start_frame = 0;
    song.end_frame   = kSR * 4;
    song.bpm         = 120.0;
    song.transpose_semitones = semitones;
    // Under the post-Phase-4 contract a Bungee voice is only built when the
    // clip lives in a warp-active region (pitch-only-no-warp now goes through
    // the cheap Varispeed render path). Wrap the whole song in a warp region
    // so these voice-lifecycle tests still exercise the manager. The
    // region's own transpose is left at 0 so the song-level transpose still
    // drives the test's pitch parameter.
    Region region;
    region.id              = "region1";
    region.name            = "region";
    region.start_frame     = 0;
    region.end_frame       = kSR * 4;
    region.warp_enabled    = true;
    region.warp_source_bpm = 100.0;
    song.regions.push_back(region);
    Track track;
    track.id   = "trk1";
    track.kind = TrackKind::Audio;
    track.transpose_behavior = TransposeBehavior::FollowsSongOrRegion;
    track.clips.push_back(Clip{"clip1", "src1", /*tl*/0, /*src*/0, kSR * 4});
    song.tracks.push_back(track);
    s.songs.push_back(song);
    return s;
}

bool register_loaded_source(SourceManager& sm, const Id& id, Frame frames) {
    sm.register_source(id, "");
    auto pcm = test::make_stereo_sine(frames, 440.0, 0.5f);
    return sm.store_decoded_source(id, std::move(pcm), kChannels, kSR, frames).is_ok();
}

} // namespace

TEST_CASE("BungeeVoiceManager prepares cleanly") {
    BungeeVoiceManager mgr;
    const bool ok = mgr.prepare(kSR, kChannels, kBlock);
#if LT_ENGINE_HAVE_BUNGEE
    CHECK(ok);
    CHECK(mgr.is_available());
#else
    CHECK_FALSE(ok);
    CHECK_FALSE(mgr.is_available());
#endif
}

TEST_CASE("rebuild_for_session creates a voice for a transposed clip") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;  // stub build path

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(/*semitones=*/-2);
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);

    BungeePitchVoice* v = mgr.voice_for("clip1");
#if LT_ENGINE_HAVE_BUNGEE
    CHECK(v != nullptr);
    if (v) CHECK(v->is_ready());
#endif
    // Wrong clip id — no voice.
    CHECK(mgr.voice_for("clip_other") == nullptr);
}

TEST_CASE("voice pointer survives a transpose change (no rebuild)") {
    // Voices are keyed per-clip, not per-(clip, semitones). A pitch change
    // must NOT recreate the voice — the audio thread passes the new pitch
    // via Bungee's per-grain pitch_scale parameter instead. This test
    // protects against re-introducing the ~200 ms silence on transpose.
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(/*semitones=*/-2);
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);
    BungeePitchVoice* before = mgr.voice_for("clip1");

    // Mutate the session's transpose (simulating a region transpose change)
    // and rebuild_for_session at the same playhead. The voice for "clip1"
    // must be the same pointer — pitch parameter is handled at render time.
    session.songs[0].transpose_semitones = +3;
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);
    BungeePitchVoice* after = mgr.voice_for("clip1");

#if LT_ENGINE_HAVE_BUNGEE
    CHECK(before != nullptr);
    CHECK(after  != nullptr);
    CHECK(before == after);
#endif
}

TEST_CASE("region transpose retimes the warm voice in place, preserving phase") {
    // Regression: changing a region's key while warp was ON used to route
    // through build_seek_voice_map (destroy + rebuild at the current playhead),
    // which restarts the Bungee pipeline from its ~210ms structural latency.
    // The metronome / voice-guide render directly at the timeline frame with no
    // such reset, so the tracks slid out of phase with the click the instant
    // the user transposed. The fix routes a pure pitch change through
    // retime_existing_for_session, which — because pitch is NOT part of a
    // voice's clip mapping — leaves the warm pipeline (and its source cursor)
    // untouched. This test locks in that the voice pointer AND its source
    // cursor survive a transpose, unlike a genuine seek.
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(/*semitones=*/-2);
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);

#if LT_ENGINE_HAVE_BUNGEE
    BungeePitchVoice* before = mgr.voice_for("clip1");
    REQUIRE(before != nullptr);
    // Advance the warm voice so its source cursor is non-trivial (mimics the
    // engine having rendered a few blocks of warped audio before the user
    // reaches for the key control).
    const long long fed_before = before->fed_through();

    // Simulate CmdSetRegionTranspose's new path: mutate the region's transpose
    // and retime the existing voices at the same playhead.
    session.songs[0].regions[0].transpose_semitones = +5;
    mgr.retime_existing_for_session(session, sm, /*playhead=*/0, /*live=*/false);

    BungeePitchVoice* after = mgr.voice_for("clip1");
    CHECK(after == before);                       // same warm voice, not rebuilt
    CHECK(after->fed_through() == fed_before); // phase preserved (no reset)
#endif
}

// The contract the desktop side depends on when it labels an update Preview or
// Commit.
//
// A commit MUST reposition a voice whose clip mapping moved; a preview must
// leave it alone, because re-anchoring on every tick of a drag is audible. The
// flag used to be inferred from whether an undo entry was written, so the warp
// toggle -- which deliberately skips history -- arrived labelled as a drag in
// progress. The session and the transport moved to the warped geometry, the
// voices stayed on the old mapping, and nothing came afterwards to fix them:
// that is what "the click desyncs the moment I turn warp on" was.
TEST_CASE("retime repositions a moved clip on commit but not on preview") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(/*semitones=*/0);
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);

#if LT_ENGINE_HAVE_BUNGEE
    BungeePitchVoice* voice = mgr.voice_for("clip1");
    REQUIRE(voice != nullptr);
    const long long fed_at_start = voice->fed_through();

    // Move the clip: exactly the kind of mapping change a warp toggle produces
    // when it remaps every clip and region by the new ratio.
    session.songs[0].tracks[0].clips[0].source_start_frame = kSR;

    // Preview: a gesture is still in progress, so the voice keeps playing.
    mgr.retime_existing_for_session(session, sm, /*playhead=*/0, /*live=*/true);
    CHECK(mgr.voice_for("clip1") == voice);
    CHECK(voice->fed_through() == fed_at_start);

    // Commit: the edit is settled, so the voice must follow the clip. Without
    // this the engine renders the new geometry through a voice still reading
    // the old source position, for as long as playback continues.
    mgr.retime_existing_for_session(session, sm, /*playhead=*/0, /*live=*/false);
    CHECK(mgr.voice_for("clip1") == voice);   // repositioned, not rebuilt
    CHECK(voice->fed_through() != fed_at_start);
    // Anchored on the clip's new source start, plus the pipeline lead it keeps.
    CHECK(voice->fed_through()
          == static_cast<long long>(kSR) + voice->feed_lead_frames());
#endif
}

TEST_CASE("rebuild_for_seek replaces voices at the new playhead") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(/*semitones=*/-2);
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);
    BungeePitchVoice* before = mgr.voice_for("clip1");

    // Seek to 1 second into the clip.
    mgr.rebuild_for_seek(/*target*/kSR * 1, session, sm);
    BungeePitchVoice* after = mgr.voice_for("clip1");

#if LT_ENGINE_HAVE_BUNGEE
    CHECK(before != nullptr);
    CHECK(after  != nullptr);
    // rebuild_for_seek per Bungee issue #16 destroys and reconstructs voices,
    // so the pointer must differ.
    CHECK(before != after);
#else
    CHECK(before == nullptr);
    CHECK(after  == nullptr);
#endif
}

TEST_CASE("build_seek_voice_map does not publish before the transport seek commits") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(/*semitones=*/-2);
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);
    BungeePitchVoice* before = mgr.voice_for("clip1");

    auto prepared = mgr.build_seek_voice_map(/*target*/kSR * 1, session, sm);
    BungeePitchVoice* still_active = mgr.voice_for("clip1");

#if LT_ENGINE_HAVE_BUNGEE
    REQUIRE(prepared != nullptr);
    CHECK(before != nullptr);
    CHECK(still_active == before);
    mgr.publish_prepared_voice_map_realtime(prepared);
    CHECK(mgr.voice_for("clip1") != before);
#else
    CHECK(prepared == nullptr);
    CHECK(before == nullptr);
    CHECK(still_active == nullptr);
#endif
}

TEST_CASE("rebuild_for_session keeps the same voice pointer when clip is unchanged") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(/*semitones=*/-2);
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);
    BungeePitchVoice* before = mgr.voice_for("clip1");

    // Same session on the next rebuild — voice should be reused, not recreated.
    mgr.rebuild_for_session(session, sm, /*playhead=*/0);
    BungeePitchVoice* after = mgr.voice_for("clip1");

#if LT_ENGINE_HAVE_BUNGEE
    CHECK(before != nullptr);
    CHECK(after  != nullptr);
    CHECK(before == after);
#endif
}

TEST_CASE("clear() drops all voices") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(-2);
    mgr.rebuild_for_session(session, sm, 0);
#if LT_ENGINE_HAVE_BUNGEE
    REQUIRE(mgr.voice_for("clip1") != nullptr);
#endif

    mgr.clear();
    CHECK(mgr.voice_for("clip1") == nullptr);
}

TEST_CASE("publish_empty_voice_map_realtime drops stale voices after unprepared scheduled jump") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(-2);
    mgr.rebuild_for_session(session, sm, 0);
#if LT_ENGINE_HAVE_BUNGEE
    REQUIRE(mgr.voice_for("clip1") != nullptr);
#endif

    mgr.publish_empty_voice_map_realtime();
    CHECK(mgr.voice_for("clip1") == nullptr);
}

TEST_CASE("async seek rebuild cannot overwrite a newer realtime publish") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(-2);
    mgr.rebuild_for_session(session, sm, 0);
#if LT_ENGINE_HAVE_BUNGEE
    REQUIRE(mgr.voice_for("clip1") != nullptr);
#endif

    mgr.rebuild_for_seek_async(kSR, session, sm);
    mgr.publish_empty_voice_map_realtime();

    for (int i = 0; i < 200; ++i) {
        if (mgr.diagnostics().rebuilds_for_seek > 0)
            break;
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    CHECK(mgr.voice_for("clip1") == nullptr);
}

// A warp clip whose source is already decoded must get its voice even when a
// DIFFERENT source in the same session is still decoding.
//
// enumerate_voices skips clips whose source isn't loaded yet (correct: there is
// nothing to prefeed). The hazard is upstream, in engine_impl's source_ready
// callback, which only calls rebuild_for_session once session_sources_ready()
// reports EVERY source decoded. On a large session that "all or nothing" gate
// keeps warp regions voiceless for the whole decode, and render_path_stretched
// returns silence when a warp clip has no voice — so the warped/transposed
// tracks stay mute while the metronome and voice guide (mixed after the track
// loop, independent of voices) keep sounding.
//
// This pins the manager's half of the contract: given a ready source, a voice
// is built regardless of other sources' state.
TEST_CASE("rebuild_for_session voices ready clips while another source decodes") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;  // stub build path

    auto session = make_one_transposed_clip_session(/*semitones=*/-1);
    // A second track/clip whose source is registered but NEVER decoded, the
    // shape of a large session mid-load.
    Source pending;
    pending.id        = "src_pending";
    pending.file_path = "";
    session.sources.push_back(pending);
    Track pending_track;
    pending_track.id   = "trk_pending";
    pending_track.kind = TrackKind::Audio;
    pending_track.transpose_behavior = TransposeBehavior::FollowsSongOrRegion;
    pending_track.clips.push_back(
        Clip{"clip_pending", "src_pending", /*tl*/0, /*src*/0, kSR * 4});
    session.songs[0].tracks.push_back(pending_track);

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));
    sm.register_source("src_pending", "");  // registered, still decoding

    mgr.rebuild_for_session(session, sm, /*playhead=*/0);

#if LT_ENGINE_HAVE_BUNGEE
    // The decoded clip is voiced and audible...
    BungeePitchVoice* ready = mgr.voice_for("clip1");
    CHECK(ready != nullptr);
    if (ready) CHECK(ready->is_ready());
    // ...while the undecoded one is correctly skipped until its source lands.
    CHECK(mgr.voice_for("clip_pending") == nullptr);
#endif
}

// Regression: cambiar el tono de la región enmudecía las pistas.
//
// Con warp activo y ratio 1.0, un clip sin transposición efectiva es warp
// NEUTRO: is_neutral_warp() lo deja fuera de enumerate_voices y el renderer lo
// manda por Direct. Ese equilibrio se rompe en cuanto el usuario cambia la
// nota: el clip pasa a necesitar voz, pero CmdSetRegionTranspose sólo llamaba a
// retime_existing_for_session, que RETIMA las voces que ya existen y no crea
// ninguna. render_path_stretched devuelve silencio cuando no encuentra voz, así
// que la pista quedaba muda hasta que otro comando (un salto, el interruptor de
// «no transponer» de otra pista) forzaba un build completo.
//
// Las dos mitades importan: enrolar lo que falta SIN tocar las voces calientes
// que ya sonaban — reconstruirlas es lo que desincronizaba el clic (ver el test
// «region transpose retimes the warm voice in place»).
TEST_CASE("region transpose enrolls voices for clips that had none") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    auto session = make_one_transposed_clip_session(/*semitones=*/0);
    // Ratio exactamente 1.0: warp encendido sin cambio de tempo, que es como
    // queda una región al activar el warp antes de tocar el BPM.
    session.songs[0].regions[0].warp_source_bpm = session.songs[0].bpm;
    // Segunda pista con transposición propia de clip: NO es warp neutro, así
    // que ya tiene voz caliente antes del cambio de nota.
    Track pitched;
    pitched.id   = "trk2";
    pitched.kind = TrackKind::Audio;
    pitched.transpose_behavior = TransposeBehavior::FollowsSongOrRegion;
    Clip pitched_clip{"clip2", "src1", /*tl*/0, /*src*/0, kSR * 4};
    pitched_clip.semitones = 1;
    pitched.clips.push_back(pitched_clip);
    session.songs[0].tracks.push_back(pitched);

    mgr.rebuild_for_session(session, sm, /*playhead=*/0);

#if LT_ENGINE_HAVE_BUNGEE
    CHECK(mgr.voice_for("clip1") == nullptr);   // warp neutro → camino Direct
    BungeePitchVoice* warm = mgr.voice_for("clip2");
    REQUIRE(warm != nullptr);
    const long long fed_before = warm->fed_through();

    // El usuario cambia la nota de la región.
    session.songs[0].regions[0].transpose_semitones = +2;
    mgr.retime_existing_for_session(session, sm, /*playhead=*/0, /*live=*/false);

    // clip1 ya no es neutro: sin voz, render_path_stretched lo enmudece.
    CHECK(mgr.voice_for("clip1") != nullptr);
    // clip2 conserva su voz caliente y su fase: nada que enmascarar.
    CHECK(mgr.voice_for("clip2") == warm);
    CHECK(warm->fed_through() == fed_before);
#endif
}

// Cambiar la nota de una región con warp a ratio 1.0 enrola de golpe una voz
// por clip (todos dejan de ser warp neutro). Ese comando corre con el cerrojo
// de sesión cogido en el lado Rust: medido en el emulador, ~180 ms con 28
// pistas mientras el feed y las órdenes de los invitados esperaban detrás
// (docs/plans/completed/song-patches/state/09.md). Las voces son independientes, así que
// se construyen en paralelo como en build_seek_voice_map. El test exige el
// resultado (todas enroladas, ancladas) e imprime el tiempo para el banco.
TEST_CASE("region transpose enrolls many voices and reports the time") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;

    constexpr int kTracks = 28;
    SourceManager sm;
    auto session = make_one_transposed_clip_session(/*semitones=*/0);
    session.songs[0].regions[0].warp_source_bpm = session.songs[0].bpm;
    session.songs[0].tracks.clear();
    session.sources.clear();
    for (int i = 0; i < kTracks; ++i) {
        const Id src_id = "src" + std::to_string(i);
        Source src;
        src.id = src_id;
        session.sources.push_back(src);
        REQUIRE(register_loaded_source(sm, src_id, kSR * 4));
        Track track;
        track.id   = "trk" + std::to_string(i);
        track.kind = TrackKind::Audio;
        track.transpose_behavior = TransposeBehavior::FollowsSongOrRegion;
        track.clips.push_back(
            Clip{"clip" + std::to_string(i), src_id, /*tl*/0, /*src*/0, kSR * 4});
        session.songs[0].tracks.push_back(track);
    }

    mgr.rebuild_for_session(session, sm, /*playhead=*/0);
#if LT_ENGINE_HAVE_BUNGEE
    CHECK(mgr.diagnostics().active_voice_count == 0);  // todos warp neutro

    session.songs[0].regions[0].transpose_semitones = +1;
    const auto start = std::chrono::steady_clock::now();
    mgr.retime_existing_for_session(session, sm, /*playhead=*/0, /*live=*/false);
    const auto elapsed_ms = std::chrono::duration<double, std::milli>(
        std::chrono::steady_clock::now() - start).count();
    MESSAGE("enrolled " << kTracks << " voices in " << elapsed_ms << " ms");

    for (int i = 0; i < kTracks; ++i) {
        BungeePitchVoice* voice = mgr.voice_for("clip" + std::to_string(i));
        REQUIRE(voice != nullptr);
        CHECK(voice->is_ready());
        CHECK(voice->mapped_timeline_start() == 0);
    }
#endif
}

// Play after Pause must not rebuild: the standby voices built in the
// background for the paused frame are still untouched (nothing renders while
// stopped). Anything published afterwards retires them, and so does a
// different frame or tag.
TEST_CASE("standby voices stay ready for Play until something else is published") {
    BungeeVoiceManager mgr;
    if (!mgr.prepare(kSR, kChannels, kBlock)) return;  // stub build path
    auto session = make_one_transposed_clip_session(/*semitones=*/-1);
    SourceManager sm;
    REQUIRE(register_loaded_source(sm, "src1", kSR * 4));

    constexpr std::uint64_t tag = 42;
    CHECK_FALSE(mgr.standby_ready(kSR, tag));
    mgr.prepare_standby_async(kSR, session, sm, tag);
    for (int i = 0; i < 300 && !mgr.standby_ready(kSR, tag); ++i)
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    REQUIRE(mgr.standby_ready(kSR, tag));
#if LT_ENGINE_HAVE_BUNGEE
    CHECK(mgr.voice_for("clip1") != nullptr);
#endif
    CHECK_FALSE(mgr.standby_ready(kSR + 1, tag));    // another frame
    CHECK_FALSE(mgr.standby_ready(kSR, tag + 1));    // another session/backend/device

    mgr.publish_empty_voice_map_realtime();          // anything published retires it
    CHECK_FALSE(mgr.standby_ready(kSR, tag));

    auto map = mgr.build_seek_voice_map(kSR, session, sm);
    REQUIRE(map);
    mgr.publish_prepared_voice_map_realtime(map);
    mgr.mark_standby(kSR, tag);                      // a seek while stopped
    CHECK(mgr.standby_ready(kSR, tag));
    mgr.rebuild_for_session(session, sm, 0);         // an edit rebuild retires it
    CHECK_FALSE(mgr.standby_ready(kSR, tag));
}
