// Paths with letters outside ASCII. They only fail on Windows, where the narrow
// file calls read them in the ANSI codepage: there these tests are the real
// thing, and the last one catches the mistake from any platform.
#include <doctest/doctest.h>
#include <lt_engine/core/fs_path.h>
#include <lt_engine/render/pad_renderer.h>
#include <lt_engine/render/sample_bank.h>
#include <lt_engine/render/voice_guide_renderer.h>
#include <lt_engine/sources/audio_decoder.h>

#include <chrono>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <regex>
#include <string>
#include <vector>

using namespace lt;

namespace {

namespace fs = std::filesystem;

// "José Łukasz Київ": Western, Central European and Cyrillic letters, so no
// ANSI codepage can hold them all.
const std::string kFolder = "Jos\xC3\xA9 \xC5\x81ukasz \xD0\x9A\xD0\xB8\xD1\x97\xD0\xB2";

struct AccentedDir {
    std::string utf8;
    AccentedDir() {
        const auto tick = std::chrono::steady_clock::now().time_since_epoch().count();
        utf8 = fs::temp_directory_path().generic_string() + "/lt_fs_path_"
             + std::to_string(tick) + "/" + kFolder;
        fs::create_directories(fs::path(native_path(utf8)));
    }
    ~AccentedDir() {
        std::error_code ec;
        fs::remove_all(fs::path(native_path(utf8)).parent_path(), ec);
    }
    // 0.1 s of a mono 16-bit square wave.
    std::string write_wav(const std::string& relative) const {
        const std::string path = utf8 + "/" + relative;
        fs::create_directories(fs::path(native_path(path)).parent_path());
        std::ofstream out(native_path(path), std::ios::binary);
        const auto u32 = [&](std::uint32_t v) { out.write(reinterpret_cast<const char*>(&v), 4); };
        const auto u16 = [&](std::uint16_t v) { out.write(reinterpret_cast<const char*>(&v), 2); };
        constexpr std::uint32_t kFrames = 4800;
        out.write("RIFF", 4); u32(36 + kFrames * 2);
        out.write("WAVEfmt ", 8);
        u32(16); u16(1); u16(1); u32(48000); u32(96000); u16(2); u16(16);
        out.write("data", 4); u32(kFrames * 2);
        for (std::uint32_t i = 0; i < kFrames; ++i)
            u16(static_cast<std::uint16_t>((i / 24) % 2 ? 12000 : -12000));
        return path;
    }
};

} // namespace

TEST_CASE("open_file reads and writes under a folder with accents") {
    AccentedDir dir;
    const std::string path = dir.utf8 + "/canci\xC3\xB3n.txt";
    std::FILE* out = open_file(path, "wb");
    REQUIRE(out != nullptr);
    std::fputs("ok", out);
    std::fclose(out);
    CHECK(fs::file_size(fs::path(native_path(path))) == 2);
    std::FILE* in = open_file(path, "rb");
    REQUIRE(in != nullptr);
    std::fclose(in);
    CHECK(open_file(dir.utf8 + "/none", "rb") == nullptr);
}

TEST_CASE("everything the engine loads from disk loads from a folder with accents") {
    AccentedDir dir;
    const std::string song = dir.write_wav("canci\xC3\xB3n.wav");
    int channels = 0;
    Frame frames = 0;
    CHECK(decode_file_to_float32(song, 48000, &channels, &frames).is_ok());
    CHECK(frames == 4800);

    std::string error;
    CHECK(SampleBank::decode_sample(song, 48000, &error) != nullptr);
    CHECK(error == "");

    dir.write_wav("pads/warm/C.wav");
    CHECK_FALSE(load_pad_clip(dir.utf8 + "/pads", "warm", 0, 48000)->empty());
    CHECK_FALSE(pad_clip_source_signature(dir.utf8 + "/pads", "warm", 0).empty());

    dir.write_wav("voices/es/sections/chorus.wav");
    const auto bank = load_voice_guide_bank(dir.utf8 + "/voices", "es", 48000,
                                            {CustomCueSource{"mio", song}});
    REQUIRE(static_cast<bool>(bank));
    CHECK_FALSE(bank->sections[static_cast<std::size_t>(MarkerKind::Chorus)].base.samples.empty());
    CHECK(bank->custom_cues.size() == 1);
}

TEST_CASE("no engine file is opened through a narrow path") {
    // Literals are ASCII system paths (/proc/meminfo). The helpers live in
    // fs_path.h; logging.h cannot include it (no <windows.h> there) and opens
    // its one file by hand.
    const std::regex narrow(
        R"((^|[^_\w])fopen\s*\()"
        R"(|fstream>?(\s+\w+)?\(\s*(?!native_path|"|\)))"
        R"(|(filesystem|fs)::path(\s+\w+)?\(\s*(?!native_path|"|\))\S)");
    int files = 0;
    for (const char* folder : {"src", "include"}) {
        const fs::path root = fs::path(LT_ENGINE_SOURCE_DIR) / folder;
        for (const auto& entry : fs::recursive_directory_iterator(root)) {
            const std::string name = entry.path().filename().string();
            if (!entry.is_regular_file() || name == "fs_path.h" || name == "logging.h") continue;
            ++files;
            std::ifstream in(entry.path());
            std::string line;
            for (int number = 1; std::getline(in, line); ++number) {
                const auto comment = line.find("//");
                const bool found = std::regex_search(line.substr(0, comment), narrow);
                const std::string where = name + ":" + std::to_string(number);
                CHECK_MESSAGE(!found, where << " needs open_file() or native_path(): " << line);
            }
        }
    }
    CHECK(files > 50);
}
