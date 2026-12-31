// What the engine survives in silence reaches the host, once and with a reason.
#include <doctest/doctest.h>
#include <lt_engine/core/fs_path.h>
#include <lt_engine/core/problems.h>
#include <lt_engine/lt_engine.h>
#include <lt_engine/render/pad_renderer.h>
#include <lt_engine/render/voice_guide_renderer.h>

#include <nlohmann/json.hpp>

#include <chrono>
#include <filesystem>
#include <string>
#include <vector>

using namespace lt;

namespace {

namespace fs = std::filesystem;

std::vector<nlohmann::json> take_all() {
    std::vector<nlohmann::json> out;
    while (const char* entry = lt_audio_engine_take_problem())
        out.push_back(nlohmann::json::parse(entry));
    return out;
}

// Each problem is told once per run: a fresh folder makes the messages new.
struct TempDir {
    std::string path;
    TempDir() {
        path = fs::temp_directory_path().generic_string() + "/lt_problems_"
             + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count());
        fs::create_directories(fs::path(native_path(path)));
    }
    ~TempDir() {
        std::error_code ec;
        fs::remove_all(fs::path(native_path(path)), ec);
    }
    std::string write(const std::string& relative, const char* text) const {
        const std::string file = path + "/" + relative;
        fs::create_directories(fs::path(native_path(file)).parent_path());
        std::FILE* out = open_file(file, "wb");
        REQUIRE(out != nullptr);
        std::fputs(text, out);
        std::fclose(out);
        return file;
    }
};

} // namespace

TEST_CASE("problems: each message once, in order, with its place in the code") {
    take_all();
    report_problem("problems test: first");
    report_problem("problems test: second \xFF not UTF-8");
    report_problem("problems test: first");
    const auto taken = take_all();
    REQUIRE(taken.size() == 2);
    CHECK(taken[0]["message"] == "problems test: first");
    CHECK(taken[0]["site"].get<std::string>().rfind("test_problems.cpp:", 0) == 0);
    CHECK(taken[1]["message"].get<std::string>().rfind("problems test: second", 0) == 0);
    CHECK(take_all().empty());
}

TEST_CASE("problems: a pad says whether its file is missing or broken") {
    TempDir dir;
    take_all();
    CHECK(load_pad_clip(dir.path, "warm", 0, 48000)->empty());
    dir.write("warm/D.wav", "not audio");
    CHECK(load_pad_clip(dir.path, "warm", 2, 48000)->empty());
    const auto taken = take_all();
    REQUIRE(taken.size() == 2);
    CHECK(taken[0]["message"] == "pad failed to load: " + dir.path + "/warm/C.wav: no such file");
    const auto broken = taken[1]["message"].get<std::string>();
    CHECK(broken.rfind("pad failed to load: " + dir.path + "/warm/D.wav: ", 0) == 0);
    CHECK(broken.find("no such file") == std::string::npos);
}

TEST_CASE("problems: the voice guide tells broken clips from the ones a pack lacks") {
    TempDir dir;
    take_all();
    const auto broken = dir.write("es/counts/1.wav", "not audio");
    const auto cue = dir.path + "/mine.wav";
    load_voice_guide_bank(dir.path, "es", 48000, {CustomCueSource{"mine", cue}});
    std::vector<std::string> messages;
    for (const auto& entry : take_all()) messages.push_back(entry["message"]);
    // One broken clip, one lost cue, and nothing left to say: not one line per
    // recording the pack does not have.
    REQUIRE(messages.size() == 3);
    CHECK(messages[0].rfind("voice guide clip failed to load: " + broken, 0) == 0);
    CHECK(messages[1].rfind("voice guide custom cue failed to load: " + cue, 0) == 0);
    CHECK(messages[2].rfind("voice guide has no recordings: ", 0) == 0);

    load_voice_guide_bank(LT_VOICES_DIR, "es", 48000);
    CHECK(take_all().empty());
}
