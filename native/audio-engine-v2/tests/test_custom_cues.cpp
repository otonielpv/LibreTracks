// Anuncios personalizados de la voz guía: WAV que el usuario mete en la
// carpeta de cues y que una marca CustomCue dice por su nombre.
#include <doctest/doctest.h>
#include <lt_engine/core/commands.h>
#include <lt_engine/render/voice_guide_renderer.h>
#include <lt_engine/session/session.h>

#include <string>
#include <variant>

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
