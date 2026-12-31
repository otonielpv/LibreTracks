#pragma once

#include <algorithm>
#include <cctype>
#include <chrono>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <ctime>
#include <mutex>
#include <string>

#if defined(_WIN32)
// Forward-declare the one Win32 call we need instead of pulling in <windows.h>,
// which would leak the min/max macros into every TU that includes this header
// (breaks std::min/std::max in decoded_source.cpp etc.). Signature matches the
// Windows SDK (DWORD = unsigned long, LPWSTR = wchar_t*, LPCWSTR = const wchar_t*).
extern "C" __declspec(dllimport) unsigned long __stdcall GetEnvironmentVariableW(
    const wchar_t* lpName, wchar_t* lpBuffer, unsigned long nSize);
#endif

namespace lt {

inline bool lt_env_flag_enabled(const char* name) {
    const char* raw = std::getenv(name);
    if (!raw) return false;
    std::string value = raw;
    std::transform(value.begin(), value.end(), value.begin(),
                   [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    return value == "1" || value == "true" || value == "yes" || value == "on";
}

// The log file, opened with `mode` ("w" or "a"); nullptr when it cannot be.
//
// The path is read once: Rust sets LIBRETRACKS_AUDIO_DEBUG_LOG at startup and it
// does not change during a run. On Windows it comes from the live Win32 block,
// not from the CRT's frozen getenv copy, which does not see what Rust set in
// this same process ("Windows env FFI desync", read_env() in
// source_manager.cpp), and it stays in UTF-16 from there to the open: the narrow
// calls lose any letter the ANSI codepage lacks.
inline std::FILE* lt_open_debug_log(const char* mode) {
#if defined(_WIN32)
    static const std::wstring s_path = [] {
        const wchar_t* name = L"LIBRETRACKS_AUDIO_DEBUG_LOG";
        std::wstring value(GetEnvironmentVariableW(name, nullptr, 0), L'\0');
        if (!value.empty())
            value.resize(GetEnvironmentVariableW(
                name, value.data(), static_cast<unsigned long>(value.size())));
        return value.empty() ? std::wstring(L"lt_audio_debug.log") : value;
    }();
    return _wfopen(s_path.c_str(), mode[0] == 'w' ? L"w" : L"a");
#else
    static const std::string s_path = [] {
        const char* raw = std::getenv("LIBRETRACKS_AUDIO_DEBUG_LOG");
        return std::string(raw && raw[0] ? raw : "lt_audio_debug.log");
    }();
    return std::fopen(s_path.c_str(), mode);
#endif
}

inline void lt_reset_debug_log_file() {
    FILE* f = lt_open_debug_log("w");
    if (f) std::fclose(f);
}

// Local wall-clock stamp "HH:MM:SS.mmm " for the start of a log line. The log
// is append-only across sessions (never truncated in release), so without a
// time on each line it is impossible to tell one playback from another or to
// measure how fast [LT_STARVATION] frames accumulate. The date/app-version go
// in the per-session [LT_SESSION] banner; per-line we only need the time.
inline std::string lt_debug_timestamp() {
    using namespace std::chrono;
    const auto now = system_clock::now();
    const auto secs = time_point_cast<seconds>(now);
    const auto ms = duration_cast<milliseconds>(now - secs).count();
    const std::time_t t = system_clock::to_time_t(now);
    std::tm tm{};
#if defined(_WIN32)
    localtime_s(&tm, &t);
#else
    localtime_r(&t, &tm);
#endif
    char buf[32];
    std::snprintf(buf, sizeof(buf), "%02d:%02d:%02d.%03d ",
                  tm.tm_hour, tm.tm_min, tm.tm_sec, static_cast<int>(ms));
    return std::string(buf);
}

// Full local date+time "YYYY-MM-DD HH:MM:SS" for the per-session banner, so a
// reader can pin a run to a wall-clock moment even though per-line stamps carry
// only the time-of-day.
inline std::string lt_debug_datetime() {
    const std::time_t t = std::time(nullptr);
    std::tm tm{};
#if defined(_WIN32)
    localtime_s(&tm, &t);
#else
    localtime_r(&t, &tm);
#endif
    char buf[32];
    std::snprintf(buf, sizeof(buf), "%04d-%02d-%02d %02d:%02d:%02d",
                  tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday,
                  tm.tm_hour, tm.tm_min, tm.tm_sec);
    return std::string(buf);
}

inline void lt_debug_vlog(const char* fmt, va_list args) {
    static std::mutex mtx;
    std::lock_guard<std::mutex> g(mtx);

    const std::string stamp = lt_debug_timestamp();

    FILE* f = lt_open_debug_log("a");
    if (f) {
        va_list copy;
        va_copy(copy, args);
        std::fputs(stamp.c_str(), f);
        std::vfprintf(f, fmt, copy);
        std::fflush(f);
        va_end(copy);
        std::fclose(f);
    }

    if (lt_env_flag_enabled("LIBRETRACKS_DEBUG_STDOUT")) {
        std::fputs(stamp.c_str(), stdout);
        std::vfprintf(stdout, fmt, args);
        std::fflush(stdout);
    }
}

inline void lt_debug_log(const char* fmt, ...) {
    va_list args;
    va_start(args, fmt);
    lt_debug_vlog(fmt, args);
    va_end(args);
}

} // namespace lt
