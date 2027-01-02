// Anuncios personalizados de la voz guía: WAV que el usuario mete en la
// carpeta de cues y que una marca CustomCue dice por su nombre.
#include <doctest/doctest.h>
#include <lt_engine/core/commands.h>
#include <lt_engine/render/cue_preview.h>
#include <lt_engine/render/voice_guide_renderer.h>
#include <lt_engine/session/session.h>

#include <algorithm>
#include <cmath>
#include <memory>
#include <string>
#include <variant>
#include <vector>

using namespace lt;

namespace {
constexpr int kSampleRate = 48000;
}

TEST_CASE("custom cues: el tipo se lee del token y es un cue") {
    CHECK(marker_kind_from_string("custom_cue") == MarkerKind::CustomCue);
    CHECK(marker_kind_is_cue(MarkerKind::CustomCue));
    CHECK(marker_kind_from_string("algo_raro") == MarkerKind::Custom);
}

TEST_CASE("custom cues: el banco los carga y una marca los encuentra por su nombre") {
    // Cualquier WAV vale: el de «Sube intensidad» del paquete hace de grabación
    // propia del usuario.
    const std::string dir = std::string(LT_VOICES_DIR);
    const std::vector<CustomCueSource> custom = {
        {"subir_intensidad_fuerte", dir + "/es/cues/build.wav"},
        {"no_existe", dir + "/es/cues/no_existe.wav"},
    };
    auto bank = load_voice_guide_bank(dir, "es", kSampleRate, custom);
    REQUIRE(static_cast<bool>(bank));
    // El que no se puede leer no entra.
    CHECK(bank->custom_cues.size() == 1);

    Marker marker;
    marker.kind = MarkerKind::CustomCue;
    marker.custom_cue = "subir_intensidad_fuerte";
    const VoiceGuideClip* clip = bank->cue_for_marker(marker);
    REQUIRE(clip != nullptr);
    CHECK(!clip->samples.empty());

    marker.custom_cue = "otro";
    CHECK(bank->cue_for_marker(marker) == nullptr);

    // Las marcas de serie siguen sonando por su tipo.
    Marker build;
    build.kind = MarkerKind::Build;
    CHECK(bank->cue_for_marker(build) == bank->cue_for(MarkerKind::Build));
}

TEST_CASE("custom cues: los comandos llevan la lista y el nombre de la marca") {
    auto load = command_from_json(R"({"type":"LoadVoiceGuideBank","voices_dir":"/v","lang":"es",
        "custom_cues":[{"name":"todos_arriba","path":"/u/todos_arriba.wav"},{"name":"","path":"/x.wav"}]})");
    const auto& cmd = std::get<CmdLoadVoiceGuideBank>(load);
    REQUIRE(cmd.custom_cues.size() == 1);
    CHECK(cmd.custom_cues[0].name == "todos_arriba");
    CHECK(cmd.custom_cues[0].path == "/u/todos_arriba.wav");

    auto markers = command_from_json(R"({"type":"SetSongMarkers","song_id":"s","markers":[
        {"id":"m","name":"Todos arriba","frame":0,"kind":"custom_cue","custom_cue":"todos_arriba"}]})");
    const auto& set = std::get<CmdSetSongMarkers>(markers);
    REQUIRE(set.markers.size() == 1);
    CHECK(set.markers[0].custom_cue == "todos_arriba");
}

