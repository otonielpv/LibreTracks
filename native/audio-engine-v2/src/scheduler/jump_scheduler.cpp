#include <lt_engine/scheduler/jump_scheduler.h>
#include <lt_engine/debug/logging.h>
#include <algorithm>
#include <atomic>
#include <cctype>
#include <chrono>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <mutex>
#include <queue>
#include <string>
#include <type_traits>
#include <variant>
#include <vector>

namespace lt {

namespace {

bool jump_debug_enabled() {
    static const bool on = [] {
        const char* raw = std::getenv("LIBRETRACKS_JUMP_DEBUG");
        if (!raw) raw = std::getenv("LIBRETRACKS_AUDIO_DEBUG");
        if (!raw) return false;
        std::string value = raw;
        std::transform(value.begin(), value.end(), value.begin(),
                       [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
        return value == "1" || value == "true" || value == "yes" || value == "on";
    }();
    return on;
}

// Resolve the section marker sitting on `frame`, for announcing a jump whose
// destination is expressed as a raw frame rather than a marker id (the vamp
// loop). The frame comes from a seconds→frames conversion of the section's
// start, so it can land a hair off the marker's own frame; accept the nearest
// section marker within a small window and prefer an exact hit.
//
// Cue markers and Custom (no recording) are skipped, mirroring the voice
// guide's own upcoming_marker(): the vamped section's name is what we want.
constexpr Frame kFrameTargetMarkerTolerance = 4800;  // ~100ms at 48kHz

const Marker* section_marker_at_frame(const Session& session, Frame frame) noexcept {
    const Marker* best = nullptr;
    Frame best_distance = 0;
    for (const auto& song : session.songs) {
        for (const auto& m : song.markers) {
            if (m.kind == MarkerKind::Custom) continue;
            if (m.is_cue()) continue;
            const Frame distance = m.frame > frame ? m.frame - frame : frame - m.frame;
            if (distance > kFrameTargetMarkerTolerance) continue;
            if (!best || distance < best_distance) {
                best = &m;
                best_distance = distance;
            }
        }
    }
    return best;
}

const char* trigger_name(JumpTrigger trigger) noexcept {
    switch (trigger) {
        case JumpTrigger::Immediate: return "Immediate";
        case JumpTrigger::AtRegionEnd: return "AtRegionEnd";
        case JumpTrigger::AtSongEnd: return "AtSongEnd";
        case JumpTrigger::AtFrame: return "AtFrame";
    }
    return "Unknown";
}

void jump_debug_log(const char* fmt, ...) {
    if (!jump_debug_enabled()) return;
    va_list args;
    va_start(args, fmt);
    lt_debug_vlog(fmt, args);
    va_end(args);
}

} // namespace

// ---------------------------------------------------------------------------
// resolve_jump_target — pure function, callable from both threads (read-only)
// ---------------------------------------------------------------------------
Result<Frame> resolve_jump_target(const JumpTarget& target,
                                   const Session& session,
                                   const TransportClock& clock) {
    using Kind = JumpTarget::Kind;
    switch (target.kind) {
        case Kind::Frame:
            if (!target.frame)
                return Result<Frame>::err("JumpTarget::Frame has no frame value");
            return Result<Frame>::ok(*target.frame);

        case Kind::Marker: {
            if (!target.id)
                return Result<Frame>::err("JumpTarget::Marker has no id");
            if (target.frame)
                return Result<Frame>::ok(*target.frame);
            for (const auto& song : session.songs)
                for (const auto& m : song.markers)
                    if (m.id == *target.id)
                        return Result<Frame>::ok(m.frame);
            return Result<Frame>::err("Marker not found: " + *target.id);
        }

        case Kind::Region: {
            if (!target.id)
                return Result<Frame>::err("JumpTarget::Region has no id");
            if (target.frame)
                return Result<Frame>::ok(*target.frame);
            for (const auto& song : session.songs)
                for (const auto& r : song.regions)
                    if (r.id == *target.id)
                        return Result<Frame>::ok(r.start_frame);
            return Result<Frame>::err("Region not found: " + *target.id);
        }

        case Kind::Song: {
            if (!target.id)
                return Result<Frame>::err("JumpTarget::Song has no id");
            for (const auto& s : session.songs)
                if (s.id == *target.id)
                    return Result<Frame>::ok(s.start_frame);
            return Result<Frame>::err("Song not found: " + *target.id);
        }

        case Kind::NextSong: {
            Frame cur = clock.position().frame;
            for (std::size_t i = 0; i < session.songs.size(); ++i) {
                if (session.songs[i].end_frame > cur) {
                    // We're inside this song — next is i+1.
                    if (i + 1 < session.songs.size())
                        return Result<Frame>::ok(session.songs[i + 1].start_frame);
                    return Result<Frame>::err("No next song");
                }
            }
            return Result<Frame>::err("Could not find current song for NextSong");
        }

        case Kind::PreviousSong: {
            Frame cur = clock.position().frame;
            for (std::size_t i = 0; i < session.songs.size(); ++i) {
                if (session.songs[i].end_frame > cur) {
                    if (i > 0)
                        return Result<Frame>::ok(session.songs[i - 1].start_frame);
                    return Result<Frame>::ok(session.songs[0].start_frame);
                }
            }
            return Result<Frame>::err("Could not find current song for PreviousSong");
        }
    }
    return Result<Frame>::err("Unhandled JumpTarget kind");
}

// ---------------------------------------------------------------------------
// Pending operation types (command thread → audio thread queue)
// ---------------------------------------------------------------------------
struct OpSchedule  { ScheduledJump jump; };
struct OpCancel    { Id jump_id; };
struct OpCancelAll {};
struct OpReplace   { Id jump_id; JumpTarget new_target; JumpTrigger new_trigger; };
struct OpAttach    { Id jump_id; std::shared_ptr<const PreparedVoiceMap> map; };

using PendingOp = std::variant<OpSchedule, OpCancel, OpCancelAll, OpReplace, OpAttach>;

// ---------------------------------------------------------------------------
// JumpScheduler::Impl
// ---------------------------------------------------------------------------
// Diagnostic (LIBRETRACKS_AUDIO_DIAG): worst microseconds the audio thread
// spent BLOCKED acquiring live_mutex in check_due() since the last read. High
// => the control thread holds the scheduler lock long during import/LoadSession.
std::atomic<std::uint64_t> g_checkdue_lock_wait_max_us{0};
std::uint64_t take_checkdue_lock_wait_max_us() {
    return g_checkdue_lock_wait_max_us.exchange(0, std::memory_order_relaxed);
}

struct JumpScheduler::Impl {
    // Command thread writes here; audio thread drains.
    std::mutex              pending_mutex;
    std::queue<PendingOp>   pending_ops;
    // Audio-thread-owned scratch queue: constructing a local std::queue here
    // allocates on every callback when the previous pending batch is moved.
    std::queue<PendingOp>   audio_pending_ops;

    // Audio thread owns this vector.
    mutable std::mutex live_mutex;
    std::vector<ScheduledJump> jumps;

    // The jump that check_due() identified as due, waiting for mark_executed().
    std::optional<std::size_t> due_index;

    JumpExecutedCallback on_executed;
};

// ---------------------------------------------------------------------------
JumpScheduler::JumpScheduler() : impl_(std::make_unique<Impl>()) {}
JumpScheduler::~JumpScheduler() = default;

// ── Command thread ──────────────────────────────────────────────────────────

Result<Frame> JumpScheduler::schedule_immediate(const Id& jump_id,
                                                 const JumpTarget& target,
                                                 const Session& session,
                                                 const TransportClock& clock) {
    auto frame_result = resolve_jump_target(target, session, clock);
    if (frame_result.is_err())
        return frame_result;

    ScheduledJump j;
    j.jump_id       = jump_id;
    j.target        = target;
    j.trigger       = JumpTrigger::Immediate;
    j.status        = JumpStatus::Armed;   // immediate = armed immediately
    j.created_frame = clock.position().frame;

    std::lock_guard lock(impl_->pending_mutex);
    impl_->pending_ops.push(OpSchedule{j});
    return frame_result;
}

Result<void> JumpScheduler::schedule(const ScheduledJump& jump) {
    jump_debug_log(
        "[LT_JUMP_DEBUG][scheduler] enqueue jump_id=%s trigger=%s created_frame=%lld trigger_frame=%lld prepared=%d suppress_seek_fade=%d\n",
        jump.jump_id.c_str(),
        trigger_name(jump.trigger),
        static_cast<long long>(jump.created_frame),
        static_cast<long long>(jump.trigger_frame.value_or(-1)),
        jump.prepared_voice_map ? 1 : 0,
        jump.suppress_seek_fade ? 1 : 0);
    std::lock_guard lock(impl_->pending_mutex);
    impl_->pending_ops.push(OpSchedule{jump});
    return Result<void>::ok();
}

Result<void> JumpScheduler::attach_prepared(const Id& jump_id,
                                             std::shared_ptr<const PreparedVoiceMap> map) {
    std::lock_guard lock(impl_->pending_mutex);
    impl_->pending_ops.push(OpAttach{jump_id, std::move(map)});
    return Result<void>::ok();
}

Result<void> JumpScheduler::cancel(const Id& jump_id) {
    std::lock_guard lock(impl_->pending_mutex);
    impl_->pending_ops.push(OpCancel{jump_id});
    return Result<void>::ok();
}

void JumpScheduler::cancel_all() {
    std::lock_guard lock(impl_->pending_mutex);
    impl_->pending_ops.push(OpCancelAll{});
}

Result<void> JumpScheduler::replace(const Id& jump_id,
                                     const JumpTarget& new_target,
                                     JumpTrigger new_trigger) {
    std::lock_guard lock(impl_->pending_mutex);
    impl_->pending_ops.push(OpReplace{jump_id, new_target, new_trigger});
    return Result<void>::ok();
}

// ── Audio thread ────────────────────────────────────────────────────────────

void JumpScheduler::drain_pending() {
    auto& local = impl_->audio_pending_ops;
    {
        std::lock_guard lock(impl_->pending_mutex);
        std::swap(local, impl_->pending_ops);
    }

    while (!local.empty()) {
        auto& op = local.front();
        std::lock_guard live_lock(impl_->live_mutex);
        std::visit([this](auto&& o) {
            using T = std::decay_t<decltype(o)>;
            if constexpr (std::is_same_v<T, OpSchedule>) {
                jump_debug_log(
                    "[LT_JUMP_DEBUG][scheduler] drain_schedule jump_id=%s trigger=%s status=%d trigger_frame=%lld prepared=%d suppress_seek_fade=%d live_before=%zu\n",
                    o.jump.jump_id.c_str(),
                    trigger_name(o.jump.trigger),
                    static_cast<int>(o.jump.status),
                    static_cast<long long>(o.jump.trigger_frame.value_or(-1)),
                    o.jump.prepared_voice_map ? 1 : 0,
                    o.jump.suppress_seek_fade ? 1 : 0,
                    impl_->jumps.size());
                if (o.jump.trigger == JumpTrigger::Immediate) {
                    impl_->jumps.erase(
                        std::remove_if(impl_->jumps.begin(), impl_->jumps.end(),
                            [](const ScheduledJump& j) {
                                return j.trigger == JumpTrigger::Immediate &&
                                    (j.status == JumpStatus::Pending || j.status == JumpStatus::Armed);
                            }),
                        impl_->jumps.end());
                }
                impl_->jumps.push_back(o.jump);
            }
            else if constexpr (std::is_same_v<T, OpCancel>) {
                for (auto& j : impl_->jumps) {
                    if (j.jump_id == o.jump_id && j.status == JumpStatus::Pending) {
                        j.status = JumpStatus::Cancelled;
                    }
                }
            }
            else if constexpr (std::is_same_v<T, OpCancelAll>) {
                for (auto& j : impl_->jumps) {
                    if (j.status == JumpStatus::Pending ||
                        j.status == JumpStatus::Armed) {
                        j.status = JumpStatus::Cancelled;
                    }
                }
            }
            else if constexpr (std::is_same_v<T, OpAttach>) {
                // Copy, not move: the control thread keeps its own reference,
                // so a jump that already fired never makes the audio thread
                // the last owner of these voices.
                for (auto& j : impl_->jumps) {
                    if (j.jump_id == o.jump_id && j.status == JumpStatus::Pending
                        && !j.prepared_voice_map) {
                        j.prepared_voice_map = o.map;
                        break;
                    }
                }
            }
            else if constexpr (std::is_same_v<T, OpReplace>) {
                for (auto& j : impl_->jumps) {
                    if (j.jump_id == o.jump_id &&
                        (j.status == JumpStatus::Pending || j.status == JumpStatus::Armed)) {
                        j.target  = o.new_target;
                        j.trigger = o.new_trigger;
                        j.status  = JumpStatus::Pending;
                    }
                }
            }
        }, op);
        local.pop();
    }
}

std::optional<DueJump> JumpScheduler::check_due(const TransportClock& clock,
                                                const Session& session,
                                                int block_frames) {
    const auto lock_wait_t0 = std::chrono::steady_clock::now();
    std::unique_lock<std::mutex> live_lock(impl_->live_mutex);
    {
        const auto waited = static_cast<std::uint64_t>(
            std::chrono::duration_cast<std::chrono::microseconds>(
                std::chrono::steady_clock::now() - lock_wait_t0).count());
        std::uint64_t prev = g_checkdue_lock_wait_max_us.load(std::memory_order_relaxed);
        while (waited > prev && !g_checkdue_lock_wait_max_us.compare_exchange_weak(
                                    prev, waited, std::memory_order_relaxed)) {}
    }
    impl_->due_index.reset();
    Frame cur = clock.position().frame;
    const Frame block_end = cur + std::max(0, block_frames);

    for (std::size_t i = 0; i < impl_->jumps.size(); ++i) {
        auto& j = impl_->jumps[i];
        if (j.status != JumpStatus::Pending && j.status != JumpStatus::Armed)
            continue;

        bool fire = false;
        Frame trigger_frame = cur;
        switch (j.trigger) {
            case JumpTrigger::Immediate:
                fire = (j.status == JumpStatus::Armed);
                trigger_frame = cur;
                break;
            case JumpTrigger::AtSongEnd:
                // Check if the current song ends within this block.
                for (const auto& song : session.songs) {
                    if (cur <= song.end_frame && block_end >= song.end_frame) {
                        fire = true;
                        trigger_frame = song.end_frame;
                        break;
                    }
                }
                break;
            case JumpTrigger::AtRegionEnd:
                for (const auto& song : session.songs) {
                    for (const auto& region : song.regions) {
                        if (cur <= region.end_frame && block_end >= region.end_frame) {
                            fire = true;
                            trigger_frame = region.end_frame;
                            break;
                        }
                    }
                    if (fire) break;
                }
                break;
            case JumpTrigger::AtFrame:
                if (j.trigger_frame && cur <= *j.trigger_frame && block_end >= *j.trigger_frame) {
                    fire = true;
                    trigger_frame = *j.trigger_frame;
                }
                break;
        }

        if (fire) {
            auto resolved = resolve_jump_target(j.target, session, clock);
            if (resolved.is_ok()) {
                const Frame target_frame = resolved.unwrap();
                impl_->due_index = i;
                j.status = JumpStatus::Armed;
                jump_debug_log(
                    "[LT_JUMP_DEBUG][scheduler] due jump_id=%s trigger=%s block_start=%lld block_end=%lld trigger_frame=%lld target_frame=%lld prepared=%d suppress_seek_fade=%d\n",
                    j.jump_id.c_str(),
                    trigger_name(j.trigger),
                    static_cast<long long>(cur),
                    static_cast<long long>(block_end),
                    static_cast<long long>(trigger_frame),
                    static_cast<long long>(target_frame),
                    j.prepared_voice_map ? 1 : 0,
                    j.suppress_seek_fade ? 1 : 0);
                return DueJump{target_frame, trigger_frame,
                               j.prepared_voice_map,
                               j.suppress_seek_fade};
            }
            j.status         = JumpStatus::Failed;
            j.failure_reason = resolved.error();
        }
    }
    return std::nullopt;
}

std::optional<AnnounceableJump> JumpScheduler::peek_announceable_jump(
    const Session& session, const TransportClock& clock) const {
    std::lock_guard live_lock(impl_->live_mutex);
    const Frame cur = clock.position().frame;

    std::optional<AnnounceableJump> best;
    for (const auto& j : impl_->jumps) {
        if (j.status != JumpStatus::Pending && j.status != JumpStatus::Armed)
            continue;
        // Marker destinations are announced by id; frame destinations (the vamp
        // loop schedules one at the section's start frame) are announced by
        // resolving whatever section marker sits on that frame. Other kinds
        // (region/song/next/previous) have no section name to speak.
        if (j.target.kind != JumpTarget::Kind::Marker &&
            j.target.kind != JumpTarget::Kind::Frame)
            continue;

        // Resolve the trigger frame ahead of time. Immediate jumps have no lead
        // time, so they are not announceable.
        Frame trigger_frame = -1;
        switch (j.trigger) {
            case JumpTrigger::Immediate:
                continue;
            case JumpTrigger::AtFrame:
                if (j.trigger_frame) trigger_frame = *j.trigger_frame;
                break;
            case JumpTrigger::AtSongEnd:
                for (const auto& song : session.songs)
                    if (song.end_frame > cur &&
                        (trigger_frame < 0 || song.end_frame < trigger_frame))
                        trigger_frame = song.end_frame;
                break;
            case JumpTrigger::AtRegionEnd:
                for (const auto& song : session.songs)
                    for (const auto& region : song.regions)
                        if (region.end_frame > cur &&
                            (trigger_frame < 0 || region.end_frame < trigger_frame))
                            trigger_frame = region.end_frame;
                break;
        }
        if (trigger_frame <= cur) continue;  // already past or unresolved

        // Find the destination marker to read its kind/variant. A Marker target
        // names it by id; a Frame target (vamp loop) is matched by position —
        // the section marker landed on, which is the section being vamped.
        const Marker* dest = nullptr;
        if (j.target.kind == JumpTarget::Kind::Marker && j.target.id) {
            for (const auto& song : session.songs)
                for (const auto& m : song.markers)
                    if (m.id == *j.target.id) { dest = &m; break; }
        } else if (j.target.kind == JumpTarget::Kind::Frame && j.target.frame) {
            dest = section_marker_at_frame(session, *j.target.frame);
        }

        AnnounceableJump candidate;
        candidate.trigger_frame = trigger_frame;
        candidate.has_marker_target = dest != nullptr;
        if (dest) {
            candidate.target_frame = dest->frame;
            candidate.target_kind = dest->kind;
            candidate.target_variant = dest->variant;
        }
        if (!best || candidate.trigger_frame < best->trigger_frame)
            best = candidate;
    }
    return best;
}

void JumpScheduler::mark_executed(Frame from_frame, Frame to_frame) {
    std::lock_guard live_lock(impl_->live_mutex);
    if (!impl_->due_index) return;
    auto& j        = impl_->jumps[*impl_->due_index];
    j.status        = JumpStatus::Executed;
    j.executed_frame = to_frame;
    impl_->due_index.reset();

    if (impl_->on_executed)
        impl_->on_executed(j, from_frame, to_frame);

    constexpr std::size_t kMaxJumpHistory = 32;
    std::size_t finished = 0;
    for (const auto& jump : impl_->jumps) {
        if (jump.status == JumpStatus::Executed ||
            jump.status == JumpStatus::Cancelled ||
            jump.status == JumpStatus::Failed) {
            ++finished;
        }
    }
    if (finished > kMaxJumpHistory) {
        std::size_t to_remove = finished - kMaxJumpHistory;
        impl_->jumps.erase(
            std::remove_if(impl_->jumps.begin(), impl_->jumps.end(),
                [&to_remove](const ScheduledJump& jump) {
                    if (to_remove == 0) return false;
                    if (jump.status == JumpStatus::Executed ||
                        jump.status == JumpStatus::Cancelled ||
                        jump.status == JumpStatus::Failed) {
                        --to_remove;
                        return true;
                    }
                    return false;
                }),
            impl_->jumps.end());
    }
}

std::vector<ScheduledJump> JumpScheduler::jump_list() const {
    std::lock_guard live_lock(impl_->live_mutex);
    return impl_->jumps;
}

void JumpScheduler::set_jump_executed_callback(JumpExecutedCallback cb) {
    impl_->on_executed = std::move(cb);
}

} // namespace lt
