#include <lt_engine/core/problems.h>

#include <nlohmann/json.hpp>

#include <deque>
#include <mutex>
#include <string_view>
#include <unordered_set>

namespace lt {

namespace {

struct Problems {
    std::mutex mtx;
    std::deque<std::string> pending;          // JSON
    std::unordered_set<std::string> seen;     // messages
};

// When full, later problems are dropped: the first ones explain the rest.
constexpr std::size_t kMaxPerRun = 200;

// Never destroyed: worker threads may report while the process is exiting.
Problems& problems() {
    static auto* instance = new Problems();
    return *instance;
}

} // namespace

void report_problem(const std::string& message, const char* file, int line) noexcept {
    try {
        std::string_view name(file ? file : "");
        if (const auto slash = name.find_last_of("/\\"); slash != std::string_view::npos)
            name.remove_prefix(slash + 1);
        auto& state = problems();
        std::lock_guard<std::mutex> lock(state.mtx);
        if (state.seen.size() >= kMaxPerRun || !state.seen.insert(message).second) return;
        const nlohmann::json entry{
            {"message", message},
            {"site", std::string(name) + ":" + std::to_string(line)}};
        // A system message may not be UTF-8: replace, do not throw.
        state.pending.push_back(
            entry.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace));
    } catch (...) {
        // Reporting a problem never adds another.
    }
}

std::string take_problem_json() {
    auto& state = problems();
    std::lock_guard<std::mutex> lock(state.mtx);
    if (state.pending.empty()) return {};
    std::string entry = std::move(state.pending.front());
    state.pending.pop_front();
    return entry;
}

} // namespace lt