namespace {

// Peak of the first two channels over [from, to), playing from frame 0.
float guide_peak(VoiceGuideRenderer& guide, const Session& session, const VoiceGuideTarget& jump,
                 Frame from, Frame to) {
    constexpr int kBlock = 512;
    std::vector<float> left(kBlock), right(kBlock);
    float* out[2] = {left.data(), right.data()};
    float peak = 0.0f;
    for (Frame at = 0; at < to; at += kBlock) {
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
        guide.render(out, 2, kBlock, kSampleRate, at, &session, jump);
        for (int f = 0; f < kBlock; ++f)
            if (at + f >= from && at + f < to) peak = std::max(peak, std::abs(left[f]));
    }
    return peak;
}

// 120 BPM 4/4: a bar is 2 s. The announcement lasts 100 ms and ends where the
// count starts, one bar before its marker.
constexpr Frame kBar = kSampleRate * 2;

Session session_with_custom_section(MarkerCategoryOverride lane) {
    Session session;
    session.sample_rate = kSampleRate;
    Song song;
    song.id = "song";
    song.start_frame = 0;
    song.end_frame = kBar * 8;
    song.bpm = 120.0;
    song.beats_per_bar = 4;
    song.beat_unit = 4;
    Marker marker;
    marker.id = "m";
    marker.kind = MarkerKind::CustomCue;
    marker.category_override = lane;
    marker.custom_cue = "mine";
    marker.frame = kBar * 2;
    song.markers.push_back(marker);
    session.songs.push_back(song);
    return session;
}

std::shared_ptr<VoiceGuideClipBank> custom_only_bank() {
    auto bank = std::make_shared<VoiceGuideClipBank>();
    bank->sample_rate = kSampleRate;
    VoiceGuideClip clip;
    clip.samples.assign(kSampleRate / 10, 0.5f);
    bank->custom_cues.emplace_back("mine", std::move(clip));
    return bank;
}

} // namespace

TEST_CASE("custom cues: in the section row it says its recording before the count") {
    VoiceGuideConfig config;
    config.enabled = true;
    const Session section = session_with_custom_section(MarkerCategoryOverride::Section);
    VoiceGuideRenderer guide;
    guide.set_config(config);
    guide.set_clip_bank(custom_only_bank());
    CHECK(guide_peak(guide, section, {}, kBar - kSampleRate / 10, kBar) > 0.1f);

    // Jumping to it announces it too: the jump only carries the kind.
    VoiceGuideTarget jump;
    jump.active = true;
    jump.at_frame = kBar * 6;
    jump.destination_frame = kBar * 2;
    jump.kind = MarkerKind::CustomCue;
    VoiceGuideRenderer jumping;
    jumping.set_config(config);
    jumping.set_clip_bank(custom_only_bank());
    CHECK(guide_peak(jumping, section, jump, kBar * 5 - kSampleRate / 10, kBar * 5) > 0.1f);
}

TEST_CASE("voice guide: a replaced bank is freed on the control thread") {
    VoiceGuideRenderer guide;
    auto bank = custom_only_bank();
    std::weak_ptr<VoiceGuideClipBank> old = bank;
    guide.set_clip_bank(std::move(bank));
    guide.set_clip_bank(custom_only_bank());
    CHECK(!old.expired());
    guide.collect_retired();
    CHECK(old.expired());
}

TEST_CASE("cue preview: plays once, stops, and goes to the guide's output") {
    constexpr int kFrames = 256;
    std::vector<std::vector<float>> data(4, std::vector<float>(kFrames));
    float* out[4] = {data[0].data(), data[1].data(), data[2].data(), data[3].data()};
    auto block = [&](CuePreviewPlayer& player) {
        for (auto& channel : data) std::fill(channel.begin(), channel.end(), 0.0f);
        player.render(out, 4, kFrames, kSampleRate, nullptr, 0);
    };
    auto peak = [&](int channel) {
        float p = 0.0f;
        for (float s : data[channel]) p = std::max(p, std::abs(s));
        return p;
    };
    CuePreviewPlayer player;
    player.set_output("monitor", 1.0f);
    CHECK(!player.wants_audio());
    player.play(std::vector<float>(kFrames * 2, 0.5f));
    CHECK(player.wants_audio());
    block(player);
    CHECK(peak(2) == doctest::Approx(0.5f));
    CHECK(peak(0) == 0.0f);
    block(player);
    CHECK(!player.wants_audio());
    block(player);
    CHECK(peak(2) == 0.0f);

    // Stopping half way fades out instead of cutting.
    player.play(std::vector<float>(kFrames * 20, 0.5f));
    block(player);
    player.play({});
    block(player);
    CHECK(data[2][0] > 0.4f);
    CHECK(std::abs(data[2][kFrames - 1]) < 0.05f);
    CHECK(!player.wants_audio());
}
