#pragma once

#include <string>

namespace lt {

// ---------------------------------------------------------------------------
// Problems the engine survives without telling anyone: a pad that will not
// decode, a cache file that cannot be opened, a device that died. The app keeps
// running, usually in silence, so whoever carries on after a failure says so
// here. The host drains the list (lt_audio_engine_take_problem) into its error
// log. See docs/TELEMETRY.md.
//
// Not for errors already returned to the caller, and never from the audio
// thread: it locks and allocates.
//
// Process-wide, because much of this code has no engine at hand (exports, the
// source cache). Each message is kept once per run, so it can be called from a
// loop that retries.
//
// Write it as "what failed: path: reason", with the path complete: the host
// looks at it to know whether it had accents, and never sends it.
// ---------------------------------------------------------------------------
void report_problem(const std::string& message,
                    const char* file = __builtin_FILE(),
                    int line = __builtin_LINE()) noexcept;

// The oldest one not taken yet as {"message":…,"site":"file.cpp:12"}, or "".
std::string take_problem_json();

} // namespace lt
