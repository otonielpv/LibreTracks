#include <lt_engine/core/problems.h>
#include <lt_engine/engine_impl.h>
#include <lt_engine/core/device_profile.h>
#include <lt_engine/core/engine_core.h>
#include <lt_engine/core/thread_policy.h>
#include <lt_engine/core/events.h>
#include <lt_engine/debug/logging.h>
#include <lt_engine/render/pitch_resolution.h>
#include <lt_engine/render/gain_ramp.h>
#include <lt_engine/render/region_envelope.h>
#include <lt_engine/render/track_renderer.h>
#include <lt_engine/scheduler/jump_scheduler.h>
#include <lt_engine/sources/io_throttle.h>
#include <nlohmann/json.hpp>
#include <algorithm>
#include <atomic>
#include <cctype>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <mutex>
#include <queue>
#include <stdexcept>
#include <string>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#if defined(_WIN32)
#  define WIN32_LEAN_AND_MEAN
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#  include <psapi.h>  // GetProcessMemoryInfo — page-fault diagnostics
#endif

namespace lt {

namespace {
// Render pool size the policy recommends for this machine.
int recommended_render_threads_now() {
    const unsigned hw = std::thread::hardware_concurrency();
    return lt_recommend_render_threads_for(lt_device_profile().device_class,
                                           hw > 0 ? static_cast<int>(hw) : 0);
}
} // namespace


using json = nlohmann::json;

namespace {

// Shortest walk of a live volume change: long enough not to click, short
// enough that a fader still feels immediate.
constexpr double kGainDeclickSeconds = 0.02;

/// Where a live volume change starts and how many frames it takes. Stopped,
/// there is nothing to declick: the frame does not move and the ramp would
/// play on the next start.
std::pair<Frame, Frame> live_gain_ramp(const ClockPosition& pos, double seconds, int sample_rate) {
    if (pos.state != TransportState::Playing) return {pos.frame, 0};
    return {pos.frame, static_cast<Frame>(std::max(seconds, kGainDeclickSeconds) * sample_rate)};
}
constexpr float kMaxMetronomeVolume = kMaxAuxGain;

#if defined(_WIN32)
// Raise the process working-set MINIMUM so Windows stops trimming our resident
// pages during an import burst. The diagnostics showed ~300k page faults per
// 500ms while a new song decoded, stalling the audio callback for 100-400ms as
// it fault-paged its own buffers back in (LT_AUDIO_DIAG cbwork spikes with high
// pf+=). A large guaranteed minimum keeps the audio thread's working set
// resident through the burst. Best-effort: failure is non-fatal (logged).
void raise_process_working_set_minimum() {
    // The diagnostics showed the working set spiking to ~2.5GB during an import
    // (each track decodes to a full float32 buffer + resample doubles it), and
    // Windows trimming everything above the floor caused ~300k soft faults per
    // 500ms that stalled the audio callback. A 512MB floor was useless because
    // the real footprint is several GB. Size the floor to cover the spike:
    // min(4GB, 25% of physical RAM), so the audio thread's pages stay resident
    // through the burst. On a 32GB machine that reserves ~4GB — cheap insurance.
    MEMORYSTATUSEX mem{};
    mem.dwLength = sizeof(mem);
    unsigned long long total_ram = 0;
    if (GlobalMemoryStatusEx(&mem))
        total_ram = mem.ullTotalPhys;

    SIZE_T min_bytes = 4ull * 1024 * 1024 * 1024;  // 4 GB default ceiling
    if (total_ram > 0) {
        const SIZE_T quarter = static_cast<SIZE_T>(total_ram / 4);
        min_bytes = std::min<SIZE_T>(min_bytes, quarter);
    }
    // Never go below 1GB (a multitrack session's resident floor).
    min_bytes = std::max<SIZE_T>(min_bytes, 1024ull * 1024 * 1024);

    if (const char* v = std::getenv("LIBRETRACKS_MIN_WORKING_SET_MB")) {
        const long mb = std::atol(v);
        if (mb >= 64 && mb <= 32768)
            min_bytes = static_cast<SIZE_T>(mb) * 1024 * 1024;
    }
    SIZE_T max_bytes = min_bytes + 1024ull * 1024 * 1024;  // +1GB headroom

    // QUOTA_LIMITS_HARDWS_MIN_ENABLE makes the minimum a hard floor Windows
    // won't trim below, which is the whole point here.
    const BOOL ok = SetProcessWorkingSetSizeEx(
        GetCurrentProcess(), min_bytes, max_bytes,
        QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE);
    lt_debug_log("[LT_AUDIO_DIAG] SetProcessWorkingSetSizeEx min=%lluMB max=%lluMB ok=%d err=%lu\n",
                 static_cast<unsigned long long>(min_bytes / (1024 * 1024)),
                 static_cast<unsigned long long>(max_bytes / (1024 * 1024)),
                 ok ? 1 : 0, ok ? 0ul : GetLastError());
}
#endif

bool env_flag_enabled(const char* name) {
    const char* raw = std::getenv(name);
    if (!raw) return false;
    std::string value = raw;
    std::transform(value.begin(), value.end(), value.begin(),
                   [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    return value == "1" || value == "true" || value == "yes" || value == "on";
}

// Single source of truth for LIBRETRACKS_AUDIO_DEBUG. Cached on first call so
// we don't getenv() per log line. Anything that wants to print engine internals
// to stdout in dev should check this first; in production builds (no env var)
// the entire diagnostic stream stays silent.
static bool audio_debug_enabled() {
    static const bool on = [] {
        const char* raw = std::getenv("LIBRETRACKS_AUDIO_DEBUG");
        if (!raw) return false;
        std::string value = raw;
        std::transform(value.begin(), value.end(), value.begin(),
                       [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
        return value == "1" || value == "true" || value == "yes" || value == "on";
    }();
    return on;
}

static bool jump_debug_enabled() {
    static const bool on = audio_debug_enabled() || env_flag_enabled("LIBRETRACKS_JUMP_DEBUG");
    return on;
}

static void debug_log(const char* fmt, ...) {
    if (!audio_debug_enabled() && !jump_debug_enabled()) return;
    va_list args;
    va_start(args, fmt);
    lt_debug_vlog(fmt, args);
    va_end(args);
}

struct PreparedVoiceDebugSummary {
    int voices = 0;
    int queued_min = 0;
    int queued_max = 0;
    int queued_total = 0;
};

PreparedVoiceDebugSummary summarize_prepared_voice_map(
    const std::shared_ptr<const PreparedVoiceMap>& voices) {
    PreparedVoiceDebugSummary out;
    if (!voices || voices->empty())
        return out;
    out.queued_min = std::numeric_limits<int>::max();
    for (const auto& kv : *voices) {
        if (!kv.second) continue;
        const int queued = kv.second->queued_output_frames();
        ++out.voices;
        out.queued_total += queued;
        out.queued_min = std::min(out.queued_min, queued);
        out.queued_max = std::max(out.queued_max, queued);
    }
    if (out.voices == 0)
        out.queued_min = 0;
    return out;
}

const char* jump_target_kind_name(JumpTarget::Kind kind) noexcept {
    switch (kind) {
        case JumpTarget::Kind::Marker: return "Marker";
        case JumpTarget::Kind::Region: return "Region";
        case JumpTarget::Kind::Song: return "Song";
        case JumpTarget::Kind::NextSong: return "NextSong";
        case JumpTarget::Kind::PreviousSong: return "PreviousSong";
        case JumpTarget::Kind::Frame: return "Frame";
    }
    return "Unknown";
}

const char* jump_trigger_name(JumpTrigger trigger) noexcept {
    switch (trigger) {
        case JumpTrigger::Immediate: return "Immediate";
        case JumpTrigger::AtRegionEnd: return "AtRegionEnd";
        case JumpTrigger::AtSongEnd: return "AtSongEnd";
        case JumpTrigger::AtFrame: return "AtFrame";
    }
    return "Unknown";
}

// Ratio of source frames consumed per timeline frame for a given clip's
// effective render path. Warp uses warp_time_ratio; varispeed uses pitch_scale
// (the renderer reads source_frame + timeline_offset * pitch_scale). When both
// are active (warp + transpose under Bungee), Bungee handles pitch internally
// without changing source consumption rate, so only warp_time_ratio applies.
double source_per_timeline_ratio(const PitchRenderDecision& decision) noexcept {
    if (decision.warp_active) {
        return decision.warp_time_ratio > 0.0 && std::isfinite(decision.warp_time_ratio)
            ? decision.warp_time_ratio
            : 1.0;
    }
    if (decision.path == ClipPathKind::Varispeed
        && decision.pitch_scale > 0.0
        && std::isfinite(decision.pitch_scale)) {
        return decision.pitch_scale;
    }
    return 1.0;
}

Frame clip_source_frame_at_timeline(const Track& track,
                                    const Clip& clip,
                                    const Song& song,
                                    Frame timeline_frame) noexcept {
    const Frame timeline_offset =
        std::max<Frame>(0, timeline_frame - clip.timeline_start_frame);
    const auto decision = resolve_pitch_render_decision(
        track, clip, song, timeline_frame);
    const double ratio = source_per_timeline_ratio(decision);
    if (decision.warp_active)
        return clip.source_start_frame + static_cast<Frame>(clip_source_offset_frames(
            song, clip, clip.timeline_start_frame + timeline_offset, ratio));
    return clip.source_start_frame
        + static_cast<Frame>(static_cast<double>(timeline_offset) * ratio);
}

int clip_source_frames_for_timeline_span(const Track& track,
                                         const Clip& clip,
                                         const Song& song,
                                         Frame timeline_frame,
                                         Frame timeline_frames) noexcept {
    if (timeline_frames <= 0) return 0;
    const auto decision = resolve_pitch_render_decision(
        track, clip, song, timeline_frame);
    const double ratio = source_per_timeline_ratio(decision);
    const double span = decision.warp_active
        ? clip_source_offset_frames(song, clip, timeline_frame + timeline_frames, ratio)
            - clip_source_offset_frames(song, clip, timeline_frame, ratio)
        : static_cast<double>(timeline_frames) * ratio;
    return static_cast<int>(std::min<Frame>(
        static_cast<Frame>(std::ceil(std::max(0.0, span))),
        static_cast<Frame>(std::numeric_limits<int>::max())));
}

void request_jump_target_audio(SourceManager& sources,
                               const Session& session,
                               Frame target_frame,
                               int window_frames) noexcept {
    for (const auto& song : session.songs) {
        if (target_frame < song.start_frame || target_frame >= song.end_frame)
            continue;
        for (const auto& track : song.tracks) {
            if (track.kind != TrackKind::Audio)
                continue;
            for (const auto& clip : track.clips) {
                const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
                if (target_frame < clip.timeline_start_frame || target_frame >= clip_end)
                    continue;
                const Frame source_frame = clip_source_frame_at_timeline(
                    track, clip, song, target_frame);
                sources.request_range(
                    clip.source_id,
                    source_frame,
                    clip_source_frames_for_timeline_span(
                        track, clip, song, target_frame, window_frames),
                    // Urgent: this is the window wait_jump_target_audio_ready
                    // BLOCKS on, and the caller is the Tauri command thread —
                    // every millisecond it spends here is a millisecond of
                    // frozen UI. On the read-ahead lane it queues behind the
                    // 20s prefetch of every previous jump.
                    /*urgent=*/true);
            }
        }
        return;
    }
}

int seek_source_wait_ms() {
    static const int value = [] {
        const char* v = std::getenv("LIBRETRACKS_SEEK_SOURCE_WAIT_MS");
        if (!v) return 750;
        const int parsed = std::atoi(v);
        return parsed >= 0 && parsed <= 10000 ? parsed : 750;
    }();
    return value;
}

bool jump_target_audio_ready(SourceManager& sources,
                             const Session& session,
                             Frame target_frame,
                             int window_frames) noexcept {
    for (const auto& song : session.songs) {
        if (target_frame < song.start_frame || target_frame >= song.end_frame)
            continue;
        for (const auto& track : song.tracks) {
            if (track.kind != TrackKind::Audio)
                continue;
            for (const auto& clip : track.clips) {
                const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
                if (target_frame < clip.timeline_start_frame || target_frame >= clip_end)
                    continue;
                const auto source = sources.get_shared(clip.source_id);
                if (!source || !source->is_streaming())
                    continue;
                const Frame source_frame = clip_source_frame_at_timeline(
                    track, clip, song, target_frame);
                const Frame read_start = std::max<Frame>(0, source_frame);
                if (read_start >= source->duration_frames())
                    continue;
                const int requested_frames = std::max(1,
                    clip_source_frames_for_timeline_span(
                        track, clip, song, target_frame, window_frames));
                const int frames = std::max(1, static_cast<int>(std::min<Frame>(
                    std::min<Frame>(
                        static_cast<Frame>(requested_frames),
                        source->duration_frames() - read_start),
                    static_cast<Frame>(std::numeric_limits<int>::max()))));
                if (!source->is_range_ready(read_start, frames))
                    return false;
            }
        }
        break;
    }
    return true;
}

void wait_jump_target_audio_ready(SourceManager& sources,
                                  const Session& session,
                                  Frame target_frame,
                                  int window_frames) noexcept {
    request_jump_target_audio(sources, session, target_frame, window_frames);
    if (jump_target_audio_ready(sources, session, target_frame, window_frames))
        return;

    const int wait_ms = seek_source_wait_ms();
    if (wait_ms <= 0)
        return;

    const auto start = std::chrono::steady_clock::now();
    const auto deadline = start + std::chrono::milliseconds(wait_ms);
    while (std::chrono::steady_clock::now() < deadline) {
        if (jump_target_audio_ready(sources, session, target_frame, window_frames))
            return;
        // See wait_playback_audio_window_ready: the blocks are already queued
        // and de-duplicated, so re-requesting each millisecond only contends
        // for the fill queue's lock.
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }

    if (jump_debug_enabled()) {
        const auto elapsed = std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - start).count();
        debug_log(
            "[LT_JUMP_DEBUG][native-command] seek_source_window_timeout target_frame=%lld window_frames=%d wait_ms=%d elapsed_ms=%lld\n",
            static_cast<long long>(target_frame),
            window_frames,
            wait_ms,
            static_cast<long long>(elapsed));
    }
}

// How long a stopped/paused seek may BLOCK the command thread waiting for the
// destination audio to reach RAM. Kept in the same order of magnitude as the
// live-jump budget (seek_source_wait_ms, 750ms): a paused seek has no less
// urgency than a live one — the user is waiting on it with the transport idle,
// which is precisely when a stall is most visible. The blocking wait only has
// to cover the FIRST blocks; `prefetch` below keeps filling the rest while the
// clock already runs.
int playback_prepare_wait_ms() {
    static const int value = [] {
        const char* v = std::getenv("LIBRETRACKS_PLAYBACK_PREPARE_WAIT_MS");
        if (!v) return 750;
        const int parsed = std::atoi(v);
        return parsed >= 0 && parsed <= 120000 ? parsed : 750;
    }();
    return value;
}

// Audio that must be resident BEFORE a paused seek releases the transport.
//
// This used to be 20s, which made "pause → jump → play" feel far slower than
// the same jump taken while playing, even though a paused engine has the disk
// to itself. The cost is not the disk, it is the policy: 20s x every track x
// every song overlapping the window is ~100x the live-jump request, and the
// caller blocks on ALL of it before the clock is allowed to move.
//
// The gate only needs to cover the audio consumed until the fill workers catch
// up, so it is now sized like the live jump. The wider read-ahead still
// happens — see playback_prefetch_window_frames — it just no longer blocks.
int playback_prepare_window_frames(int sample_rate) {
    const int sr = sample_rate > 0 ? sample_rate : 48000;
    int ms = 400;
    if (const char* v = std::getenv("LIBRETRACKS_PLAYBACK_PREPARE_MS")) {
        const int parsed = std::atoi(v);
        if (parsed >= 10 && parsed <= 120000)
            ms = parsed;
    }
    return std::max(4096, static_cast<int>(
        static_cast<long long>(sr) * ms / 1000));
}

// Non-blocking read-ahead issued alongside the (small) blocking gate. This is
// what the old 20s window was really useful for; it just must not be waited on.
int playback_prefetch_window_frames(int sample_rate) {
    const int sr = sample_rate > 0 ? sample_rate : 48000;
    int seconds = 20;
    if (const char* v = std::getenv("LIBRETRACKS_PLAYBACK_PREPARE_SECONDS")) {
        const int parsed = std::atoi(v);
        if (parsed >= 1 && parsed <= 120)
            seconds = parsed;
    }
    return std::max(4096, sr * seconds);
}

void request_playback_audio_window(SourceManager& sources,
                                   const Session& session,
                                   Frame start_frame,
                                   int window_frames) noexcept {
    if (window_frames <= 0)
        return;
    std::unordered_set<Id> active_sources;
    const Frame requested_end = start_frame + static_cast<Frame>(window_frames);
    for (const auto& song : session.songs) {
        if (start_frame < song.start_frame || start_frame >= song.end_frame)
            continue;
        for (const auto& track : song.tracks) {
            if (track.kind != TrackKind::Audio)
                continue;
            for (const auto& clip : track.clips) {
                const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
                if (clip_end > start_frame && clip.timeline_start_frame < requested_end)
                    active_sources.insert(clip.source_id);
            }
        }
        break;
    }
    const int effective_window = lt_playback_prefetch_window_frames(
        lt_device_profile(),
        session.sample_rate,
        active_sources.size(),
        window_frames);
    const Frame end_frame = start_frame + static_cast<Frame>(effective_window);
    if (effective_window < window_frames &&
        lt_env_flag_enabled("LIBRETRACKS_AUDIO_DIAG")) {
        lt_debug_log(
            "[LT_PREFETCH_CAP] requested=%d effective=%d active_sources=%zu cache=%zuMB\n",
            window_frames, effective_window, active_sources.size(),
            lt_device_profile().source_cache_mb);
    }
    for (const auto& song : session.songs) {
        // Only the song that CONTAINS the start frame is urgent. A wide window
        // spills into the next song(s), and pulling their clips in makes the
        // caller pay for audio the user has not asked to hear yet — the live
        // jump path (request_jump_target_audio) deliberately stops at one song
        // for the same reason.
        if (start_frame < song.start_frame || start_frame >= song.end_frame)
            continue;
        for (const auto& track : song.tracks) {
            if (track.kind != TrackKind::Audio)
                continue;
            for (const auto& clip : track.clips) {
                const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
                const Frame overlap_start = std::max(start_frame, clip.timeline_start_frame);
                const Frame overlap_end = std::min(end_frame, clip_end);
                if (overlap_end <= overlap_start)
                    continue;
                const Frame source_frame = clip_source_frame_at_timeline(
                    track, clip, song, overlap_start);
                const int frames = clip_source_frames_for_timeline_span(
                    track, clip, song, overlap_start, overlap_end - overlap_start);
                sources.request_range(clip.source_id, source_frame, frames);
            }
        }
        return;
    }
}

bool playback_audio_window_ready(SourceManager& sources,
                                 const Session& session,
                                 Frame start_frame,
                                 int window_frames) noexcept {
    if (window_frames <= 0)
        return true;
    const Frame end_frame = start_frame + static_cast<Frame>(window_frames);
    for (const auto& song : session.songs) {
        // Must mirror request_playback_audio_window's song filter exactly.
        // If this scanned songs the request path never enqueues, the wait loop
        // would spin until its deadline on blocks nobody asked for.
        if (start_frame < song.start_frame || start_frame >= song.end_frame)
            continue;
        for (const auto& track : song.tracks) {
            if (track.kind != TrackKind::Audio)
                continue;
            for (const auto& clip : track.clips) {
                const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
                const Frame overlap_start = std::max(start_frame, clip.timeline_start_frame);
                const Frame overlap_end = std::min(end_frame, clip_end);
                if (overlap_end <= overlap_start)
                    continue;
                const auto source = sources.get_shared(clip.source_id);
                if (!source || !source->is_streaming())
                    continue;
                const Frame source_frame = clip_source_frame_at_timeline(
                    track, clip, song, overlap_start);
                const Frame read_start = std::max<Frame>(0, source_frame);
                if (read_start >= source->duration_frames())
                    continue;
                const int requested_frames = std::max(1,
                    clip_source_frames_for_timeline_span(
                        track, clip, song, overlap_start, overlap_end - overlap_start));
                const int frames = std::max(1, static_cast<int>(std::min<Frame>(
                    std::min<Frame>(
                        static_cast<Frame>(requested_frames),
                        source->duration_frames() - read_start),
                    static_cast<Frame>(std::numeric_limits<int>::max()))));
                if (!source->is_range_ready(read_start, frames))
                    return false;
            }
        }
        break;
    }
    return true;
}

void wait_playback_audio_window_ready(SourceManager& sources,
                                      const Session& session,
                                      Frame start_frame,
                                      int window_frames) noexcept {
    request_playback_audio_window(sources, session, start_frame, window_frames);
    if (playback_audio_window_ready(sources, session, start_frame, window_frames))
        return;

    const int wait_ms = playback_prepare_wait_ms();
    if (wait_ms <= 0)
        return;

    const auto start = std::chrono::steady_clock::now();
    const auto deadline = start + std::chrono::milliseconds(wait_ms);
    while (std::chrono::steady_clock::now() < deadline) {
        if (playback_audio_window_ready(sources, session, start_frame, window_frames))
            return;
        // Deliberately NOT re-requesting the window here. request_range() already
        // enqueued every missing block and de-duplicates against queued_blocks_,
        // so re-issuing it every 1ms only re-walked all clips and re-locked the
        // fill queue hundreds of times, stealing the very lock the fill workers
        // need to drain it.
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }

    if (jump_debug_enabled()) {
        const auto elapsed = std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - start).count();
        debug_log(
            "[LT_JUMP_DEBUG][native-command] playback_prepare_window_timeout start_frame=%lld window_frames=%d wait_ms=%d elapsed_ms=%lld\n",
            static_cast<long long>(start_frame),
            window_frames,
            wait_ms,
            static_cast<long long>(elapsed));
    }
}

// Fires the moment the DLL is loaded by Windows, before any exported function is called.
struct DllLoadProbe {
    DllLoadProbe() {
        if (!audio_debug_enabled()) return;
        lt_reset_debug_log_file();
        lt_debug_log("[LT_PITCH_DEBUG] DLL_LOADED lt_audio_engine_v2\n");
    }
};
static DllLoadProbe s_dll_load_probe;

template <typename Update>
bool update_track_session(std::shared_ptr<const Session>& session,
                          Mixer* mixer,
                          const Id& track_id,
                          Update update) {
    if (!session) return false;
    auto next_session = std::make_shared<Session>(*session);
    bool changed = false;
    for (auto& song : next_session->songs) {
        for (auto& track : song.tracks) {
            if (track.id == track_id) {
                update(track);
                changed = true;
            }
        }
    }
    if (!changed) return false;
    session = next_session;
    if (mixer) mixer->set_session(next_session, /*preserve_realtime_state=*/true);
    return true;
}

bool session_contains_source(const Session& session, const Id& source_id) {
    return std::any_of(session.sources.begin(), session.sources.end(),
        [&](const Source& source) { return source.id == source_id; });
}

// Whether any region needs Bungee voices at all. Sessions without warp never
// call render_path_stretched, so they must not pay for a per-source rebuild.
bool session_has_warp_region(const Session& session) {
    for (const auto& song : session.songs) {
        for (const auto& region : song.regions) {
            if (region.warp_enabled && region.warp_source_bpm > 0.0)
                return true;
        }
    }
    return false;
}

bool session_sources_ready(const Session& session, const SourceManager& sources) {
    for (const auto& source : session.sources) {
        const DecodedSource* decoded = sources.get(source.id);
        if (!decoded || !decoded->is_loaded())
            return false;
    }
    return true;
}

std::vector<std::pair<Id, Frame>> session_clip_heads(const Session& session) {
    std::vector<std::pair<Id, Frame>> clip_heads;
    for (const auto& song : session.songs)
        for (const auto& track : song.tracks)
            for (const auto& clip : track.clips)
                clip_heads.emplace_back(clip.source_id, clip.source_start_frame);
    return clip_heads;
}

} // namespace

// ---------------------------------------------------------------------------
// Event queue
// ---------------------------------------------------------------------------
struct EngineImpl::EventQueue {
    std::mutex            mtx;
    std::queue<std::string> events;   // JSON strings

    void push(const std::string& ev_json) {
        std::lock_guard lock(mtx);
        // Polling is optional: without a reader it must not grow for hours.
        if (events.size() >= 1000) events.pop();
        events.push(ev_json);
    }

    std::string pop() {
        std::lock_guard lock(mtx);
        if (events.empty()) return "";
        auto front = std::move(events.front());
        events.pop();
        return front;
    }
};

// ---------------------------------------------------------------------------
// Silent audio callback (Phases 1-5: device open but no audio output)
// ---------------------------------------------------------------------------
class EngineImpl::SilentCallback : public AudioRenderCallback {
public:
    void render(float** output_channels,
                int     num_channels,
                int     num_frames,
                double  /*sample_rate*/) noexcept override {
        for (int ch = 0; ch < num_channels; ++ch)
            std::fill(output_channels[ch], output_channels[ch] + num_frames, 0.f);
    }
};

// ---------------------------------------------------------------------------
// EngineImpl
// ---------------------------------------------------------------------------
EngineImpl::EngineImpl()
    : device_manager_(std::make_unique<AudioDeviceManager>())
    , event_queue_(std::make_unique<EventQueue>())
    , silent_callback_(std::make_unique<SilentCallback>())
{}

EngineImpl::~EngineImpl() {
    if (state_ == State::Initialized)
        shutdown();
    else if (device_manager_)
        // Not initialized (or already shut down): still make sure any stream
        // AND the fallback pump are stopped before member destruction — the
        // pump renders into mixer_/silent_callback_, which die before
        // device_manager_ (reverse declaration order).
        device_manager_->close_device();
}

Result<void> EngineImpl::initialize() {
    if (state_ == State::Initialized)
        return Result<void>::err("Engine already initialized");

    // Session/profile banners are field diagnostics, not errors. Release builds
    // keep the file quiet unless diagnostics were explicitly enabled.
    if (lt_env_flag_enabled("LIBRETRACKS_AUDIO_DIAG")) {
        lt_debug_log("[LT_SESSION] engine initialize at %s\n",
                     lt_debug_datetime().c_str());
        const auto& device = lt_device_profile();
        lt_debug_log(
            "[LT_DEVICE] class=%s ram=%.2fGB available=%.2fGB budget=%lluMB "
            "cores=%d decode=%d fill=%d cache=%zuMB readahead=%zublocks\n",
            lt_device_class_name(device.device_class),
            device.physical_ram_bytes / (1024.0 * 1024.0 * 1024.0),
            device.available_ram_bytes / (1024.0 * 1024.0 * 1024.0),
            static_cast<unsigned long long>(device.usable_budget_bytes / (1024 * 1024)),
            device.cores, device.decode_threads, device.fill_threads,
            device.source_cache_mb, device.protected_blocks_per_source);
    }

    clock_          = std::make_unique<TransportClock>(48000);
    scheduler_      = std::make_unique<JumpScheduler>();
    source_manager_ = std::make_unique<SourceManager>();
    source_manager_->set_source_ready_callback([this](const Id& source_id) {
        // Race-safe: load session_ atomically. The control thread may be
        // reassigning session_ concurrently (LoadSession / transpose / etc.),
        // and a non-atomic shared_ptr copy can yield a dangling control block
        // → silent SEH crash on the decode worker thread.
        auto current_session = std::atomic_load(&session_);
        if (!current_session || !session_contains_source(*current_session, source_id))
            return;

        const bool all_ready = session_sources_ready(*current_session, *source_manager_);
        // LoadSession asks for these heads before cold sources have been
        // published, so that first pass can legitimately pin 0/N. Retry as each
        // source becomes available: preload_clip_heads replaces the set and
        // therefore progressively retains every head that can now be served.
        // The final callback leaves the complete first-play working set pinned.
        source_manager_->preload_clip_heads(session_clip_heads(*current_session));
        // Rebuild as sources land, not only once the LAST one is decoded.
        //
        // This used to wait for `all_ready`, which on a big session means the
        // whole decode. A warp clip with no Bungee voice renders silence
        // (render_path_stretched returns 0), so every warped/transposed region
        // stayed mute for the entire load while the metronome and voice guide —
        // mixed after the track loop and independent of voices — kept sounding.
        // That is the reported "everything is muted, audio only comes back at a
        // marker with the count-in".
        //
        // Playback streams from the on-disk PCM cache (a source is "loaded" as
        // soon as it is cache_ready — only the eager head blocks live in RAM),
        // so the wait is not proportional to total audio size. It is still long
        // whenever any source misses try_install_native_file's
        // `info.samplerate == engine_sample_rate` fast path and has to go
        // through decode+resample+cache-write: on a mixed-rate session one
        // whole group always does, and the last of them gates every warp voice.
        //
        // rebuild_for_session already reuses existing voices by clip id and
        // skips clips whose source is still decoding, so calling it repeatedly
        // only ever ADDS the voices that just became possible. It takes
        // build_mutex and publishes atomically, which is what makes it safe from
        // this worker thread; the earlier crash this gate was papering over came
        // from the non-atomic session_ copy fixed above.
        if (bungee_voices_ && bungee_voices_->is_available() && clock_
            && session_has_warp_region(*current_session)) {
            bungee_voices_->rebuild_for_session(
                *current_session, *source_manager_, clock_->position().frame);
        }
        if (prearmed_jumps_ && all_ready) {
            const auto rev = prearm_revision_.load(std::memory_order_relaxed);
            prearmed_jumps_->prepare_all_targets_async(
                current_session, source_manager_.get(), rev);
        }
    });
    bungee_voices_  = std::make_unique<BungeeVoiceManager>();
    prearmed_jumps_ = std::make_unique<PrearmedJumpManager>();
    prearmed_jumps_->set_playhead_provider([this] {
        return clock_ ? clock_->position().frame : Frame{0};
    });
    worker_pool_    = std::make_unique<DecodeWorkerPool>();
    // The prep queue + source manager now PERSIST for the engine's lifetime —
    // they are NOT destroyed/recreated per LoadSession. This lets a source
    // decoded early (e.g. on library import, or a previous session) survive a
    // LoadSession instead of being cancelled + cleared + re-decoded. LoadSession
    // cancels obsolete pending work and keeps shared/ready sources. Only a real
    // sample-rate change (different cache) clears + re-decodes.
    prep_queue_ = std::make_unique<SourcePreparationQueue>(
        source_manager_.get(),
        worker_pool_.get(),
        [this](EngineEvent ev){ push_event(std::move(ev)); },
        clock_ ? clock_->sample_rate() : 48000);
    mixer_          = std::make_unique<Mixer>(
        std::shared_ptr<const Session>{},
        source_manager_.get(),
        clock_.get(),
        scheduler_.get());
    mixer_->set_metronome_config(metronome_config_);
    mixer_->set_bungee_voice_manager(bungee_voices_.get());
    mixer_->set_audio_clock_stamp(&audio_clock_stamp_);

#if defined(_WIN32)
    // Keep the audio thread's pages resident through import memory bursts.
    raise_process_working_set_minimum();
#endif

    // Open the default audio device with the silent callback.
    auto open_result = device_manager_->open_device(current_device_request_, mixer_.get());
    if (open_result.is_err()) {
        // Non-fatal: engine works without a device (useful in tests).
        push_event(EvDeviceError{ "Could not open default device: " + open_result.error() });
        report_problem("audio device could not be opened: " + open_result.error());
    } else {
        // Update clock sample rate to the negotiated device rate.
        int sr = device_manager_->actual_sample_rate();
        if (sr > 0)
            clock_->set_sample_rate(sr);

        push_event(EvDeviceChanged{
            device_manager_->actual_device_name(),
            device_manager_->actual_device_name(),
            device_manager_->actual_sample_rate(),
            device_manager_->actual_buffer_size(),
        });
    }

    // Rebuild the preparation queue at the *negotiated* device rate. It was
    // constructed above with the clock's 48000 default — BEFORE the device was
    // opened — because the worker pool + source manager must exist first. On a
    // device whose native rate isn't 48000 (e.g. a 44.1kHz endpoint), leaving
    // the queue at 48000 makes every source decode/resample to 48000 while the
    // clock and hardware run at 44100. Playback then plays ~44100/48000 ≈ 0.92×
    // — uniformly slow / low-pitched regardless of which SR the user picks,
    // because the decode rate, not the requested rate, is what's wrong. The
    // SR-change path (resample_sources_for_new_sample_rate) never fires on a
    // fresh start because the rate never *changes* — the queue was simply born
    // at the wrong rate. The queue is empty here (no session loaded yet), so
    // rebuilding it is free.
    {
        const int decode_sr = clock_->sample_rate() > 0 ? clock_->sample_rate() : 48000;
        prep_queue_ = std::make_unique<SourcePreparationQueue>(
            source_manager_.get(),
            worker_pool_.get(),
            [this](EngineEvent ev){ push_event(std::move(ev)); },
            decode_sr);
    }

    // Prepare the Bungee voice manager with the negotiated (or default) audio
    // format. Safe to call again later if the device sample rate changes.
    if (bungee_voices_) {
        const int sr  = clock_->sample_rate() > 0 ? clock_->sample_rate() : 48000;
        const int bs  = device_manager_->actual_buffer_size() > 0
                        ? device_manager_->actual_buffer_size()
                        : 1024;  // generous default; tracks the OS buffer size when available
        // Bungee's max input per block sized for warp ratios up to 4× the
        // output block. Keeps the legacy pitch path identical (it always
        // feeds exactly `bs` input frames) while letting warp pass more.
        bungee_voices_->prepare(sr, /*channels=*/2, bs * 4);
        if (prearmed_jumps_) prearmed_jumps_->prepare(sr, /*channels=*/2, bs * 4);
    }

    // Pool de render (paso 08/09). El numero sale de la politica compartida,
    // con el ajuste del usuario y el override de entorno por encima.
    if (mixer_) {
        // Por PERFIL, no sólo por núcleos: un móvil de 8 núcleos es big.LITTLE
        // y con presupuesto térmico, así que decidir por el número le daría 4
        // hilos de tiempo real. Ver lt_recommend_render_threads_for.
        const int recommended = recommended_render_threads_now();
        const char* env = std::getenv("LIBRETRACKS_RENDER_THREADS");
        const int threads = lt_resolve_render_threads(recommended,
                                                      render_threads_user_choice_, env);
        mixer_->set_render_thread_count(threads);
        render_threads_effective_ = threads;
        debug_log("[LT_THREADS] render pool: %d hilo(s) "
                  "(recomendado=%d usuario=%d env=%s)\n",
                  threads, recommended, render_threads_user_choice_, env ? env : "-");
    }

    // ── Cabecera autosuficiente del log ─────────────────────────────────────
    //
    // El log que mandó el usuario con la carga al 96 % no permitía correlacionar
    // nada: no decía versión, ni dispositivo, ni buffer, ni si Bungee estaba
    // disponible, ni cuántas voces había. Se podía demostrar que hubo
    // starvation, pero no qué llevó el callback al 96 %.
    //
    // Sin rutas de proyecto ni nombres de canciones: esto lo pega un usuario en
    // un correo.
    {
        const auto& profile = lt_device_profile();
        const std::string backend_name =
            device_manager_ ? device_manager_->actual_backend() : std::string("-");
        const unsigned hw = std::thread::hardware_concurrency();
        lt_debug_log(
            "[LT_ENGINE_INFO] libretracks engine build=%s %s | cpu_hilos=%u "
            "ram_fisica_mb=%llu perfil=%d | sr=%d buffer=%d canales=%d "
            "backend=%s | hilos_render=%d decode=%d fill=%d | bungee=%s\n",
            __DATE__, __TIME__,
            hw,
            static_cast<unsigned long long>(lt_physical_ram_bytes() / (1024ull * 1024)),
            static_cast<int>(profile.device_class),
            clock_ ? clock_->sample_rate() : 0,
            device_manager_ ? device_manager_->actual_buffer_size() : 0,
            2,
            backend_name.c_str(),
            render_threads_effective_,
            lt_recommend_worker_threads(WorkerRole::Decode),
            lt_recommend_worker_threads(WorkerRole::Fill),
#if LT_ENGINE_HAVE_BUNGEE
            (bungee_voices_ && bungee_voices_->is_available()) ? "si" : "compilado-sin-usar"
#else
            "no-compilado"
#endif
        );
    }

    state_ = State::Initialized;

    // Always log on startup so we can confirm the DLL version and backend regardless
    // of env var inheritance through Tauri's process chain.
    {
        const char* debug_flag = std::getenv("LIBRETRACKS_AUDIO_DEBUG");
        const bool bungee_ok = bungee_voices_ && bungee_voices_->is_available();
        debug_log("[LT_PITCH_DEBUG] engine_initialized pitch_backend=bungee "
            "bungee_available=%s debug_flag=%s "
            "log=D:\\Repos\\LibreTracks\\lt_pitch_debug.log\n",
            bungee_ok ? "true" : "false",
            debug_flag ? debug_flag : "(not set)");
    }

    return Result<void>::ok();
}

std::size_t EngineImpl::release_cached_audio_under_pressure(std::size_t keep_per_source) {
    if (!source_manager_)
        return 0;
    return source_manager_->release_cached_blocks_under_pressure(keep_per_source);
}

Result<void> EngineImpl::shutdown() {
    if (state_ != State::Initialized)
        return Result<void>::ok();  // idempotent

    device_manager_->close_device();
    if (mixer_) {
        mixer_->clear_session();
        // Detach the voice manager pointers before destroying the managers so
        // the (now silent) mixer cannot dereference a dangling pointer.
        mixer_->set_bungee_voice_manager(nullptr);
    }
    if (prep_queue_) { prep_queue_->cancel_all(); prep_queue_.reset(); }
    if (worker_pool_) { worker_pool_->shutdown(); }
    source_manager_->clear();
    mixer_.reset();
    clock_.reset();
    scheduler_.reset();
    std::atomic_store(&session_, std::shared_ptr<const Session>{});
    bungee_voices_.reset();
    state_ = State::ShutDown;
    return Result<void>::ok();
}

std::string EngineImpl::version() const {
    return engine_version_string();
}

std::string EngineImpl::diagnostics() const {
    return get_snapshot();
}

Result<void> EngineImpl::send_command(const std::string& cmd_json) {
    // Clear the previous error so the Rust side can tell a fresh failure
    // from a stale one. We record any new error before returning so the
    // FFI (which collapses everything to LT_ERR_INVALID_COMMAND) doesn't
    // lose the textual reason.
    {
        std::lock_guard<std::mutex> lk(last_command_error_mtx_);
        last_command_error_.clear();
    }
    Result<void> result = [&]() -> Result<void> {
        try {
            auto cmd = command_from_json(cmd_json);
            return dispatch_command(cmd);
        } catch (const std::exception& ex) {
            return Result<void>::err(std::string("command parse error: ") + ex.what());
        }
    }();
    if (result.is_err()) {
        std::lock_guard<std::mutex> lk(last_command_error_mtx_);
        last_command_error_ = result.error();
    }
    return result;
}

std::uint64_t EngineImpl::pin_standby_tag() {
    standby_session_hold_ = std::atomic_load(&session_);
    return standby_tag();
}

// What standby voices were built for: the session snapshot and the device
// geometry. Any of these changing makes them unusable.
std::uint64_t EngineImpl::standby_tag() const {
    std::uint64_t h = static_cast<std::uint64_t>(
        reinterpret_cast<std::uintptr_t>(std::atomic_load(&session_).get()));
    auto mix = [&h](std::uint64_t v) { h ^= v + 0x9e3779b97f4a7c15ull + (h << 6) + (h >> 2); };
    mix(static_cast<std::uint64_t>(clock_ ? clock_->sample_rate() : 0));
    mix(static_cast<std::uint64_t>(device_manager_ ? device_manager_->actual_buffer_size() : 0));
    return h;
}

void EngineImpl::service_control_thread_tasks() {
    if (mixer_) {
        // Las versiones retiradas del banco de muestras se liberan aquí, en el
        // hilo de control, nunca en el render.
        mixer_->sample_bank().collect_retired();
        mixer_->loop_renderer().collect_retired();
        mixer_->one_shot_renderer().collect_retired();
        mixer_->collect_retired_pad_clips();
        mixer_->collect_retired_voice_banks();
        mixer_->cue_preview().collect_retired();
        const Frame target = mixer_->take_pending_scheduled_jump();
        if (target != Mixer::kNoJumpPending
            && bungee_voices_ && bungee_voices_->is_available()
            && session_ && source_manager_) {
            bungee_voices_->rebuild_for_seek_async(
                target, *session_, *source_manager_);
        }
        const Frame prepared_target = mixer_->take_pending_prepared_jump();
        if (prepared_target != Mixer::kNoJumpPending
            && bungee_voices_ && bungee_voices_->is_available()
            && session_ && source_manager_) {
            bungee_voices_->enroll_missing_voices_async(
                prepared_target, *session_, *source_manager_);
        }
    }
    // Keep the prepared jump targets around the playhead while a song plays.
    // They were only re-ranked after a jump or an edit, so the further the
    // song ran from that point the more the prepared set pointed at targets
    // already left behind, and the jump the user then made hit nothing
    // prepared. Targets still kept are not rebuilt; only the ones that come
    // into range are, on the prearm worker at background priority.
    // Desktop only: a phone keeps one or two targets and rebuilding them in
    // the background while it plays costs CPU it does not have.
    const auto device_class = lt_device_profile().device_class;
    const bool roomy = device_class != DeviceClass::Constrained
        && device_class != DeviceClass::Handheld
        && device_class != DeviceClass::RoomyHandheld;
    if (roomy && prearmed_jumps_ && clock_ && session_ && source_manager_) {
        const auto pos = clock_->position();
        if (pos.state == TransportState::Playing) {
            const Frame every = static_cast<Frame>(clock_->sample_rate()) * 4;
            Frame last = prearm_refresh_frame_.load(std::memory_order_relaxed);
            if ((last < 0 || std::llabs(pos.frame - last) >= every)
                && prearm_refresh_frame_.compare_exchange_strong(last, pos.frame)) {
                prearmed_jumps_->prepare_all_targets_async(
                    std::atomic_load(&session_), source_manager_.get(),
                    prearm_revision_.load(std::memory_order_relaxed));
            }
        }
    }
}

std::string EngineImpl::poll_event() {
    return event_queue_->pop();
}

std::string EngineImpl::get_snapshot() const {
    return build_snapshot(/*include_sources=*/true);
}

// The meter thread reads the engine ~30 times a second while playing. All it
// needs is the meters, the transport/device state and the cache counters that
// feed the starvation log below; the per-source part (preparation state and
// diagnostics of EVERY source, file paths included) is what makes a full
// snapshot cost more the bigger the session, and it took the same locks as the
// preparation workers. See docs: project-engine-snapshot-cost.
int EngineImpl::read_track_spectrum(float* out, int capacity) {
    if (!out || capacity <= 0 || !mixer_)
        return 0;
    std::lock_guard<std::mutex> lock(spectrum_mtx_);
    if (!spectrum_)
        spectrum_ = std::make_unique<SpectrumAnalyzer>();
    const auto now = std::chrono::steady_clock::now();
    const double elapsed = spectrum_has_read_
        ? std::chrono::duration<double>(now - spectrum_last_read_).count() : 0.0;
    spectrum_last_read_ = now;
    spectrum_has_read_ = true;
    const double rate = clock_ ? static_cast<double>(clock_->sample_rate()) : 48000.0;
    return static_cast<int>(spectrum_->analyze(mixer_->analyzer_tap(), rate, elapsed, out,
                                               static_cast<std::size_t>(capacity)));
}

void EngineImpl::get_audio_clock(LtAudioClock& out) const {
    out = LtAudioClock{};
    AudioClockStampData stamp;
    const bool read = audio_clock_stamp_.read(stamp);
    out.steady_now_ns = std::chrono::duration_cast<std::chrono::nanoseconds>(
        std::chrono::steady_clock::now().time_since_epoch()).count();
    if (!read || stamp.blocks == 0)
        return;
    out.frame              = stamp.frame;
    out.callback_steady_ns = stamp.steady_ns;
    out.host_time_ns       = stamp.host_time_ns;
    out.blocks             = stamp.blocks;
    out.sample_rate        = stamp.sample_rate;
    out.moving             = stamp.moving ? 1 : 0;
    if (device_manager_) {
        // Plain reads, no stream lock: this runs at 20 Hz next to playback.
        const bool fallback = device_manager_->fallback_active();
        const int latency = fallback ? 0 : device_manager_->actual_output_latency_samples();
        out.fallback_active        = fallback ? 1 : 0;
        out.output_latency_samples = latency > 0 ? latency : 0;
        out.latency_reported       = latency > 0 ? 1 : 0;
    }
    out.valid = 1;
}

std::string EngineImpl::get_meter_snapshot() const {
    return build_snapshot(/*include_sources=*/false);
}

std::string EngineImpl::build_snapshot(bool include_sources) const {
    EngineSnapshot snap;

    if (clock_) {
        auto pos = clock_->position();
        // Compensate the snapshot frame so the UI playhead / meters reflect
        // what the listener HEARS, not what was last queued.
        //
        // TransportClock::advance() bumps position_.frame by the WHOLE block
        // at the end of each callback, so pos.frame already points to the end
        // of the most-recently-queued block (~one buffer ahead of real time).
        // On top of that the device adds output_latency_samples of driver/OS
        // queuing before samples reach the speakers. Total lead the UI would
        // otherwise display = buffer_size + output_latency_samples.
        //
        // Subtract both during Playing so the displayed frame == the frame the
        // user is currently hearing.
        Frame compensated = pos.frame;
        const int sr = clock_->sample_rate();
        int dbg_latency = 0;
        int dbg_buffer  = 0;
        if (pos.state == TransportState::Playing && device_manager_ && sr > 0) {
            dbg_latency = device_manager_->actual_output_latency_samples();
            dbg_buffer  = device_manager_->actual_buffer_size();
            // JUCE's getOutputLatencyInSamples() already represents the
            // total samples-to-speaker for the queued audio (e.g. DirectSound
            // returns bufferSize * 1.5, which BAKES IN the buffer-ahead term).
            // Subtracting buffer_size again on top of it would overcompensate
            // by one block, making the UI lag the true audio by ~20-50 ms.
            // Trust the JUCE-reported latency only.
            const Frame lead = static_cast<Frame>(dbg_latency);
            compensated = pos.frame > lead ? pos.frame - lead : 0;
        }
        snap.current_frame   = compensated;
        snap.current_seconds = (sr > 0) ? static_cast<double>(compensated) / sr
                                        : pos.seconds;
        snap.transport_pending_start = clock_->pending_start();

        // [SNAP_FRAME] sync instrumentation — only when LIBRETRACKS_SYNC_DEBUG=1.
        // Rate-limited to ~5/sec to keep stdout sane.
        if (pos.state == TransportState::Playing && sr > 0) {
            static const bool sync_debug = []{
                const char* v = std::getenv("LIBRETRACKS_SYNC_DEBUG");
                return v && v[0] == '1';
            }();
            if (sync_debug) {
                static auto last_log = std::chrono::steady_clock::time_point{};
                auto now = std::chrono::steady_clock::now();
                if (std::chrono::duration_cast<std::chrono::milliseconds>(now - last_log).count() >= 200) {
                    last_log = now;
                    const auto wall_ms = std::chrono::duration_cast<std::chrono::milliseconds>(
                        now.time_since_epoch()).count();
                    const double raw_s = static_cast<double>(pos.frame) / sr;
                    const double comp_s = static_cast<double>(compensated) / sr;
                    const double lead_ms =
                        (static_cast<double>(dbg_latency) / sr) * 1000.0;
                    lt_debug_log("[SNAP_FRAME] wall_ms=%lld raw_frame=%lld comp_frame=%lld "
                                 "raw_s=%.4f comp_s=%.4f buf=%d lat=%d lead_ms=%.2f sr=%d\n",
                                 static_cast<long long>(wall_ms),
                                 static_cast<long long>(pos.frame),
                                 static_cast<long long>(compensated),
                                 raw_s, comp_s, dbg_buffer, dbg_latency, lead_ms, sr);
                }
            }
        }
        snap.playback_state  = [&] {
            switch (pos.state) {
                case TransportState::Playing: return PlaybackState::Playing;
                case TransportState::Paused:  return PlaybackState::Paused;
                default:                      return PlaybackState::Stopped;
            }
        }();
        snap.current_song_id   = pos.song_id;
        snap.current_region_id = pos.region_id;
        snap.current_marker_id = pos.marker_id;
    }

    if (scheduler_) {
        for (const auto& j : scheduler_->jump_list()) {
            if (j.status != JumpStatus::Pending && j.status != JumpStatus::Armed)
                continue;
            PendingJumpInfo info;
            info.jump_id       = j.jump_id;
            info.created_frame = j.created_frame;
            switch (j.status) {
                case JumpStatus::Pending:   info.status = "pending";   break;
                case JumpStatus::Armed:     info.status = "armed";     break;
                case JumpStatus::Cancelled: info.status = "cancelled"; break;
                case JumpStatus::Executed:  info.status = "executed";  break;
                case JumpStatus::Failed:    info.status = "failed";    break;
            }
            snap.pending_jumps.push_back(info);
        }
    }

    snap.device = device_manager_->device_info();
    if (mixer_) {
        // The fallback clock reaches no output: no tone on the wire then.
        snap.device.pilot_tone_active =
            mixer_->pilot_tone().active() && !snap.device.fallback_active;
        snap.device.pilot_tone_error =
            mixer_->pilot_tone().error() == PilotTone::Error::ChannelMissing
                ? "channelMissing" : "";
    }
    snap.device.output_suspended = output_suspended_.load(std::memory_order_relaxed);

    // Surface the last command error through device.last_error so the
    // Rust layer (which already reads that field after every command)
    // can report the real reason instead of the FFI's flat
    // LT_ERR_INVALID_COMMAND. Command errors win over device errors
    // because they describe what *just* happened.
    {
        std::lock_guard<std::mutex> lk(last_command_error_mtx_);
        if (!last_command_error_.empty()) {
            snap.device.last_error = last_command_error_;
        }
    }

    if (mixer_) {
        auto m = mixer_->meters();
        snap.meters.left_peak  = m.left_peak;
        snap.meters.right_peak = m.right_peak;
        snap.meters.left_rms   = m.left_rms;
        snap.meters.right_rms  = m.right_rms;
        snap.track_meters      = mixer_->track_meters();
        snap.region_meters     = mixer_->region_meters();
        snap.cpu.callback_duration_ms = mixer_->callback_duration_ms();
        snap.cpu.callback_duration_max_ms = mixer_->callback_duration_max_ms();
        // Audio-thread load as a % of the per-buffer time budget (Ableton's
        // transport "CPU meter"). Computed in the mixer callback from the real
        // num_frames/sample_rate. Without this the meter was stuck at 0%: the
        // snapshot only carried the raw duration, never the ratio.
        snap.cpu.callback_load_percent = mixer_->callback_load_percent();
        snap.cpu.render_threads_active = mixer_->render_pool_diagnostics().threads;
        snap.cpu.callback_count       = mixer_->callback_count();
        snap.cpu.callback_over_budget_count = mixer_->callback_over_budget_count();
        snap.cpu.callback_deadline_miss_count = mixer_->callback_deadline_miss_count();
        snap.cpu.mixer_rendered_track_count = mixer_->rendered_track_count();
        snap.cpu.mixer_skipped_track_count = mixer_->skipped_track_count();
        snap.cpu.mixer_non_finite_track_blocks = mixer_->non_finite_track_blocks();
        auto tr = TrackRenderer::diagnostics();
        snap.cpu.track_renderer_prepare_count = tr.prepare_count;
        snap.cpu.warp_feed_gap_frames     = tr.stretched_feed_gap_frames;
        snap.cpu.warp_feed_gap_events     = tr.stretched_feed_gap_events;
        snap.cpu.warp_source_frames_fed   = tr.stretched_source_frames_fed;
        snap.cpu.warp_output_frames_made  = tr.stretched_output_frames_made;
        snap.cpu.track_renderer_scratch_resize_count = tr.scratch_resize_count;
        snap.cpu.track_renderer_scratch_resize_in_audio_thread_count =
            tr.scratch_resize_in_audio_thread_count;
        snap.cpu.track_renderer_block_too_large_count = tr.block_too_large_count;
        snap.cpu.track_renderer_scratch_capacity_frames = tr.scratch_capacity_frames;
        auto metro = mixer_->metronome_diagnostics();
        snap.metronome.enabled = metro.enabled;
        snap.metronome.volume = metro.volume;
        snap.metronome.output = metro.output;
        snap.metronome.last_beat_frame = metro.last_beat_frame;
        snap.metronome.next_beat_frame = metro.next_beat_frame;
        snap.metronome.current_bar = metro.current_bar;
        snap.metronome.current_beat = metro.current_beat;
        snap.metronome.route_resolved = metro.route_resolved;
        snap.metronome.rendered_clicks_count = metro.rendered_clicks_count;
        snap.metronome.muted_reason = metro.muted_reason;
        snap.metronome.current_gain = metro.current_gain;
        snap.metronome.target_gain = metro.target_gain;
        snap.metronome.toggle_count = metro.toggle_count;
        auto vg = mixer_->voice_guide_diagnostics();
        snap.voice_guide.enabled = vg.enabled;
        snap.voice_guide.bank_loaded = vg.bank_loaded;
        snap.voice_guide.route_resolved = vg.route_resolved;
        snap.voice_guide.muted_reason = vg.muted_reason;
        snap.voice_guide.announcements_fired = vg.announcements_fired;
        snap.voice_guide.counts_fired = vg.counts_fired;
        snap.voice_guide.current_gain = vg.current_gain;
        auto pad = mixer_->pad_diagnostics();
        snap.pad.enabled = pad.enabled;
        snap.pad.clip_loaded = pad.clip_loaded;
        snap.pad.key = pad.key;
        snap.pad.clip_key = pad.clip_key;
        snap.pad.pad_id = pad.pad_id;
        snap.pad.route_resolved = pad.route_resolved;
        snap.pad.muted_reason = pad.muted_reason;
        snap.pad.current_gain = pad.current_gain;
        const LoopRenderer& loop = mixer_->loop_renderer();
        const LoopDiagnostics loop_diag = loop.diagnostics();
        snap.loops.playing = loop_diag.playing;
        snap.loops.wants_audio = loop.wants_audio();
        snap.loops.current_step = loop_diag.current_step;
        snap.loops.current_bar = loop_diag.current_bar;
        snap.loops.active_voices = loop_diag.active_voices;
        snap.loops.rows_state = loop.rows_state();
        snap.loops.row_count = loop.row_count();
        const OneShotRenderer& one_shots = mixer_->one_shot_renderer();
        snap.loops.one_shot_mask = one_shots.playing_mask();
        // The announcement preview keeps the stream awake the same way.
        snap.loops.one_shot_wants_audio =
            one_shots.wants_audio() || mixer_->cue_preview().wants_audio();
        snap.loops.one_shot_dropped = one_shots.dropped_triggers();
        snap.mixer_scheduled_jump_executed_count =
            mixer_->scheduled_jump_executed_count();
        snap.mixer_song_end_pause_count = mixer_->song_end_pause_count();
        snap.mixer_song_gap_vamp_active = mixer_->song_gap_vamp_active();
    }

    std::vector<SourceDiagnostics> source_diagnostics;
    if (include_sources && source_manager_)
        source_diagnostics = source_manager_->diagnostics();
    if (include_sources && prep_queue_) {
        snap.source_states = prep_queue_->preparation_states();
    }
    if (include_sources && source_manager_) {
        std::unordered_map<Id, SourceDiagnostics> diagnostics_by_id;
        diagnostics_by_id.reserve(source_diagnostics.size());
        for (const auto& d : source_diagnostics)
            diagnostics_by_id[d.source_id] = d;

        for (auto& info : snap.source_states) {
            auto it = diagnostics_by_id.find(info.source_id);
            if (it == diagnostics_by_id.end())
                continue;
            const auto& d = it->second;
            if (d.status == "ready" || d.status == "cache_ready") {
                info.status = d.status;
                info.progress_percent = 100;
                info.error_message.clear();
            } else if (d.status == "failed") {
                info.status = d.status;
                // Keep the queue's reason when the source manager has none:
                // overwriting it with "" is how every failed source reached
                // the error log as "no reason reported by the engine".
                if (!d.error_message.empty())
                    info.error_message = d.error_message;
            }
        }

        std::unordered_set<Id> seen_sources;
        seen_sources.reserve(snap.source_states.size());
        for (const auto& info : snap.source_states)
            seen_sources.insert(info.source_id);

        for (const auto& d : source_diagnostics) {
            if (seen_sources.find(d.source_id) != seen_sources.end())
                continue;
            SourcePreparationInfo info;
            info.source_id = d.source_id;
            info.status = d.status;
            info.error_message = d.error_message;
            if (d.status == "ready" || d.status == "cache_ready")
                info.progress_percent = 100;
            snap.source_states.push_back(std::move(info));
        }
    }
    if (source_manager_) {
        auto cd = source_manager_->cache_diagnostics();
        snap.source_cache.ram_bytes_used = cd.bytes_used;
        snap.source_cache.ram_bytes_capacity = cd.bytes_capacity;
        snap.source_cache.blocks_cached = cd.blocks_cached;
        snap.source_cache.blocks_hit = cd.blocks_hit;
        snap.source_cache.blocks_miss = cd.blocks_miss;
        if (include_sources) {
            std::size_t disk_bytes = 0;
            for (const auto& d : source_diagnostics)
                disk_bytes += d.disk_cache_bytes;
            snap.source_cache.disk_bytes_used = disk_bytes;
        }
        snap.cpu.source_cache_miss_frames =
            static_cast<uint64_t>(source_manager_->total_cache_miss_frames());
    }

    // Release-visible starvation log: whenever the streaming prebuffer fails to
    // keep up and the audio thread plays silence, record it to lt_audio_debug.log
    // (always written, no LIBRETRACKS_AUDIO_DIAG gate) so the "silent until it
    // catches up" symptom on slow machines is diagnosable from a shipped build.
    // Throttled to once per 500ms and only when the count grew this window.
    {
        static std::chrono::steady_clock::time_point s_last_starve_log;
        static uint64_t s_prev_miss_frames = 0;
        static uint64_t s_starve_generation = 0;
        const uint64_t miss_now = snap.cpu.source_cache_miss_frames;
        const auto now = std::chrono::steady_clock::now();

        // El contador vive en el SourceManager, y el SourceManager se sustituye
        // (cargar otra sesión, reconfigurar el dispositivo). Esta línea base es
        // `static`, así que sobrevive a esa sustitución: cuando el contador
        // vuelve a cero, `miss_now > s_prev_miss_frames` es falso y no se
        // registra nada hasta superar el total viejo — y el «N total» que sí se
        // imprime parece acumulativo sin serlo.
        //
        // Eso es exactamente lo que enseña el log del usuario afectado: totales
        // que bajan sin ninguna marca que lo explique. Un total que cambia de
        // fuente tiene que decirlo.
        if (miss_now < s_prev_miss_frames) {
            ++s_starve_generation;
            lt_debug_log("[LT_STARVATION] contador reiniciado (generacion %llu): "
                         "el total anterior era %llu y la fuente ha cambiado "
                         "(sesion nueva o dispositivo reconfigurado). Los totales "
                         "de aqui en adelante NO continuan a los de arriba.\n",
                         static_cast<unsigned long long>(s_starve_generation),
                         static_cast<unsigned long long>(s_prev_miss_frames));
            s_prev_miss_frames = 0;
        }

        if (miss_now > s_prev_miss_frames &&
            now - s_last_starve_log >= std::chrono::milliseconds(500)) {
            // Delta accumulates across throttled windows: baseline only advances
            // when we actually log, so no silenced frames go unreported.
            const uint64_t delta = miss_now - s_prev_miss_frames;
            const int sr = snap.device.sample_rate > 0 ? snap.device.sample_rate : 48000;
            lt_debug_log(
                "[LT_STARVATION] gen=%llu streaming prebuffer behind: +%llu silenced "
                "frames (~%.0f ms) since last log, %llu total EN ESTA GENERACION. "
                "The audio thread played silence because blocks weren't cached in "
                "time (slow disk/CPU can't keep up).\n",
                static_cast<unsigned long long>(s_starve_generation),
                static_cast<unsigned long long>(delta),
                (static_cast<double>(delta) / sr) * 1000.0,
                static_cast<unsigned long long>(miss_now));
            s_last_starve_log = now;
            s_prev_miss_frames = miss_now;
        }
    }

    // Playback-starvation diagnostics — enabled by LIBRETRACKS_AUDIO_DIAG=1.
    // Pinpoints WHY playing tracks drop out while a new import decodes:
    //   cb_max_ms      — worst audio-callback duration since last dump
    //   over_budget    — callbacks that blew the buffer deadline
    //   read_wait_us   — worst time the audio thread BLOCKED on the cache lock
    //                    (high => the single BlockCache mutex is the cause)
    //   fill_hold_us   — worst time a worker HELD the cache lock
    //   fill_q         — pending block-fill requests (high => fill thread can't
    //                    keep up with the playhead)
    //   miss/hit       — cache reads served as silence vs. from cache
    //   playing        — whether the io_throttle thinks we're playing
    if (env_flag_enabled("LIBRETRACKS_AUDIO_DIAG") && source_manager_ && mixer_) {
        static std::chrono::steady_clock::time_point s_last_diag;
        const auto now = std::chrono::steady_clock::now();
        if (now - s_last_diag >= std::chrono::milliseconds(500)) {
            s_last_diag = now;
            const auto ls = source_manager_->take_block_cache_lock_stats();
            const auto cd = source_manager_->cache_diagnostics();
            // Process-wide hard+soft page-fault delta. If this jumps in the same
            // window cbwork spikes, the audio thread is stalling on page faults
            // (memory pressure from import's large decode buffers + RF64 cache
            // writes), not on locks or render cost.
            unsigned long long pf_delta = 0;
            unsigned long long ws_mb = 0;
#if defined(_WIN32)
            {
                PROCESS_MEMORY_COUNTERS pmc{};
                static unsigned long s_prev_pf = 0;
                if (GetProcessMemoryInfo(GetCurrentProcess(), &pmc, sizeof(pmc))) {
                    pf_delta = pmc.PageFaultCount - s_prev_pf;
                    s_prev_pf = pmc.PageFaultCount;
                    ws_mb = pmc.WorkingSetSize / (1024 * 1024);
                }
            }
#endif
            static size_t s_prev_miss = 0, s_prev_hit = 0;
            static unsigned long long s_prev_over = 0;
            const size_t miss_delta = cd.blocks_miss - s_prev_miss;
            const size_t hit_delta  = cd.blocks_hit - s_prev_hit;
            const unsigned long long over_now =
                static_cast<unsigned long long>(mixer_->callback_over_budget_count());
            const unsigned long long over_delta = over_now - s_prev_over;
            s_prev_miss = cd.blocks_miss;
            s_prev_hit  = cd.blocks_hit;
            s_prev_over = over_now;

            // Render-path breakdown: which clip paths ran this window, and the
            // two allocation-in-audio-thread hazards. If 'stretched' dominates,
            // Bungee is the cost; if 'resize_at' or 'too_big' are nonzero, the
            // scratch buffer is being (re)allocated on the audio thread.
            const auto tr = TrackRenderer::diagnostics();
            static std::uint64_t s_dir = 0, s_vari = 0, s_str = 0,
                                 s_resize_at = 0, s_too_big = 0, s_miss_voice = 0;
            const std::uint64_t dir_d   = tr.path_direct_count - s_dir;
            const std::uint64_t vari_d  = tr.path_varispeed_count - s_vari;
            const std::uint64_t str_d   = tr.path_stretched_count - s_str;
            const std::uint64_t resize_d = tr.scratch_resize_in_audio_thread_count - s_resize_at;
            const std::uint64_t toobig_d = tr.block_too_large_count - s_too_big;
            const std::uint64_t missv_d  = tr.pitch_missing_stream_silence_count - s_miss_voice;
            s_dir = tr.path_direct_count; s_vari = tr.path_varispeed_count;
            s_str = tr.path_stretched_count;
            s_resize_at = tr.scratch_resize_in_audio_thread_count;
            s_too_big = tr.block_too_large_count;
            s_miss_voice = tr.pitch_missing_stream_silence_count;

            // Use lt_debug_log (not the file-local debug_log) so this fires on
            // LIBRETRACKS_AUDIO_DIAG alone — the local debug_log additionally
            // gates on LIBRETRACKS_AUDIO_DEBUG and would swallow these lines.
            const double cb_gap_ms = device_manager_
                ? device_manager_->take_callback_gap_max_ms() : 0.0;
            const double cb_work_ms = device_manager_
                ? device_manager_->take_callback_work_max_ms() : 0.0;
            const auto ph = mixer_->take_phase_max_us();
            // Disk side of the same window. `hit=0 miss=N` says the audio
            // thread got nothing; these say whether the fill workers were
            // reading at all, how much that cost, and whether the audio thread
            // was re-asking for work already in flight (req >> enq).
            const auto io = source_manager_->take_fill_io_stats();
            // Absolute totals for this mixer lifetime: no process-static delta
            // baseline that can underflow when a session/device replaces it.
            const auto pool = mixer_->render_pool_diagnostics();
            lt_debug_log(
                "[LT_AUDIO_DIAG] render_pool[threads=%d parallel_total=%llu serial_total=%llu "
                "timed_total=%llu dispatch_ns_total=%llu wait_ns_total=%llu parallel_ns_total=%llu] "
                "render_deadline_miss_total=%llu (current mixer)\n",
                pool.threads,
                static_cast<unsigned long long>(pool.blocks_run),
                static_cast<unsigned long long>(pool.blocks_serial),
                static_cast<unsigned long long>(pool.timed_blocks),
                static_cast<unsigned long long>(pool.dispatch_ns),
                static_cast<unsigned long long>(pool.trailing_wait_ns),
                static_cast<unsigned long long>(pool.parallel_ns),
                static_cast<unsigned long long>(mixer_->callback_deadline_miss_count()));
            lt_debug_log(
                "[LT_AUDIO_DIAG] cb_max_ms=%.2f cbgap_ms=%.2f cbwork_ms=%.2f "
                "phase_us[load=%llu sched=%llu tracks=%llu post=%llu] sched_lock_us=%llu "
                "pf+=%llu ws=%lluMB "
                "over_budget+=%llu "
                "read_wait_us=%llu (n=%llu) fill_hold_us=%llu fill_q=%zu "
                "evict+=%llu miss+=%zu hit+=%zu playing=%d | path[dir+=%llu "
                "vari+=%llu str+=%llu] resize_at+=%llu too_big+=%llu "
                "miss_voice+=%llu scratch_cap=%llu | "
                "io[open+=%llu(fail=%llu,max=%lluus) read+=%llu(fail=%llu,max=%lluus) "
                "frames+=%llu readers=%u req+=%llu enq+=%llu q[u=%zu n=%zu]]\n",
                mixer_->take_callback_duration_max_ms(),
                cb_gap_ms, cb_work_ms,
                static_cast<unsigned long long>(ph.load),
                static_cast<unsigned long long>(ph.sched),
                static_cast<unsigned long long>(ph.tracks),
                static_cast<unsigned long long>(ph.post),
                static_cast<unsigned long long>(take_checkdue_lock_wait_max_us()),
                pf_delta, ws_mb,
                over_delta,
                static_cast<unsigned long long>(ls.read_wait_max_us),
                static_cast<unsigned long long>(ls.read_wait_count),
                static_cast<unsigned long long>(ls.fill_hold_max_us),
                source_manager_->fill_queue_depth(),
                static_cast<unsigned long long>(ls.evict_count),
                miss_delta, hit_delta,
                playback_active() ? 1 : 0,
                static_cast<unsigned long long>(dir_d),
                static_cast<unsigned long long>(vari_d),
                static_cast<unsigned long long>(str_d),
                static_cast<unsigned long long>(resize_d),
                static_cast<unsigned long long>(toobig_d),
                static_cast<unsigned long long>(missv_d),
                static_cast<unsigned long long>(tr.scratch_capacity_frames),
                static_cast<unsigned long long>(io.open_count),
                static_cast<unsigned long long>(io.open_failures),
                static_cast<unsigned long long>(io.open_max_us),
                static_cast<unsigned long long>(io.read_count),
                static_cast<unsigned long long>(io.read_failures),
                static_cast<unsigned long long>(io.read_max_us),
                static_cast<unsigned long long>(io.frames_read),
                io.active_readers,
                static_cast<unsigned long long>(io.requests),
                static_cast<unsigned long long>(io.enqueued),
                io.queue_urgent,
                io.queue_normal);
        }
    }
    // RubberBand / PitchCache diagnostics removed (Bungee-only pipeline; the
    // PitchSnapshot fields are no longer populated and snapshot.cpp no longer
    // emits a "pitch" object). The mixer scheduled-jump signal is drained by
    // service_control_thread_tasks above; the prearmed-jump fast path keeps
    // Bungee voices in sync after any seek.

    // Bungee voice-manager diagnostics log — enabled by LIBRETRACKS_AUDIO_DEBUG=1.
    if (env_flag_enabled("LIBRETRACKS_AUDIO_DEBUG") && bungee_voices_) {
        static std::chrono::steady_clock::time_point s_last_log;
        const auto now = std::chrono::steady_clock::now();
        if (now - s_last_log >= std::chrono::seconds(1)) {
            s_last_log = now;
            const auto bd = bungee_voices_->diagnostics();
            debug_log("[LT_PITCH_DEBUG] bungee available=%s active_voices=%d "
                "built=%llu rebuilds_session=%llu rebuilds_seek=%llu "
                "lookups_hit=%llu lookups_miss=%llu\n",
                bungee_voices_->is_available() ? "true" : "false",
                bd.active_voice_count,
                static_cast<unsigned long long>(bd.voices_built_total),
                static_cast<unsigned long long>(bd.rebuilds_for_session),
                static_cast<unsigned long long>(bd.rebuilds_for_seek),
                static_cast<unsigned long long>(bd.voice_lookups_hit),
                static_cast<unsigned long long>(bd.voice_lookups_miss));
        }
    }

    // Voice-guide diagnostics — surfaces why the guide is (or isn't) audible:
    // bank loaded, resolved route, mute reason, and the running announce/count
    // fire counts. Gated on AUDIO_DIAG (on by default on Android).
    if (env_flag_enabled("LIBRETRACKS_AUDIO_DIAG") && mixer_) {
        static std::chrono::steady_clock::time_point s_last_vg_log;
        const auto now = std::chrono::steady_clock::now();
        if (now - s_last_vg_log >= std::chrono::seconds(1)) {
            s_last_vg_log = now;
            const auto vg = mixer_->voice_guide_diagnostics();
            // lt_debug_log (not the gated debug_log) so it honours AUDIO_DIAG.
            lt_debug_log("[LT_VOICE_GUIDE] enabled=%s bank_loaded=%s route=%s "
                "muted_reason=\"%s\" announce=%llu counts=%llu gain=%.3f\n",
                vg.enabled ? "true" : "false",
                vg.bank_loaded ? "true" : "false",
                vg.route_resolved.c_str(),
                vg.muted_reason.c_str(),
                static_cast<unsigned long long>(vg.announcements_fired),
                static_cast<unsigned long long>(vg.counts_fired),
                vg.current_gain);
        }
    }

    // Phase 8: prearmed-jump diagnostics. Cheap (mutex-protected reads).
    if (prearmed_jumps_) {
        const auto pd = prearmed_jumps_->diagnostics();
        snap.prearmed_jumps.ready_count          = pd.ready_count;
        snap.prearmed_jumps.prepared_total       = pd.prepared_total;
        snap.prearmed_jumps.prepare_failed_total = pd.prepare_failed_total;
        snap.prearmed_jumps.take_hit_total       = pd.take_hit_total;
        snap.prearmed_jumps.take_miss_total      = pd.take_miss_total;
        snap.prearmed_jumps.stale_discard_total  = pd.stale_discard_total;
        snap.prearmed_jumps.eviction_total       = pd.eviction_total;
        snap.prearmed_jumps.max_prepared_targets = pd.max_prepared_targets;
        snap.prearmed_jumps.worker_busy = pd.worker_busy;
        snap.prearmed_jumps.latest_posted_revision = pd.latest_posted_revision;
        snap.prearmed_jumps.last_completed_revision = pd.last_completed_revision;
        snap.prearmed_jumps.posted_count = pd.posted_count;
        snap.prearmed_jumps.completed_count = pd.completed_count;
        snap.prearmed_jumps.active_target_total = pd.active_target_total;
        snap.prearmed_jumps.active_target_completed = pd.active_target_completed;
    }

    return snapshot_to_json(snap);
}

void EngineImpl::resample_sources_for_new_sample_rate() {
    // When the audio device's sample rate changes (user switches device or
    // explicitly sets a different rate), sources already decoded at the OLD
    // rate would play back at the wrong speed: they'd be consumed at the
    // new device rate while having been resampled to the old rate at
    // decode time. Symptom users see: "audio is slow / fast / desync".
    //
    // The fix is to re-decode every source at the new rate. We re-trigger
    // the existing prep_queue with the new sample rate so the worker pool
    // does the work off the command thread — the UI keeps responding.
    // Pitched / unpitched playback resumes at correct speed once decoding
    // finishes (sub-second per source on typical hardware).
    //
    // Bungee and the prearmed-jumps manager also need re-preparing because
    // their voice dimensions are tied to sample rate.
    if (!clock_) return;
    const int new_sr = clock_->sample_rate();
    if (new_sr <= 0) return;

    debug_log("[LT_PITCH_DEBUG] resample_sources_for_new_sample_rate sr=%d session=%d\n",
        new_sr, session_ ? 1 : 0);

    // ALWAYS re-prepare Bungee + prearmed-jumps with the new dimensions,
    // even when no session is loaded yet. The Tauri startup flow runs:
    //   engine init (opens default device at SR_A)
    //   → apply_settings → SetOutputDevice (negotiates SR_B != SR_A)
    //   → user loads project later
    // Bungee was first prepared at SR_A in engine init. Without this
    // re-prepare it stays at SR_A while the device is at SR_B and the
    // audio thread feeds it samples that drift in time → desync.
    if (bungee_voices_ && device_manager_) {
        const int bs = device_manager_->actual_buffer_size() > 0
        ? device_manager_->actual_buffer_size() : 1024;
    bungee_voices_->prepare(new_sr, /*channels=*/2, bs * 4);
    bungee_voices_->clear(); // voices were built for old dims
    if (prearmed_jumps_) {
            prearmed_jumps_->clear();
            prearmed_jumps_->prepare(new_sr, /*channels=*/2, bs * 4);
            prearm_revision_.fetch_add(1, std::memory_order_relaxed);
        }
    }

    // Re-decode the voice-guide bank at the new rate too. Its clips are decoded
    // to a fixed sample rate; after a device SR change the spoken count/section
    // would otherwise drift against the beat grid (clips at 44.1k, render at
    // 48k). Done before the early-returns below so it always runs on an SR change.
    reload_voice_guide_bank_for_new_sample_rate();
    reload_pad_clip_for_new_sample_rate();
    // Muestras de loops y one shots: se re-decodifican desde sus rutas.
    if (mixer_ && new_sr > 0) (void)mixer_->sample_bank().reload_for_sample_rate(new_sr);

    if (!source_manager_) return;

    // ALWAYS rebuild the prep queue at the new rate — even when no session is
    // loaded yet. The Tauri startup flow is:
    //   initialize()          → opens the OS-default device at SR_A
    //   apply_settings        → SetOutputDevice(saved device) negotiates SR_B
    //   user loads the song   → UpsertSongTracks / LoadSession enqueue sources
    // The SR change (SR_A → SR_B) fires THIS function during apply_settings,
    // BEFORE any session exists. If we returned early here (the old behaviour),
    // prep_queue_ kept SR_A's rate, so when the user later loaded a project the
    // sources were decoded/resampled to SR_A while the clock + hardware ran at
    // SR_B → uniformly slowed-down / low-pitched playback (44100 content drained
    // at 48000, or vice-versa). The queue is empty when there's no session, so
    // rebuilding it is free; rebuilding it is what was missing.
    if (prep_queue_) {
        prep_queue_->cancel_all();
        prep_queue_.reset();
    }
    prep_queue_ = std::make_unique<SourcePreparationQueue>(
        source_manager_.get(),
        worker_pool_.get(),
        [this](EngineEvent ev){ push_event(std::move(ev)); },
        new_sr);

    // Drop ALL decoded samples + PCM blocks now — they're at the OLD rate.
    // Done unconditionally (even with no session) so a later session can't
    // inherit stale blocks: block_cache_ is keyed by source_id+block_index,
    // not by sample rate, so a leftover block from a previous rate would be
    // served as a cache hit and play back at the wrong speed. clear() is a
    // no-op when nothing is cached.
    source_manager_->clear();

    // The source re-decode step is only meaningful when a session exists.
    if (!session_) return;

    // Re-register sources from the live session and enqueue all of them
    // for decode at the new rate.
    for (const auto& src : session_->sources) {
        source_manager_->register_source(src.id, src.file_path);
    }
    prep_queue_->enqueue_session(session_->sources, clock_->position().frame);
}

void EngineImpl::reload_voice_guide_bank_for_new_sample_rate() {
    // No bank was ever loaded → nothing to re-decode.
    if (voice_guide_voices_dir_.empty() || voice_guide_lang_.empty() || !mixer_)
        return;
    const int rate = clock_ && clock_->sample_rate() > 0 ? clock_->sample_rate() : 48000;
    // Decode happens on the command thread (this is the dispatch thread, not the
    // audio thread); the mixer swaps the bank in via an atomic shared_ptr.
    auto bank = load_voice_guide_bank(voice_guide_voices_dir_, voice_guide_lang_, rate,
                                      voice_guide_custom_cues_);
    mixer_->set_voice_guide_clip_bank(std::move(bank));
}

void EngineImpl::reload_pad_clip_for_new_sample_rate() {
    // Nothing to do: the pad clip is kept at its file's own rate and the
    // renderer converts to whatever rate the device runs at, so a device SR
    // change no longer needs a multi-second re-decode.
}

bool EngineImpl::load_pad_clip_now(const std::string& pads_dir,
                                   const std::string& pad_id,
                                   int key,
                                   int sample_rate) {
    if (!mixer_) return false;
    const int rate = sample_rate > 0
        ? sample_rate
        : (clock_ && clock_->sample_rate() > 0 ? clock_->sample_rate() : 48000);
    const int clamped_key = std::clamp(key, 0, 11);
    // One load at a time: two 15-minute decodes in parallel double the RAM peak
    // and the last one to finish, not the last one asked for, would win.
    std::lock_guard<std::mutex> lock(pad_load_mutex_);

    // Already in the renderer from the same file: nothing to do. This is the
    // common "turn the pad back on" case, which used to make the user wait for
    // a full decode before the pad came in.
    const std::string signature = pad_clip_source_signature(pads_dir, pad_id, clamped_key);
    if (!signature.empty() && signature == pad_loaded_signature_ &&
        pad_pads_dir_ == pads_dir &&
        pad_loaded_pad_id_ == pad_id && pad_loaded_key_ == clamped_key) {
        return true;
    }

    // Remember the source params so the active key can be re-decoded on a device
    // SR change (matches the command-path bookkeeping).
    pad_pads_dir_ = pads_dir;
    pad_loaded_pad_id_ = pad_id;
    pad_loaded_key_ = clamped_key;
    // The previous key may still be waiting to be freed: do it before asking
    // for as much memory again.
    mixer_->collect_retired_pad_clips();
    // The slow part. Runs on the CALLER's thread (the Rust side deliberately
    // does NOT hold its engine lock here), so decoding a 15-min MP3 never stalls
    // playback or snapshots. The swap below is realtime-safe.
    auto clip = load_pad_clip(pads_dir, pad_id, clamped_key, rate);
    const bool ok = clip && !clip->empty();
    pad_loaded_signature_ = ok ? signature : std::string();
    mixer_->set_pad_clip(std::move(clip));
    return ok;
}

int EngineImpl::trigger(int kind, int index, int value) noexcept {
    if (!mixer_) return -1;
    bool queued = true;
    bool makes_sound = false;
    switch (static_cast<TriggerKind>(kind)) {
        case TriggerKind::OneShotDown:
            makes_sound = true;
            [[fallthrough]];
        case TriggerKind::OneShotUp:
        case TriggerKind::OneShotStopAll:
            queued = mixer_->one_shot_renderer().push_trigger(static_cast<TriggerKind>(kind), index, value);
            break;
        case TriggerKind::LoopToggle:
            mixer_->loop_renderer().toggle_transport();
            makes_sound = true;
            break;
        case TriggerKind::LoopRow:
            mixer_->loop_renderer().toggle_row(index);
            break;
        case TriggerKind::LoopVariation:
            if (index < 0) mixer_->loop_renderer().set_all_rows(value);
            else mixer_->loop_renderer().set_row(index, -1, value);
            break;
        default:
            return -1;
    }
    if (!queued) return -1;
    // El disparo no despierta el stream por sí mismo (no compite con el hilo
    // de comandos): avisa y el host manda SetOutputSuspended{false}.
    return makes_sound && output_suspended_.load(std::memory_order_relaxed) ? 1 : 0;
}

std::string EngineImpl::load_samples_now(const std::string& request_json) {
    SampleLoadRequest request;
    std::string error;
    if (!sample_load_request_from_json(request_json, request, &error)) {
        SampleLoadResult bad;
        bad.error = "invalid request: " + error;
        return sample_load_result_to_json(bad);
    }
    if (!mixer_) {
        SampleLoadResult bad;
        bad.error = "engine not initialized";
        return sample_load_result_to_json(bad);
    }
    const int rate = request.sample_rate > 0
        ? request.sample_rate
        : (clock_ && clock_->sample_rate() > 0 ? clock_->sample_rate() : 48000);
    SampleBank& bank = mixer_->sample_bank();
    if (request.max_bytes > 0) bank.set_max_bytes(request.max_bytes);
    return sample_load_result_to_json(bank.load(request.entries, rate));
}

void EngineImpl::rescale_session_for_new_sample_rate(int old_sr) {
    // Nothing to re-bake without the source JSON or a clock.
    if (current_project_json_.empty() || !clock_ || old_sr <= 0)
        return;
    const int new_sr = clock_->sample_rate();
    if (new_sr <= 0 || new_sr == old_sr)
        return;

    // Wall-clock position of the playhead BEFORE the rate change. clock_ was
    // already retuned to new_sr by the caller, which kept position_.frame in the
    // OLD scale; recover real seconds from the old frame + old rate.
    const Frame old_frame = clock_->position().frame;
    const double playhead_seconds =
        static_cast<double>(old_frame) / static_cast<double>(old_sr);

    // Re-parse the timeline at the new rate. Pure JSON + arithmetic (no audio
    // decode), so this is cheap (milliseconds) even for large sessions.
    auto result = session_from_project_json(current_project_json_, new_sr);
    if (result.is_err())
        return;  // keep the existing (mis-scaled) session rather than dropping it
    auto next_session = std::make_shared<Session>(result.take());

    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);

    // Move the playhead to the same wall-clock position in the new frame scale.
    clock_->seek(static_cast<Frame>(std::llround(playhead_seconds * new_sr)));

    if (mixer_) {
        // Rebuild control slots for the freshly-parsed session; preserve live
        // slider state (gain/pan/mute/solo) the user may be riding.
        mixer_->set_session(next_session, /*preserve_realtime_state=*/true);
        mixer_->set_bungee_voice_manager(bungee_voices_.get());
    }
    if (bungee_voices_ && bungee_voices_->is_available())
        bungee_voices_->rebuild_for_session(
            *next_session, *source_manager_, clock_->position().frame);
}

std::string EngineImpl::list_devices(bool force_rescan) const {
    json arr = json::array();
    for (const auto& d : device_manager_->list_devices(force_rescan)) {
        arr.push_back({
            {"device_id",   d.id},
            {"device_name", d.name},
            {"backend",     d.backend},
            {"output_channel_count", d.output_channel_count},
            {"output_channel_names", d.output_channel_names},
            // Empty unless this device is the one currently open (enumeration
            // must not pay a createDevice per device) or the backend lies about
            // its rate. Consumers treat empty as "unknown", not as "supports
            // nothing".
            {"supported_sample_rates", d.supported_sample_rates},
            {"sample_rate", 0},
            {"buffer_size", 0},
            {"last_error",  ""},
        });
    }
    // Device and channel names come from third-party drivers. With the default
    // strict handler, one invalid UTF-8 byte makes dump() throw and the whole
    // list is lost; `replace` swaps the bad byte for U+FFFD instead.
    return arr.dump(-1, ' ', false, json::error_handler_t::replace);
}

std::string EngineImpl::get_source_peaks(const std::string& source_id,
                                         int resolution_frames) const {
    json out;
    out["ok"] = false;

    if (!source_manager_) {
        out["error"] = "source manager is not available";
        return out.dump();
    }

    const auto overview = source_manager_->source_peaks(source_id, resolution_frames);
    if (overview.sample_rate <= 0 || overview.duration_frames <= 0
        || overview.min_peaks.empty() || overview.max_peaks.empty()) {
        out["error"] = "source peaks are not ready";
        return out.dump();
    }

    out["ok"] = true;
    out["sample_rate"] = overview.sample_rate;
    out["duration_frames"] = overview.duration_frames;
    out["resolution_frames"] = overview.resolution_frames;
    out["min_peaks"] = overview.min_peaks;
    out["max_peaks"] = overview.max_peaks;
    if (!overview.min_peaks_right.empty() && !overview.max_peaks_right.empty()) {
        out["min_peaks_right"] = overview.min_peaks_right;
        out["max_peaks_right"] = overview.max_peaks_right;
    }
    return out.dump();
}

SourcePeakWindow EngineImpl::get_source_peaks_window(const std::string& source_id,
                                                     Frame start_frame,
                                                     Frame end_frame,
                                                     int bucket_count) const {
    if (!source_manager_)
        return {};
    return source_manager_->source_peaks_window(
        source_id, start_frame, end_frame, bucket_count);
}

std::string EngineImpl::capture_output_samples() const {
    json out;
    out["ok"] = false;
#if LT_ENGINE_ENABLE_E2E_CAPTURE
    if (!mixer_) {
        out["error"] = "mixer is not available";
        return out.dump();
    }

    std::vector<float> interleaved;
    int sample_rate = 0;
    const std::size_t frames =
        mixer_->capture_output_samples(interleaved, sample_rate);

    std::vector<float> left(frames);
    std::vector<float> right(frames);
    for (std::size_t i = 0; i < frames; ++i) {
        left[i] = interleaved[i * 2];
        right[i] = interleaved[i * 2 + 1];
    }

    out["ok"] = true;
    out["sample_rate"] = sample_rate;
    out["frames"] = static_cast<std::uint64_t>(frames);
    out["left"] = std::move(left);
    out["right"] = std::move(right);
#else
    out["error"] = "output capture disabled in this build";
#endif
    return out.dump();
}

// ---------------------------------------------------------------------------
// Command dispatch
// ---------------------------------------------------------------------------
Result<void> EngineImpl::dispatch_command(const EngineCommand& cmd) {
    if (state_ != State::Initialized)
        return Result<void>::err("Engine not initialized");

    // A suspended output stream (CmdSetOutputSuspended) comes back by itself
    // for anything that has to be heard, whoever sends it: the UI, a MIDI
    // pedal with the screen off, an automation cue. The commands that reopen
    // the device start a fresh stream, so they just clear the flag.
    if (output_suspended_.load(std::memory_order_relaxed)) {
        const bool needs_audio =
            std::holds_alternative<CmdPlay>(cmd)
            || (std::holds_alternative<CmdSetPadConfig>(cmd)
                && std::get<CmdSetPadConfig>(cmd).enabled)
            || (std::holds_alternative<CmdSetLoopTransport>(cmd)
                && std::get<CmdSetLoopTransport>(cmd).playing);
        const bool reopens_device =
            std::holds_alternative<CmdSetOutputDevice>(cmd)
            || std::holds_alternative<CmdSetSampleRate>(cmd)
            || std::holds_alternative<CmdSetBufferSize>(cmd)
            || std::holds_alternative<CmdSetLowLatency>(cmd)
            || std::holds_alternative<CmdReopenOutputDevice>(cmd);
        if (needs_audio) {
            auto started = device_manager_->start();
            output_suspended_.store(false, std::memory_order_relaxed);
            if (started.is_ok()) {
                fprintf(stderr, "[LT_AUDIO] output stream resumed for playback\n");
            } else {
                // Playing into a stream that will not start is a silent
                // transport with a moving playhead. A fresh one is the fix.
                fprintf(stderr,
                        "[LT_AUDIO] resume for playback failed (%s); reopening device\n",
                        started.error().c_str());
                report_problem("audio device could not resume: " + started.error());
                (void)dispatch_command(EngineCommand{CmdReopenOutputDevice{}});
            }
        } else if (reopens_device) {
            output_suspended_.store(false, std::memory_order_relaxed);
        }
    }

    return std::visit([this](auto&& c) -> Result<void> {
        using T = std::decay_t<decltype(c)>;

        if constexpr (std::is_same_v<T, CmdLoadSession>) {
            // Parse and validate session.
            int sr = clock_ ? clock_->sample_rate() : 48000;
            auto result = session_from_project_json(c.project_json, sr);
            if (result.is_err())
                return Result<void>::err(result.error());

            // Keep the raw JSON so the timeline can be re-baked at a new SR if
            // the device sample rate changes later (see
            // rescale_session_for_new_sample_rate).
            current_project_json_ = c.project_json;

            auto next_session = std::make_shared<Session>(result.take());
            // Log parsed session for pitch diagnostics.
            {
                int region_count = 0;
                int nonzero_regions = 0;
                for (const auto& song : next_session->songs) {
                    region_count += static_cast<int>(song.regions.size());
                    for (const auto& region : song.regions)
                        if (region.transpose_semitones != 0) ++nonzero_regions;
                }
                int track_count = 0;
                int clip_count = 0;
                for (const auto& song : next_session->songs) {
                    track_count += static_cast<int>(song.tracks.size());
                    for (const auto& track : song.tracks)
                        clip_count += static_cast<int>(track.clips.size());
                }
                debug_log("[LT_PITCH_DEBUG] LoadSession name=\"%s\" songs=%d tracks=%d clips=%d regions=%d nonzero_transpose_regions=%d\n",
                    next_session->name.c_str(),
                    static_cast<int>(next_session->songs.size()),
                    track_count, clip_count,
                    region_count, nonzero_regions);
            }
            std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
            (void)session_generation_.fetch_add(1, std::memory_order_relaxed);

            prep_queue_->enqueue_session(session_->sources,
                                          clock_->position().frame);

            if (mixer_) {
                // preserve_realtime_state=false: LoadSession is the authoritative source
                // of truth for gain/pan/mute/solo — always load from session, never keep
                // stale Mixer atomics. This eliminates the need for sync_live_mix after load.
                mixer_->set_session(next_session, /*preserve_realtime_state=*/false);
                mixer_->set_bungee_voice_manager(bungee_voices_.get());
            }
            // Build Bungee voices for whatever is currently transposed at playhead.
            // Pin the first block of every clip so the first Play does not have
            // to reach the disk for 39 tracks at once. A block read past the OS
            // cache costs 4.4 ms against 0.196 ms resident (measured), and every
            // track wants its head at the same instant — which is the few
            // hundred milliseconds of [LT_STARVATION] logged right after a
            // session loads. One block per clip, so a 39-clip song costs 1.2 MB.
            if (source_manager_) {
                source_manager_->preload_clip_heads(session_clip_heads(*next_session));
            }
            // Source data may not be decoded yet — voices for unloaded sources are
            // skipped and rebuilt later when sources become ready.
            if (bungee_voices_ && bungee_voices_->is_available())
                bungee_voices_->rebuild_for_session(
                    *next_session, *source_manager_, clock_->position().frame);
            // Prearm marker / region / song targets on session load. Bumps
            // prearm_revision_ so any previous prepared sets are discarded.
            // Phase 2: posts to PrearmedJumpManager's worker thread so we
            // don't block LoadSession on ~80ms × markers × tracks of warm.
            if (prearmed_jumps_) {
                const auto rev = prearm_revision_.fetch_add(1,
                    std::memory_order_relaxed) + 1;
                if (jump_debug_enabled()) {
                    debug_log(
                        "[LT_JUMP_DEBUG][prearm] request_all reason=load_session revision=%llu\n",
                        static_cast<unsigned long long>(rev));
                }
                prearmed_jumps_->prepare_all_targets_async(
                    next_session, source_manager_.get(), rev);
            }

            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdPlay>) {
            // Bungee is the sole pitch backend; voices for already-loaded
            // clips were built at LoadSession / SeekAbsolute time, so Play
            // is now a pure clock advance with no pitch-priming work.
            const auto pos = clock_->position();
            // Play is how the vamp between songs hands over to the next song.
            if (mixer_) mixer_->end_song_gap_vamp();
            clock_->play();
            // Tell the background decode/cache-write paths to back off the disk
            // so they don't starve the live block-fill stream (see io_throttle.h).
            set_playback_active(true);
            push_event(EvPlaybackStarted{ clock_->position().frame });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdPause>) {
            clock_->pause();
            set_playback_active(false);
            // Build the voices Play will need now, in the background, so Play
            // only has to start the clock (see the no-op seek in CmdSeekAbsolute).
            if (bungee_voices_ && bungee_voices_->is_available() && session_
                && source_manager_)
                bungee_voices_->prepare_standby_async(
                    clock_->position().frame, *session_, *source_manager_, pin_standby_tag());
            push_event(EvPlaybackPaused{ clock_->position().frame });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdStop>) {
            Frame f = clock_->position().frame;
            clock_->stop();
            set_playback_active(false);
            // Rebuild the voices in the background so the next play emits
            // audio aligned with the clock instead of a blip from the buffers
            // left over by the pre-stop render; the mixer is silent while
            // stopped, so nothing hears them until then. The app pauses with Stop and resumes with SeekAbsolute(where it
            // paused) + Play, so build the standby for THAT frame, where the
            // stopped seek below can pick it up instead of rebuilding.
            if (bungee_voices_ && bungee_voices_->is_available() && session_) {
                bungee_voices_->prepare_standby_async(
                    f, *session_, *source_manager_, pin_standby_tag());
            }
            push_event(EvPlaybackStopped{ f });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSeekAbsolute>) {
            const auto pos = clock_->position();
            Frame from = pos.frame;

            // No-op seek short-circuit. The Rust play path unconditionally
            // sends SeekAbsolute(current_position) before Play (see
            // audio_engine.rs::play). When the target frame equals where the
            // clock already is while stopped/paused, use it as the guarded
            // first-play preparation point: fill the near-future disk cache and
            // publish any transposed voices before the clock is allowed to run.
            // Play sends the position as seconds, and seconds -> frame can
            // round one frame off the paused clock. A frame is inaudible, and
            // treating it as a real seek would throw away the standby voices.
            const bool same_spot = c.frame == from
                || (pos.state != TransportState::Playing && std::llabs(c.frame - from) <= 1);
            if (same_spot) {
                if (pos.state != TransportState::Playing && source_manager_ && session_) {
                    const int sr = clock_ ? clock_->sample_rate() : 48000;
                    wait_playback_audio_window_ready(
                        *source_manager_, *session_, c.frame,
                        playback_prepare_window_frames(sr));
                    // Read-ahead past the gate, issued only AFTER the short
                    // blocking wait so it never delays the first sample.
                    request_playback_audio_window(
                        *source_manager_, *session_, c.frame,
                        playback_prefetch_window_frames(sr));
                    // Voices already built for this very frame while stopped
                    // (standby, see CmdPause) are still untouched: nothing
                    // renders them until Play. Rebuilding them here is what
                    // made Play wait.
                    if (bungee_voices_ && bungee_voices_->is_available()
                        && !bungee_voices_->standby_ready(from, standby_tag())) {
                        auto seek_voice_map = bungee_voices_->build_seek_voice_map(
                            from, *session_, *source_manager_);
                        if (seek_voice_map) {
                            bungee_voices_->publish_prepared_voice_map_realtime(
                                std::move(seek_voice_map));
                            bungee_voices_->mark_standby(from, pin_standby_tag());
                        }
                    }
                }
                push_event(EvSeekExecuted{ from, from });
                return Result<void>::ok();
            }

            const bool preparing_stopped_playback = pos.state != TransportState::Playing;
            const int seek_window = preparing_stopped_playback
                ? playback_prepare_window_frames(clock_ ? clock_->sample_rate() : 48000)
                : std::max(
                    4096,
                    (device_manager_ ? device_manager_->actual_buffer_size() : 1024) * 8);
            // The read-ahead queued for where we WERE is dead the moment we
            // leave. Dropping it before queueing the new window is what keeps a
            // burst of clicks from stacking one 20s-per-track prefetch per
            // click on the fill pool — the state the user sees as the disk
            // pegged and the transport hanging for a second.
            if (source_manager_)
                (void)source_manager_->drop_pending_readahead();
            if (source_manager_ && session_)
                request_jump_target_audio(*source_manager_, *session_, c.frame, seek_window);
            // Build BOTH voice maps (pitch + warp) before the clock seek so
            // we can publish them atomically right after. Building warp
            // takes ~100ms per voice for the stretcher prefeed; if we did
            // it after publishing pitch, the audio thread would render
            // several blocks with new pitch voices but stale warp voices,
            // producing a brief desync ("pitched track lags warp track").
            // Timing breakdown for "the jump is not instant". The transport does
            // not move until everything below has finished, so whatever
            // dominates here IS the latency the user feels between the click
            // and the audio moving. Gated on the jump-debug flag.
            const auto seek_t0 = std::chrono::steady_clock::now();
            // Resuming after a pause: the voices built at Stop for the paused
            // frame are still unheard. The app sends its own idea of that
            // frame, which can trail the engine's by an audio block or two, so
            // land on the standby frame when it is that close: a few ms of
            // song nobody hears beat rebuilding every pitched voice before
            // Play.
            Frame seek_frame = c.frame;
            bool use_standby = false;
            if (preparing_stopped_playback && bungee_voices_ && bungee_voices_->is_available()) {
                const auto standby = bungee_voices_->standby_frame(standby_tag());
                const Frame close_enough = static_cast<Frame>(
                    (device_manager_ ? device_manager_->actual_buffer_size() : 1024) * 4);
                if (standby && std::llabs(*standby - c.frame) <= close_enough) {
                    seek_frame = *standby;
                    use_standby = true;
                }
            }
            std::shared_ptr<const PreparedVoiceMap> seek_voice_map;
            if (!use_standby && bungee_voices_ && bungee_voices_->is_available()
                && session_ && source_manager_) {
                seek_voice_map = bungee_voices_->build_seek_voice_map(
                    c.frame, *session_, *source_manager_);
            }
            const auto seek_t_voices = std::chrono::steady_clock::now();
            if (source_manager_ && session_) {
                if (preparing_stopped_playback) {
                    wait_playback_audio_window_ready(
                        *source_manager_, *session_, c.frame, seek_window);
                    // Wider read-ahead, after the gate so it costs no latency.
                    request_playback_audio_window(
                        *source_manager_, *session_, c.frame,
                        playback_prefetch_window_frames(
                            clock_ ? clock_->sample_rate() : 48000));
                } else {
                    wait_jump_target_audio_ready(
                        *source_manager_, *session_, c.frame, seek_window);
                    // Widen the read-ahead exactly as the stopped branch does.
                    // Without this a jump taken WHILE PLAYING only ever asked
                    // for `seek_window` — max(4096, buffer * 8), about 93 ms at
                    // a 512-frame buffer — so playback landed, ran through that
                    // sliver and then starved while the streaming worker caught
                    // up from a cold position. Measured on a real session:
                    // bursts of 35, 93 and 221 ms of silenced frames logged as
                    // [LT_STARVATION] within seconds of each jump.
                    //
                    // That silence is what "the jump is not instant" actually
                    // was. The transport moves in about 10 ms (see the
                    // seek_breakdown line above); the audio simply was not in
                    // RAM yet. Requesting only queues blocks for the fill pool,
                    // so this costs the jump nothing.
                    request_playback_audio_window(
                        *source_manager_, *session_, c.frame,
                        playback_prefetch_window_frames(
                            clock_ ? clock_->sample_rate() : 48000));
                }
            }
            const auto seek_t_wait = std::chrono::steady_clock::now();
            if (jump_debug_enabled()) {
                const auto ms = [](auto a, auto b) {
                    return std::chrono::duration_cast<std::chrono::microseconds>(b - a).count()
                           / 1000.0;
                };
                debug_log(
                    "[LT_JUMP_DEBUG][native-command] seek_breakdown frame=%lld playing=%d build_voices_ms=%.2f wait_audio_ms=%.2f total_ms=%.2f\n",
                    static_cast<long long>(c.frame),
                    preparing_stopped_playback ? 0 : 1,
                    ms(seek_t0, seek_t_voices),
                    ms(seek_t_voices, seek_t_wait),
                    ms(seek_t0, seek_t_wait));
            }
            clock_->seek(seek_frame);
            if (bungee_voices_ && seek_voice_map) {
                bungee_voices_->publish_prepared_voice_map_realtime(std::move(seek_voice_map));
                if (preparing_stopped_playback)
                    bungee_voices_->mark_standby(c.frame, pin_standby_tag());
            }
            (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
            if (mixer_) mixer_->trigger_crossfade();
            push_event(EvSeekExecuted{ from, seek_frame });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSeekRelative>) {
            Frame from = clock_->position().frame;
            Frame to   = from + c.delta_frames;
            const int seek_window = std::max(
                4096,
                (device_manager_ ? device_manager_->actual_buffer_size() : 1024) * 8);
            // Same reason as CmdSeekAbsolute: the previous position's
            // read-ahead is now dead weight in front of the window this
            // command is about to block on.
            if (source_manager_)
                (void)source_manager_->drop_pending_readahead();
            if (source_manager_ && session_)
                request_jump_target_audio(*source_manager_, *session_, to, seek_window);
            // Build pitch + warp maps before the clock seek so they publish
            // atomically (see CmdSeek comment above for the desync this
            // avoids).
            std::shared_ptr<const PreparedVoiceMap> seek_voice_map;
            if (bungee_voices_ && bungee_voices_->is_available() && session_ && source_manager_) {
                seek_voice_map = bungee_voices_->build_seek_voice_map(
                    to, *session_, *source_manager_);
            }
            if (source_manager_ && session_) {
                wait_jump_target_audio_ready(*source_manager_, *session_, to, seek_window);
                // Wide read-ahead, same reason as CmdSeek: the narrow seek
                // window alone leaves playback starving a few blocks later.
                request_playback_audio_window(
                    *source_manager_, *session_, to,
                    playback_prefetch_window_frames(
                        clock_ ? clock_->sample_rate() : 48000));
            }
            clock_->seek(to);
            if (bungee_voices_ && seek_voice_map)
                bungee_voices_->publish_prepared_voice_map_realtime(std::move(seek_voice_map));
            (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
            if (mixer_) mixer_->trigger_crossfade();
            push_event(EvSeekExecuted{ from, to });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdCancelScheduledJump>) {
            auto r = scheduler_->cancel(c.jump_id);
            if (r.is_ok()) push_event(EvJumpCancelled{ c.jump_id });
            return r;
        }
        else if constexpr (std::is_same_v<T, CmdCancelAllScheduledJumps>) {
            scheduler_->cancel_all();
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackGain>) {
            if (mixer_) mixer_->set_track_gain(c.track_id, c.gain);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackPan>) {
            if (mixer_) mixer_->set_track_pan(c.track_id, c.pan);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSongMasterEq>) {
            if (mixer_) mixer_->set_song_master_eq(c.region_id, c.eq);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackEq>) {
            if (mixer_) mixer_->set_track_eq(c.track_id, c.eq, c.smoothing_ms);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackAnalyzer>) {
            if (mixer_) mixer_->set_analyzer_track(c.track_id);
            std::lock_guard<std::mutex> lock(spectrum_mtx_);
            if (spectrum_) spectrum_->reset();
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackMute>) {
            if (mixer_) mixer_->set_track_mute(c.track_id, c.mute);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackSolo>) {
            if (mixer_) mixer_->set_track_solo(c.track_id, c.solo);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetPilotTone>) {
            if (mixer_)
                mixer_->pilot_tone().configure(c.enabled, c.channel, c.frequency_hz, c.level_db);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdStartMasterFade>) {
            if (jump_debug_enabled()) {
                debug_log(
                    "[LT_JUMP_DEBUG][native-command] start_master_fade target=%.6f duration=%.9f\n",
                    static_cast<double>(c.target_gain),
                    c.duration_seconds);
            }
            if (mixer_) mixer_->start_master_fade(c.target_gain, c.duration_seconds, c.from_gain);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackAudioRoute>) {
            update_track_session(session_, mixer_.get(), c.track_id, [route = c.audio_to](Track& track) {
                track.audio_to = route.empty() ? std::string("master") : route;
            });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetMetronomeEnabled>) {
            metronome_config_.enabled = c.enabled;
            if (mixer_) mixer_->set_metronome_enabled(c.enabled);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetMetronomeVolume>) {
            metronome_config_.volume = std::clamp(c.volume, 0.0f, kMaxMetronomeVolume);
            if (mixer_) mixer_->set_metronome_volume(metronome_config_.volume);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetRenderThreads>) {
            // Hebra de control. `start()` para el pool anterior antes de crear
            // el nuevo, así que cambiar esto mientras suena es seguro y no
            // corta el audio: entre bloques, el mixer ejecuta el camino serie.
            render_threads_user_choice_ = c.threads;
            const int recommended = recommended_render_threads_now();
            const int threads = lt_resolve_render_threads(
                recommended, render_threads_user_choice_,
                std::getenv("LIBRETRACKS_RENDER_THREADS"));
            if (mixer_) mixer_->set_render_thread_count(threads);
            render_threads_effective_ = threads;
            debug_log("[LT_THREADS] render pool -> %d hilo(s) "
                      "(peticion=%d recomendado=%d)\n",
                      threads, c.threads, recommended);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetMetronomeOutputRoute>) {
            metronome_config_.output_route = c.route.empty() ? std::string("master") : c.route;
            if (mixer_) mixer_->set_metronome_config(metronome_config_);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetMetronomeConfig>) {
            metronome_config_.enabled = c.enabled;
            metronome_config_.volume = std::clamp(c.volume, 0.0f, kMaxMetronomeVolume);
            metronome_config_.output_route = c.route.empty() ? std::string("master") : c.route;
            metronome_config_.accent_enabled = c.accent_enabled;
            metronome_config_.accent_preset = c.accent_preset;
            metronome_config_.beat_preset = c.beat_preset;
            metronome_config_.accent_pitch = c.accent_pitch;
            metronome_config_.beat_pitch = c.beat_pitch;
            metronome_config_.subdivision = c.subdivision;
            metronome_config_.subdivision_preset = c.subdivision_preset;
            metronome_config_.subdivision_pitch = c.subdivision_pitch;
            metronome_config_.subdivision_gain = c.subdivision_gain;
            metronome_config_.compound_accents = c.compound_accents;
            if (mixer_) mixer_->set_metronome_config(metronome_config_);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetVoiceGuideConfig>) {
            voice_guide_config_.enabled = c.enabled;
            voice_guide_config_.volume = std::clamp(c.volume, 0.0f, kMaxAuxGain);
            voice_guide_config_.output_route = c.route.empty() ? std::string("monitor") : c.route;
            voice_guide_config_.lead_bars = std::clamp(c.lead_bars, 1, 4);
            voice_guide_config_.count_in_enabled = c.count_in_enabled;
            voice_guide_config_.count_style = voice_guide_count_style_from_int(c.count_style);
            voice_guide_config_.jumps_only = c.jumps_only;
            if (mixer_) mixer_->set_voice_guide_config(voice_guide_config_);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdLoadVoiceGuideBank>) {
            // Decode happens here on the command thread (never the audio thread).
            const int rate = clock_ && clock_->sample_rate() > 0
                ? clock_->sample_rate()
                : 48000;
            // Remember the source params so the bank can be re-decoded at the
            // new rate when the device sample rate changes (e.g. switching to
            // an ASIO device running at a different SR). Without this the clips
            // stay decoded at the old rate and the spoken count/section drift
            // out of sync with the beat grid.
            voice_guide_voices_dir_ = c.voices_dir;
            voice_guide_lang_ = c.lang;
            voice_guide_custom_cues_ = c.custom_cues;
            auto bank = load_voice_guide_bank(c.voices_dir, c.lang, rate, c.custom_cues);
            if (mixer_) mixer_->set_voice_guide_clip_bank(std::move(bank));
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdPreviewVoiceCue>) {
            if (!mixer_) return Result<void>::ok();
            const int rate = clock_ && clock_->sample_rate() > 0 ? clock_->sample_rate() : 48000;
            auto clip = load_voice_guide_clip(c.path, rate);
            const bool failed = clip.empty() && !c.path.empty();
            mixer_->cue_preview().play(std::move(clip));
            return failed ? Result<void>::err("could not read the announcement")
                          : Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetPadConfig>) {
            pad_config_.enabled = c.enabled;
            pad_config_.volume = std::clamp(c.volume, 0.0f, kMaxAuxGain);
            pad_config_.output_route = c.route.empty() ? std::string("master") : c.route;
            pad_config_.key = std::clamp(c.key, 0, 11);
            pad_config_.pad_id = c.pad_id;
            pad_config_.fade_in_seconds = std::clamp(c.fade_in_seconds, 0.0f, 30.0f);
            pad_config_.fade_out_seconds = std::clamp(c.fade_out_seconds, 0.0f, 30.0f);
            pad_config_.crossfade_seconds = std::clamp(c.crossfade_seconds, 0.0f, 30.0f);
            pad_config_.stop_with_transport = c.stop_with_transport;
            if (mixer_) mixer_->set_pad_config(pad_config_);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetBusOutputs>) {
            if (mixer_) {
                mixer_->set_bus_outputs(device_layout::parse_bus_output(c.master),
                                        device_layout::parse_bus_output(c.monitor));
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetPauseAtSongEnd>) {
            if (mixer_) mixer_->set_pause_at_song_end(c.enabled);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSongGapVamp>) {
            if (mixer_) mixer_->set_song_gap_vamp(c.enabled);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetCrossfadeShort>) {
            if (mixer_) mixer_->set_crossfade_short(c.enabled);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetLoopPattern>) {
            if (mixer_) mixer_->loop_renderer().set_pattern(loop_pattern_data_from_spec(c.pattern));
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetLoopTransport>) {
            if (mixer_) mixer_->loop_renderer().set_transport(c.playing);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetLoopRow>) {
            if (mixer_) {
                mixer_->loop_renderer().set_row(c.row,
                                                c.enabled ? (*c.enabled ? 1 : 0) : -1,
                                                c.variation ? *c.variation : -1);
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetLoopAllRows>) {
            if (mixer_) mixer_->loop_renderer().set_all_rows(c.variation);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetLoopConfig>) {
            if (mixer_) {
                LoopConfig config;
                config.clock_mode = c.clock_mode == "free" ? LoopClockMode::Free : LoopClockMode::FollowSong;
                config.free_bpm = c.free_bpm;
                config.quantize = c.quantize == "beat" ? LoopQuantize::Beat
                                : c.quantize == "immediate" ? LoopQuantize::Immediate
                                : LoopQuantize::Bar;
                config.route = c.route;
                config.gain = c.gain;
                config.follow_transport = c.follow_transport;
                mixer_->loop_renderer().set_config(config);
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetOneShotBank>) {
            if (mixer_) {
                OneShotBankData bank;
                const int count = std::min<int>(kOneShotPads, static_cast<int>(c.pads.size()));
                for (int i = 0; i < count; ++i) {
                    const auto& in = c.pads[static_cast<std::size_t>(i)];
                    auto& out = bank.pads[static_cast<std::size_t>(i)];
                    out.slot = in.slot;
                    out.gain = in.gain;
                    out.mode = in.mode == "gate" ? OneShotMode::Gate : OneShotMode::OneShot;
                    out.quantize = in.quantize == "bar" ? OneShotQuantize::Bar
                                 : in.quantize == "beat" ? OneShotQuantize::Beat
                                 : OneShotQuantize::Off;
                    out.choke_group = in.choke_group;
                }
                mixer_->one_shot_renderer().set_bank(bank);
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetOneShotConfig>) {
            if (mixer_) mixer_->one_shot_renderer().set_config(c.route, c.gain);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetRegionLoops>) {
            if (mixer_) {
                std::vector<RegionLoopData> regions;
                regions.reserve(c.regions.size());
                for (const auto& spec : c.regions) {
                    RegionLoopData data;
                    data.region_id = spec.region_id;
                    data.pattern = loop_pattern_data_from_spec(spec.pattern);
                    data.autostart = spec.autostart;
                    data.initial_row_count = std::min<int>(kLoopMaxRows, static_cast<int>(spec.initial_rows.size()));
                    for (int r = 0; r < data.initial_row_count; ++r) {
                        data.initial_rows[static_cast<std::size_t>(r)].enabled = spec.initial_rows[static_cast<std::size_t>(r)].enabled;
                        data.initial_rows[static_cast<std::size_t>(r)].variation =
                            std::clamp(spec.initial_rows[static_cast<std::size_t>(r)].variation, 0, kLoopVariations - 1);
                    }
                    regions.push_back(std::move(data));
                }
                mixer_->loop_renderer().set_region_loops(std::move(regions));
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdEndSongGapVamp>) {
            if (mixer_) mixer_->end_song_gap_vamp();
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackMeterMode>) {
            // Un atomico que el hilo de audio lee una vez por bloque: sin
            // locks ni reservas de memoria.
            if (mixer_) {
                mixer_->set_track_meter_mode(
                    c.mode == 1 ? TrackMeterMode::PostPan
                    : c.mode == 2 ? TrackMeterMode::PreFader
                    : TrackMeterMode::PostFader);
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdLoadPadClip>) {
            // NOTE: prefer the dedicated FFI (lt_audio_engine_load_pad_clip),
            // which runs off the Rust engine lock. This command path is kept for
            // completeness / tests; it decodes synchronously here.
            load_pad_clip_now(c.pads_dir, c.pad_id, c.key, /*sample_rate=*/0);
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdJumpToMarker>) {
            if (!session_) return Result<void>::err("No session loaded");
            JumpTarget target{ JumpTarget::Kind::Marker, c.marker_id, std::nullopt };
            Id jump_id = "jump-marker-" + c.marker_id;

            // Prearmed-jump fast path: if PrearmedJumpManager has a fully
            // ready voice set for this marker under the current session
            // revision, atomically swap it into BungeeVoiceManager BEFORE
            // scheduling the seek. The audio thread's next block will see
            // the new voices. NOTE: that construction cost is no longer what
            // makes a jump feel slow. Measured after is_warm() started
            // reporting convergence, build_seek_voice_map takes 2.6 ms for one
            // track and 5.7 ms for sixteen — imperceptible. What the user
            // waits for is wait_jump_target_audio_ready below, which blocks the
            // transport for up to LIBRETRACKS_SEEK_SOURCE_WAIT_MS (default 750)
            // until the target's audio is decoded.
            //
            // Fallback: if no prepared set exists (e.g. revision changed,
            // marker added after last LoadSession), fall through to the
            // legacy reactive path — calling rebuild_for_seek synchronously
            // so the jump still works, just slower.
            if (prearmed_jumps_ && bungee_voices_ && bungee_voices_->is_available()) {
                // Resolve marker frame to build the key.
                Frame target_frame = 0;
                Id song_id;
                for (const auto& song : session_->songs) {
                    for (const auto& m : song.markers) {
                        if (m.id == c.marker_id) {
                            target_frame = m.frame;
                            song_id      = song.id;
                        }
                    }
                }
                if (!song_id.empty()) {
                    PrearmTargetKey key;
                    key.kind             = PrearmTargetKind::Marker;
                    key.song_id          = song_id;
                    key.target_id        = c.marker_id;
                    key.timeline_frame   = target_frame;
                    key.sample_rate      = clock_->sample_rate();
                    key.block_size       = (device_manager_
                        ? device_manager_->actual_buffer_size()
                        : 1024) * 4;
                    key.session_revision = prearm_revision_.load(
                        std::memory_order_relaxed);

                    if (auto prepared = prearmed_jumps_->take_ready(key)) {
                        bungee_voices_->swap_in_prepared_voices(
                            prepared->extract_voice_map());
                        // The set only covers clips audible at the target;
                        // enroll the warp clips that start later, or they
                        // play silent when the playhead reaches them.
                        bungee_voices_->enroll_missing_voices_async(
                            target_frame, *session_, *source_manager_);
                        // Set transport to target immediately so the next
                        // audio block reads from the new playhead with the
                        // freshly-published voices.
                        clock_->seek(target_frame);
                        if (mixer_) mixer_->trigger_crossfade();
                        // The prearmed set carries voices, not audio blocks.
                        // Without a wide read-ahead the jump lands instantly and
                        // then starves a few blocks later, which sounds like the
                        // jump itself was late. See the note in CmdSeek.
                        if (source_manager_ && session_)
                            request_playback_audio_window(
                                *source_manager_, *session_, target_frame,
                                playback_prefetch_window_frames(
                                    clock_ ? clock_->sample_rate() : 48000));
                        prearmed_jumps_->prepare_all_targets_async(
                            session_, source_manager_.get(), key.session_revision);
                        push_event(EvJumpScheduled{ jump_id, c.marker_id });
                        return Result<void>::ok();
                    }
                    // Prearm miss. Do NOT clear: an empty voice map makes
                    // voice_for() return null, the stretched path render
                    // nothing, and every warped or transposed track go SILENT
                    // until the rebuild lands — a few hundred milliseconds of
                    // hole at the exact moment the user hit a section.
                    //
                    // Clearing was right when the renderer integrated a cursor:
                    // stale voices would then keep playing the wrong place
                    // forever, and silence was the lesser evil. It is not right
                    // any more. The renderer derives its read position from the
                    // timeline, so a voice left in place re-anchors on the next
                    // block and is reading the correct source within one
                    // pipeline flush. The listener gets a crossfaded moment of
                    // the previous position instead of a gap, which is what
                    // every other DAW does with a jump it could not prepare.
                    //
                    // Clips that have no voice at all (jumping into material
                    // that was never enrolled) are still silent until the
                    // rebuild — unchanged, and the rebuild is what fixes them.
                    bungee_voices_->rebuild_for_seek_async(
                        target_frame, *session_, *source_manager_);
                }
            }

            auto r = scheduler_->schedule_immediate(jump_id, target, *session_, *clock_);
            if (r.is_err()) return Result<void>::err(r.error());
            push_event(EvJumpScheduled{ jump_id, c.marker_id });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdJumpToRegion>) {
            if (!session_) return Result<void>::err("No session loaded");
            JumpTarget target{ JumpTarget::Kind::Region, c.region_id, std::nullopt };
            Id jump_id = "jump-region-" + c.region_id;

            // Prearmed-jump fast path (see CmdJumpToMarker for rationale).
            if (prearmed_jumps_ && bungee_voices_ && bungee_voices_->is_available()) {
                Frame target_frame = 0;
                Id song_id;
                for (const auto& song : session_->songs) {
                    for (const auto& reg : song.regions) {
                        if (reg.id == c.region_id) {
                            target_frame = reg.start_frame;
                            song_id      = song.id;
                        }
                    }
                }
                if (!song_id.empty()) {
                    PrearmTargetKey key;
                    key.kind             = PrearmTargetKind::RegionStart;
                    key.song_id          = song_id;
                    key.target_id        = c.region_id;
                    key.timeline_frame   = target_frame;
                    key.sample_rate      = clock_->sample_rate();
                    key.block_size       = (device_manager_
                        ? device_manager_->actual_buffer_size() : 1024) * 4;
                    key.session_revision = prearm_revision_.load(
                        std::memory_order_relaxed);
                    if (auto prepared = prearmed_jumps_->take_ready(key)) {
                        bungee_voices_->swap_in_prepared_voices(
                            prepared->extract_voice_map());
                        bungee_voices_->enroll_missing_voices_async(
                            target_frame, *session_, *source_manager_);
                        clock_->seek(target_frame);
                        if (mixer_) mixer_->trigger_crossfade();
                        // The prearmed set carries voices, not audio blocks.
                        // Without a wide read-ahead the jump lands instantly and
                        // then starves a few blocks later, which sounds like the
                        // jump itself was late. See the note in CmdSeek.
                        if (source_manager_ && session_)
                            request_playback_audio_window(
                                *source_manager_, *session_, target_frame,
                                playback_prefetch_window_frames(
                                    clock_ ? clock_->sample_rate() : 48000));
                        prearmed_jumps_->prepare_all_targets_async(
                            session_, source_manager_.get(), key.session_revision);
                        push_event(EvJumpScheduled{ jump_id, c.region_id });
                        return Result<void>::ok();
                    }
                    // Prearm miss. Do NOT clear: an empty voice map makes
                    // voice_for() return null, the stretched path render
                    // nothing, and every warped or transposed track go SILENT
                    // until the rebuild lands — a few hundred milliseconds of
                    // hole at the exact moment the user hit a section.
                    //
                    // Clearing was right when the renderer integrated a cursor:
                    // stale voices would then keep playing the wrong place
                    // forever, and silence was the lesser evil. It is not right
                    // any more. The renderer derives its read position from the
                    // timeline, so a voice left in place re-anchors on the next
                    // block and is reading the correct source within one
                    // pipeline flush. The listener gets a crossfaded moment of
                    // the previous position instead of a gap, which is what
                    // every other DAW does with a jump it could not prepare.
                    //
                    // Clips that have no voice at all (jumping into material
                    // that was never enrolled) are still silent until the
                    // rebuild — unchanged, and the rebuild is what fixes them.
                    bungee_voices_->rebuild_for_seek_async(
                        target_frame, *session_, *source_manager_);
                }
            }

            auto r = scheduler_->schedule_immediate(jump_id, target, *session_, *clock_);
            if (r.is_err()) return Result<void>::err(r.error());
            push_event(EvJumpScheduled{ jump_id, c.region_id });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdJumpToSong>) {
            if (!session_) return Result<void>::err("No session loaded");
            JumpTarget target{ JumpTarget::Kind::Song, c.song_id, std::nullopt };
            Id jump_id = "jump-song-" + c.song_id;

            // Prearmed-jump fast path (see CmdJumpToMarker for rationale).
            if (prearmed_jumps_ && bungee_voices_ && bungee_voices_->is_available()) {
                Frame target_frame = 0;
                bool found = false;
                for (const auto& song : session_->songs) {
                    if (song.id == c.song_id) {
                        target_frame = song.start_frame;
                        found = true;
                    }
                }
                if (found) {
                    PrearmTargetKey key;
                    key.kind             = PrearmTargetKind::SongStart;
                    key.song_id          = c.song_id;
                    key.target_id        = c.song_id;
                    key.timeline_frame   = target_frame;
                    key.sample_rate      = clock_->sample_rate();
                    key.block_size       = (device_manager_
                        ? device_manager_->actual_buffer_size() : 1024) * 4;
                    key.session_revision = prearm_revision_.load(
                        std::memory_order_relaxed);
                    if (auto prepared = prearmed_jumps_->take_ready(key)) {
                        bungee_voices_->swap_in_prepared_voices(
                            prepared->extract_voice_map());
                        bungee_voices_->enroll_missing_voices_async(
                            target_frame, *session_, *source_manager_);
                        clock_->seek(target_frame);
                        if (mixer_) mixer_->trigger_crossfade();
                        // The prearmed set carries voices, not audio blocks.
                        // Without a wide read-ahead the jump lands instantly and
                        // then starves a few blocks later, which sounds like the
                        // jump itself was late. See the note in CmdSeek.
                        if (source_manager_ && session_)
                            request_playback_audio_window(
                                *source_manager_, *session_, target_frame,
                                playback_prefetch_window_frames(
                                    clock_ ? clock_->sample_rate() : 48000));
                        prearmed_jumps_->prepare_all_targets_async(
                            session_, source_manager_.get(), key.session_revision);
                        push_event(EvJumpScheduled{ jump_id, c.song_id });
                        return Result<void>::ok();
                    }
                    // Prearm miss. Do NOT clear: an empty voice map makes
                    // voice_for() return null, the stretched path render
                    // nothing, and every warped or transposed track go SILENT
                    // until the rebuild lands — a few hundred milliseconds of
                    // hole at the exact moment the user hit a section.
                    //
                    // Clearing was right when the renderer integrated a cursor:
                    // stale voices would then keep playing the wrong place
                    // forever, and silence was the lesser evil. It is not right
                    // any more. The renderer derives its read position from the
                    // timeline, so a voice left in place re-anchors on the next
                    // block and is reading the correct source within one
                    // pipeline flush. The listener gets a crossfaded moment of
                    // the previous position instead of a gap, which is what
                    // every other DAW does with a jump it could not prepare.
                    //
                    // Clips that have no voice at all (jumping into material
                    // that was never enrolled) are still silent until the
                    // rebuild — unchanged, and the rebuild is what fixes them.
                    bungee_voices_->rebuild_for_seek_async(
                        target_frame, *session_, *source_manager_);
                }
            }

            auto r = scheduler_->schedule_immediate(jump_id, target, *session_, *clock_);
            if (r.is_err()) return Result<void>::err(r.error());
            push_event(EvJumpScheduled{ jump_id, c.song_id });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdJumpToNextSong>) {
            if (!session_) return Result<void>::err("No session loaded");
            JumpTarget target{ JumpTarget::Kind::NextSong, std::nullopt, std::nullopt };
            auto r = scheduler_->schedule_immediate("jump-next-song", target, *session_, *clock_);
            if (r.is_err()) return Result<void>::err(r.error());
            push_event(EvJumpScheduled{ "jump-next-song", "next-song" });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdJumpToPreviousSong>) {
            if (!session_) return Result<void>::err("No session loaded");
            JumpTarget target{ JumpTarget::Kind::PreviousSong, std::nullopt, std::nullopt };
            auto r = scheduler_->schedule_immediate("jump-previous-song", target, *session_, *clock_);
            if (r.is_err()) return Result<void>::err(r.error());
            push_event(EvJumpScheduled{ "jump-previous-song", "previous-song" });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdScheduleJump>) {
            if (!session_) return Result<void>::err("No session loaded");
            if (c.trigger == JumpTrigger::Immediate) {
                if (prearmed_jumps_ && bungee_voices_ && bungee_voices_->is_available()
                    && source_manager_ && clock_) {
                    auto resolved = resolve_jump_target(c.target, *session_, *clock_);
                    if (resolved.is_ok()) {
                        const Frame target_frame = resolved.unwrap();
                        std::optional<PrearmTargetKind> prearm_kind;
                        Id song_id;
                        Id target_id;

                        switch (c.target.kind) {
                            case JumpTarget::Kind::Marker:
                                if (c.target.id) {
                                    target_id = *c.target.id;
                                    prearm_kind = PrearmTargetKind::Marker;
                                    for (const auto& song : session_->songs) {
                                        for (const auto& marker : song.markers) {
                                            if (marker.id == target_id) {
                                                song_id = song.id;
                                                break;
                                            }
                                        }
                                        if (!song_id.empty()) break;
                                    }
                                    if (song_id.empty()) {
                                        for (const auto& song : session_->songs) {
                                            if (target_frame >= song.start_frame
                                                && target_frame < song.end_frame) {
                                                song_id = song.id;
                                                break;
                                            }
                                        }
                                    }
                                }
                                break;
                            case JumpTarget::Kind::Region:
                                if (c.target.id) {
                                    target_id = *c.target.id;
                                    prearm_kind = PrearmTargetKind::RegionStart;
                                    for (const auto& song : session_->songs) {
                                        for (const auto& region : song.regions) {
                                            if (region.id == target_id) {
                                                song_id = song.id;
                                                break;
                                            }
                                        }
                                        if (!song_id.empty()) break;
                                    }
                                    if (song_id.empty()) {
                                        for (const auto& song : session_->songs) {
                                            if (target_frame >= song.start_frame
                                                && target_frame < song.end_frame) {
                                                song_id = song.id;
                                                break;
                                            }
                                        }
                                    }
                                }
                                break;
                            case JumpTarget::Kind::Song:
                                if (c.target.id) {
                                    target_id = *c.target.id;
                                    song_id = target_id;
                                    prearm_kind = PrearmTargetKind::SongStart;
                                }
                                break;
                            default:
                                break;
                        }

                        const char* prearm_source = "none";
                        int prearm_set_voices = 0;
                        bool prearm_set_valid = false;
                        if (prearm_kind && !song_id.empty() && !target_id.empty()) {
                            const auto rev = prearm_revision_.load(std::memory_order_relaxed);
                            PrearmTargetKey key;
                            key.kind             = *prearm_kind;
                            key.song_id          = song_id;
                            key.target_id        = target_id;
                            key.timeline_frame   = target_frame;
                            key.sample_rate      = clock_->sample_rate();
                            key.block_size       = (device_manager_
                                ? device_manager_->actual_buffer_size() : 1024) * 4;
                            key.session_revision = rev;

                            auto refill_prearm_cache = [&] {
                                prearmed_jumps_->prepare_all_targets_async(
                                    session_, source_manager_.get(), rev);
                            };

                            if (auto prepared = prearmed_jumps_->take_ready(key)) {
                                bungee_voices_->swap_in_prepared_voices(
                                    prepared->extract_voice_map());
                                bungee_voices_->enroll_missing_voices_async(
                                    target_frame, *session_, *source_manager_);
                                clock_->seek(target_frame);
                                if (mixer_) mixer_->trigger_crossfade();
                                refill_prearm_cache();
                                push_event(EvJumpScheduled{ c.jump_id, c.jump_id });
                                return Result<void>::ok();
                            }

                            bungee_voices_->clear();
                            bungee_voices_->rebuild_for_seek_async(
                                target_frame, *session_, *source_manager_);
                        }
                    }
                }

                auto r = scheduler_->schedule_immediate(c.jump_id, c.target, *session_, *clock_);
                if (r.is_err()) return Result<void>::err(r.error());
            } else {
                ScheduledJump jump;
                jump.jump_id = c.jump_id;
                jump.target = c.target;
                jump.trigger = c.trigger;
                jump.trigger_frame = c.trigger_frame;
                jump.suppress_seek_fade = c.suppress_seek_fade;
                jump.created_frame = clock_->position().frame;
                bool queued_before_voices = false;
                Frame resolved_target_frame_for_log = -1;
                auto resolved_for_schedule_log = resolve_jump_target(c.target, *session_, *clock_);
                if (resolved_for_schedule_log.is_ok()) {
                    resolved_target_frame_for_log = resolved_for_schedule_log.unwrap();
                    if (source_manager_) {
                        const int window = std::max(
                            4096,
                            (device_manager_ ? device_manager_->actual_buffer_size() : 1024) * 8);
                        request_jump_target_audio(
                            *source_manager_, *session_, resolved_target_frame_for_log, window);
                    }
                }
                const char* prearm_source = "none";
                int prearm_set_voices = 0;
                bool prearm_set_valid = false;
                if (prearmed_jumps_ && bungee_voices_ && bungee_voices_->is_available()
                    && source_manager_ && clock_) {
                    auto resolved = resolved_for_schedule_log;
                    if (resolved.is_ok()) {
                        const Frame target_frame = resolved.unwrap();
                        resolved_target_frame_for_log = target_frame;
                        std::optional<PrearmTargetKind> prearm_kind;
                        Id song_id;
                        Id target_id;

                        switch (c.target.kind) {
                            case JumpTarget::Kind::Marker:
                                if (c.target.id) {
                                    target_id = *c.target.id;
                                    prearm_kind = PrearmTargetKind::Marker;
                                    for (const auto& song : session_->songs) {
                                        for (const auto& marker : song.markers) {
                                            if (marker.id == target_id) {
                                                song_id = song.id;
                                                break;
                                            }
                                        }
                                        if (!song_id.empty()) break;
                                    }
                                    if (song_id.empty()) {
                                        for (const auto& song : session_->songs) {
                                            if (target_frame >= song.start_frame
                                                && target_frame < song.end_frame) {
                                                song_id = song.id;
                                                break;
                                            }
                                        }
                                    }
                                }
                                break;
                            case JumpTarget::Kind::Region:
                                if (c.target.id) {
                                    target_id = *c.target.id;
                                    prearm_kind = PrearmTargetKind::RegionStart;
                                    for (const auto& song : session_->songs) {
                                        for (const auto& region : song.regions) {
                                            if (region.id == target_id) {
                                                song_id = song.id;
                                                break;
                                            }
                                        }
                                        if (!song_id.empty()) break;
                                    }
                                    if (song_id.empty()) {
                                        for (const auto& song : session_->songs) {
                                            if (target_frame >= song.start_frame
                                                && target_frame < song.end_frame) {
                                                song_id = song.id;
                                                break;
                                            }
                                        }
                                    }
                                }
                                break;
                            case JumpTarget::Kind::Song:
                                if (c.target.id) {
                                    target_id = *c.target.id;
                                    song_id = target_id;
                                    prearm_kind = PrearmTargetKind::SongStart;
                                }
                                break;
                            case JumpTarget::Kind::Frame:
                                // Vamp wraps arrive as raw frame targets: the
                                // loop bounds are picked at runtime, so there is
                                // no marker/region id to key on. Without this
                                // case `prearm_kind` stayed empty and every wrap
                                // fell through to the blocking
                                // wait_jump_target_audio_ready +
                                // build_seek_voice_map path — which is why a
                                // vamp never sounded as clean as the equivalent
                                // marker jump. Key on the wrap frame instead;
                                // build_prepared_set only uses target_frame.
                                for (const auto& song : session_->songs) {
                                    if (target_frame >= song.start_frame
                                        && target_frame < song.end_frame) {
                                        song_id = song.id;
                                        break;
                                    }
                                }
                                if (!song_id.empty()) {
                                    target_id = "__lt_vamp__:"
                                        + std::to_string(
                                            static_cast<long long>(target_frame));
                                    prearm_kind = PrearmTargetKind::VampStart;
                                }
                                break;
                            default:
                                break;
                        }

                        if (prearm_kind && !song_id.empty() && !target_id.empty()) {
                            const auto rev = prearm_revision_.load(std::memory_order_relaxed);
                            PrearmTargetKey key;
                            key.kind             = *prearm_kind;
                            key.song_id          = song_id;
                            key.target_id        = target_id;
                            key.timeline_frame   = target_frame;
                            key.sample_rate      = clock_->sample_rate();
                            key.block_size       = (device_manager_
                                ? device_manager_->actual_buffer_size() : 1024) * 4;
                            key.session_revision = rev;

                            std::unique_ptr<PreparedJumpVoiceSet> prepared =
                                prearmed_jumps_->take_ready(key);
                            if (prepared) {
                                prearm_source = "take_ready";
                            }
                            if (!prepared && !queued_before_voices) {
                                // Not prepared: building it takes ~10 ms
                                // and the trigger may be
                                // closer than that. Queue the jump NOW so it
                                // fires on its frame no matter what; the voices
                                // follow through attach_prepared below.
                                auto queued = scheduler_->schedule(jump);
                                if (queued.is_err()) return queued;
                                queued_before_voices = true;
                            }
                            if (!prepared) {
                                prepared = prearmed_jumps_->prepare_target_now(
                                    *session_, *source_manager_, *prearm_kind, song_id,
                                    target_id, target_frame, rev);
                                prearm_source = prepared ? "prepare_now" : "miss";
                            }
                            if (prepared) {
                                prearm_set_valid = prepared->valid;
                                prearm_set_voices = static_cast<int>(prepared->tracks.size());
                                jump.prepared_voice_map =
                                    bungee_voices_->build_prepared_voice_map(
                                        prepared->extract_voice_map());
                                prearmed_jumps_->prepare_all_targets_async(
                                    session_, source_manager_.get(), rev);
                            }
                        }
                        if (!jump.prepared_voice_map && !queued_before_voices) {
                            auto queued = scheduler_->schedule(jump);
                            if (queued.is_err()) return queued;
                            queued_before_voices = true;
                        }
                        if (!jump.prepared_voice_map) {
                            wait_jump_target_audio_ready(
                                *source_manager_, *session_, target_frame,
                                std::max(4096,
                                    (device_manager_
                                        ? device_manager_->actual_buffer_size()
                                        : 1024) * 8));
                            jump.prepared_voice_map =
                                bungee_voices_->build_seek_voice_map(
                                    target_frame, *session_, *source_manager_);
                            if (jump.prepared_voice_map)
                                prearm_source = "seek_map";
                        }
                    }
                }
                if (jump_debug_enabled()) {
                    const auto prepared_summary =
                        summarize_prepared_voice_map(jump.prepared_voice_map);
                    debug_log(
                        "[LT_JUMP_DEBUG][native-command] schedule jump_id=%s trigger=%s target_kind=%s target_id=%s target_frame=%lld trigger_frame=%lld current_frame=%lld prepared=%d suppress_seek_fade=%d prearm_source=%s prearm_set_valid=%d prearm_set_voices=%d prepared_voices=%d prepared_fifo_min=%d prepared_fifo_max=%d prepared_fifo_total=%d\n",
                        c.jump_id.c_str(),
                        jump_trigger_name(c.trigger),
                        jump_target_kind_name(c.target.kind),
                        c.target.id ? c.target.id->c_str() : "",
                        static_cast<long long>(resolved_target_frame_for_log),
                        static_cast<long long>(jump.trigger_frame.value_or(-1)),
                        static_cast<long long>(clock_->position().frame),
                        jump.prepared_voice_map ? 1 : 0,
                        jump.suppress_seek_fade ? 1 : 0,
                        prearm_source,
                        prearm_set_valid ? 1 : 0,
                        prearm_set_voices,
                        prepared_summary.voices,
                        prepared_summary.queued_min,
                        prepared_summary.queued_max,
                        prepared_summary.queued_total);
                }
                if (queued_before_voices) {
                    if (jump.prepared_voice_map) {
                        // Our reference keeps the audio thread from ever being
                        // the last owner if the jump fired before this lands.
                        late_attached_voices_ = jump.prepared_voice_map;
                        scheduler_->attach_prepared(c.jump_id, jump.prepared_voice_map);
                    }
                } else {
                    auto r = scheduler_->schedule(jump);
                    if (r.is_err()) return r;
                }
                // (RubberBand pre-prepare removed — Bungee voices are kept
                // current by the prearmed-jump path / rebuild_for_seek.)
            }
            push_event(EvJumpScheduled{ c.jump_id, c.jump_id });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdReplaceScheduledJump>) {
            auto r = scheduler_->replace(c.jump_id, c.new_target, c.new_trigger);
            return r;
        }
        else if constexpr (std::is_same_v<T, CmdSetTrackTransposeEnabled>) {
            if (!session_)
                return Result<void>::ok();
            auto next_session = std::make_shared<Session>(*session_);
            bool changed = false;
            for (auto& song : next_session->songs) {
                for (auto& track : song.tracks) {
                    if (track.id == c.track_id) {
                        track.transpose_behavior = c.enabled
                            ? TransposeBehavior::FollowsSongOrRegion
                            : TransposeBehavior::NeverTranspose;
                        changed = true;
                    }
                }
            }
            if (changed) {
                std::shared_ptr<const PreparedVoiceMap> prepared_voice_map;
                if (bungee_voices_ && bungee_voices_->is_available()
                    && source_manager_ && clock_) {
                    const Frame frame = clock_->position().frame;
                    request_playback_audio_window(
                        *source_manager_, *next_session, frame,
                        playback_prefetch_window_frames(clock_->sample_rate()));
                    prepared_voice_map = bungee_voices_->build_seek_voice_map(
                        frame, *next_session, *source_manager_);
                    if (prepared_voice_map)
                        bungee_voices_->publish_prepared_voice_map_realtime(
                            prepared_voice_map);
                }
                std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                if (mixer_) mixer_->set_session(next_session, /*preserve_realtime_state=*/true);
                if (mixer_) mixer_->trigger_crossfade();
                // Prearm: pitch decision changed → re-prearm all targets
                // under a new revision (auto-invalidates existing cache).
                if (prearmed_jumps_) {
                    const auto rev = prearm_revision_.fetch_add(1,
                        std::memory_order_relaxed) + 1;
                    prearmed_jumps_->prepare_all_targets_async(
                        next_session, source_manager_.get(), rev);
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSongTranspose>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                for (auto& song : next_session->songs)
                    if (song.id == c.song_id)
                        song.transpose_semitones = c.semitones;
                std::shared_ptr<const PreparedVoiceMap> prepared_voice_map;
                if (bungee_voices_ && bungee_voices_->is_available()
                    && source_manager_ && clock_) {
                    const Frame frame = clock_->position().frame;
                    request_playback_audio_window(
                        *source_manager_, *next_session, frame,
                        playback_prefetch_window_frames(clock_->sample_rate()));
                    prepared_voice_map = bungee_voices_->build_seek_voice_map(
                        frame, *next_session, *source_manager_);
                    if (prepared_voice_map)
                        bungee_voices_->publish_prepared_voice_map_realtime(
                            prepared_voice_map);
                }
                std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                if (mixer_) mixer_->set_session(next_session, /*preserve_realtime_state=*/true);
                if (mixer_) mixer_->trigger_crossfade();
                // Prearm: song transpose changed → re-prearm all targets.
                if (prearmed_jumps_) {
                    const auto rev = prearm_revision_.fetch_add(1,
                        std::memory_order_relaxed) + 1;
                    prearmed_jumps_->prepare_all_targets_async(
                        next_session, source_manager_.get(), rev);
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetRegionTranspose>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                for (auto& song : next_session->songs)
                    for (auto& region : song.regions)
                        if (region.id == c.region_id)
                            region.transpose_semitones = c.semitones;
                // A region transpose is a PURE PITCH change: the Bungee voice
                // reads its Request::pitch per audio block from the live
                // session (resolve_effective_semitones), so the swap below is
                // all the audible path needs. We deliberately do NOT rebuild
                // the voices via build_seek_voice_map here — that destroys the
                // warm Bungee pipeline and restarts it from ~210ms of
                // structural latency at the current playhead, which the
                // metronome / voice-guide (rendered directly at timeline_frame,
                // no such reset) do NOT share. The result was the tracks
                // sliding out of phase with the click the instant the user
                // changed key while warp was on. See BungeeVoiceManager's
                // header contract: "Live pitch changes do not require
                // rebuilding the voice; only the playhead moving does."
                //
                // retime_existing_for_session compares each voice's clip
                // MAPPING (timeline start / source start / warp ratio) — pitch
                // is not part of the mapping — so an unchanged-mapping clip
                // keeps its warm pipeline untouched (soft retime). This mirrors
                // the BPM-only branch of CmdSetRegionWarp, which is exactly why
                // warping (unlike transposing) never desynced the click.
                //
                // Lo que el retime SÍ tiene que hacer aquí es enrolar las voces
                // que faltan: con warp a ratio 1.0 los clips sin transposición
                // son warp NEUTRO y no tienen voz, y este comando los saca a
                // todos de la neutralidad a la vez. Retimar sólo lo existente
                // los dejaba mudos (render_path_stretched devuelve silencio sin
                // voz) hasta que otro comando forzaba un build completo.
                if (bungee_voices_ && bungee_voices_->is_available()
                    && source_manager_ && clock_) {
                    const Frame frame = clock_->position().frame;
                    request_playback_audio_window(
                        *source_manager_, *next_session, frame,
                        playback_prefetch_window_frames(clock_->sample_rate()));
                    bungee_voices_->retime_existing_for_session(
                        *next_session, *source_manager_, frame,
                        /*live=*/false);
                }
                std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                if (mixer_) mixer_->set_session(next_session, /*preserve_realtime_state=*/true);
                // No trigger_crossfade(): with the voices retimed-in-place (no
                // FIFO clear / rebuild) there is no discontinuity to mask, and
                // a crossfade would only add a needless dip.
                // Prearm: region transpose changed → re-prearm all targets.
                if (prearmed_jumps_) {
                    const auto rev = prearm_revision_.fetch_add(1,
                        std::memory_order_relaxed) + 1;
                    prearmed_jumps_->prepare_all_targets_async(
                        next_session, source_manager_.get(), rev);
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetRegionWarp>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                bool changed = false;
                // Track whether the set of clips needing a Bungee voice
                // changed shape (toggle on/off) versus a pure parameter tweak
                // (BPM edit while already enabled). Only the former needs a
                // voice rebuild; the latter is picked up per-block.
                bool needs_voice_rebuild = false;
                for (auto& song : next_session->songs) {
                    for (auto& region : song.regions) {
                        if (region.id != c.region_id) continue;
                        if (region.warp_enabled != c.warp_enabled)
                            needs_voice_rebuild = true;
                        region.warp_enabled = c.warp_enabled;
                        region.warp_source_bpm = c.warp_source_bpm;
                        changed = true;
                        break;
                    }
                    if (changed) break;
                }
                if (env_flag_enabled("LIBRETRACKS_AUDIO_DEBUG")) {
                    lt_debug_log(
                        "[LT_JUMP_DEBUG][engine] CmdSetRegionWarp region=%s enabled=%d source_bpm=%.3f changed=%d needs_rebuild=%d\n",
                        c.region_id.c_str(),
                        c.warp_enabled ? 1 : 0,
                        c.warp_source_bpm,
                        changed ? 1 : 0,
                        needs_voice_rebuild ? 1 : 0);
                }
                if (changed) {
                    // Reposition Bungee voices on every warp edit. At ratio
                    // 1.0 the renderer uses the direct path, so a previously
                    // built stretched voice may not have advanced with playback.
                    if (source_manager_ && clock_) {
                        if (bungee_voices_ && bungee_voices_->is_available()) {
                            if (needs_voice_rebuild) {
                                // Prefed seek voice map so the user gets
                                // audible warp immediately after toggling
                                // warp on for a region.
                                auto seek_voice_map = bungee_voices_->build_seek_voice_map(
                                    clock_->position().frame,
                                    *next_session, *source_manager_);
                                bungee_voices_->publish_prepared_voice_map_realtime(
                                    std::move(seek_voice_map));
                            } else {
                                bungee_voices_->retime_existing_for_session(
                                    *next_session, *source_manager_,
                                    clock_->position().frame);
                            }
                        }
                    }
                    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                    // Two flavours of mixer update:
                    //   - toggle warp on/off: full set_session() so control
                    //     slots / renderer scratch rebuild for the new shape.
                    //   - BPM-only tweak (user dragging the stepper): atomic
                    //     pointer swap. Rebuilding control_slots on every
                    //     stepper click while audio is rolling produced
                    //     audible glitches / desync / metallic mush — the
                    //     isolated DSP test with the same ratio drag pattern
                    //     sounded fine, which is what proved this was the
                    //     engine-side culprit.
                    if (mixer_) {
                        if (needs_voice_rebuild)
                            mixer_->set_session(next_session,
                                /*preserve_realtime_state=*/true);
                        else
                            mixer_->swap_session_atomic(next_session);
                    }
                    if (needs_voice_rebuild && prearmed_jumps_) {
                        const auto rev = prearm_revision_.fetch_add(1,
                            std::memory_order_relaxed) + 1;
                        prearmed_jumps_->prepare_all_targets_async(
                            next_session, source_manager_.get(), rev);
                    }
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetRegionMasterGain>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                bool changed = false;
                for (auto& song : next_session->songs) {
                    for (auto& region : song.regions) {
                        if (region.id != c.region_id) continue;
                        const auto [now, ramp_frames] = live_gain_ramp(
                            clock_ ? clock_->position() : ClockPosition{},
                            c.ramp_seconds, next_session->sample_rate);
                        start_gain_ramp(region.master_gain, region.gain_ramp,
                                        c.master_gain, now, ramp_frames);
                        changed = true;
                        break;
                    }
                    if (changed) break;
                }
                if (changed) {
                    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                    if (mixer_) mixer_->swap_session_atomic(next_session);
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetClipsGain>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                const std::unordered_set<Id> ids(c.clip_ids.begin(), c.clip_ids.end());
                const auto [now, ramp_frames] = live_gain_ramp(
                    clock_ ? clock_->position() : ClockPosition{}, 0.0,
                    next_session->sample_rate);
                bool changed = false;
                for (auto& song : next_session->songs)
                    for (auto& track : song.tracks)
                        for (auto& clip : track.clips) {
                            if (ids.count(clip.id) == 0) continue;
                            start_gain_ramp(clip.gain, clip.gain_ramp, c.gain, now, ramp_frames);
                            changed = true;
                        }
                if (changed) {
                    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                    if (mixer_) mixer_->swap_session_atomic(next_session);
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSongRegions>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                bool changed = false;
                for (auto& song : next_session->songs) {
                    if (song.id != c.song_id) continue;
                    song.regions.clear();
                    song.regions.reserve(c.regions.size());
                    for (const auto& update : c.regions) {
                        Region region;
                        region.id = update.id;
                        region.name = update.name;
                        region.start_frame = update.start_frame;
                        region.end_frame = update.end_frame;
                        region.transpose_semitones = update.transpose_semitones;
                        region.warp_enabled = update.warp_enabled;
                        region.warp_source_bpm = update.warp_source_bpm;
                        region.warp_segments = update.warp_segments;
                        region.pitch_changes = update.pitch_changes;
                        region.master_gain = update.master_gain;
                        region.fade_in_frames = update.fade_in_frames;
                        region.fade_out_frames = update.fade_out_frames;
                        region.voice_guide_count_style = update.voice_guide_count_style;
                        region.flows_into_next = update.flows_into_next;
                        region.crossfade_in_frames = update.crossfade_in_frames;
                        region.crossfade_curve = update.crossfade_curve;
                        region.crossfade_crossing = update.crossfade_crossing;
                        keep_region_gain_ramp(region, *session_);
                        song.regions.push_back(std::move(region));
                    }
                    changed = true;
                    break;
                }
                if (changed) {
                    if (bungee_voices_ && bungee_voices_->is_available()
                        && source_manager_ && clock_) {
                        bungee_voices_->retime_existing_for_session(
                            *next_session, *source_manager_,
                            clock_->position().frame);
                    }
                    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                    if (mixer_) mixer_->swap_session_atomic(next_session);
                    if (prearmed_jumps_) {
                        const auto rev = prearm_revision_.fetch_add(1,
                            std::memory_order_relaxed) + 1;
                        prearmed_jumps_->prepare_all_targets_async(
                            next_session, source_manager_.get(), rev);
                    }
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSongClips>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                bool changed = false;
                for (auto& song : next_session->songs) {
                    if (song.id != c.song_id) continue;

                    std::unordered_map<Id, std::vector<Clip>> by_track;
                    by_track.reserve(song.tracks.size());
                    for (const auto& update : c.clips) {
                        Clip clip;
                        clip.id = update.id;
                        clip.source_id = update.source_id;
                        clip.timeline_start_frame =
                            std::max<Frame>(0, update.timeline_start_frame);
                        clip.source_start_frame =
                            std::max<Frame>(0, update.source_start_frame);
                        clip.length_frames =
                            std::max<Frame>(0, update.length_frames);
                        clip.gain = update.gain;
                        clip.fade_in_frames =
                            std::max<Frame>(0, update.fade_in_frames);
                        clip.fade_out_frames =
                            std::max<Frame>(0, update.fade_out_frames);
                        clip.fade_in_curve_x = update.fade_in_curve_x;
                        clip.fade_in_curve_y = update.fade_in_curve_y;
                        clip.fade_out_curve_x = update.fade_out_curve_x;
                        clip.fade_out_curve_y = update.fade_out_curve_y;
                        clip.semitones = update.semitones;
                        clip.prerendered = update.prerendered;
                        clip.owner_region_id = update.owner_region_id;
                        by_track[update.track_id].push_back(std::move(clip));
                    }

                    for (auto& track : song.tracks) {
                        auto it = by_track.find(track.id);
                        if (it == by_track.end()) {
                            track.clips.clear();
                            continue;
                        }
                        auto& clips = it->second;
                        std::sort(clips.begin(), clips.end(),
                            [](const Clip& left, const Clip& right) {
                                return left.timeline_start_frame
                                    < right.timeline_start_frame;
                        });
                        track.clips = std::move(clips);
                    }
                    Frame max_end = song.start_frame + 1;
                    for (const auto& track : song.tracks) {
                        for (const auto& clip : track.clips) {
                            max_end = std::max(
                                max_end,
                                clip.timeline_start_frame + clip.length_frames);
                        }
                    }
                    song.end_frame = max_end;
                    changed = true;
                    break;
                }
                if (changed) {
                    if (bungee_voices_ && bungee_voices_->is_available()
                        && source_manager_ && clock_) {
                        bungee_voices_->retime_existing_for_session(
                            *next_session, *source_manager_,
                            clock_->position().frame);
                    }
                    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                    if (mixer_) mixer_->swap_session_atomic(next_session);
                    if (prearmed_jumps_) {
                        const auto rev = prearm_revision_.fetch_add(1,
                            std::memory_order_relaxed) + 1;
                        prearmed_jumps_->prepare_all_targets_async(
                            next_session, source_manager_.get(), rev);
                    }
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSongMarkers>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                bool changed = false;
                for (auto& song : next_session->songs) {
                    if (song.id != c.song_id) continue;
                    song.markers.clear();
                    song.markers.reserve(c.markers.size());
                    for (const auto& update : c.markers) {
                        Marker marker;
                        marker.id = update.id;
                        marker.name = update.name;
                        marker.frame = update.frame;
                        marker.kind = marker_kind_from_string(update.kind);
                        marker.variant = update.variant;
                        marker.custom_cue = update.custom_cue;
                        marker.owner_region_id = update.owner_region_id;
                        marker.category_override = marker_category_override_from_string(update.category_override);
                        song.markers.push_back(std::move(marker));
                    }
                    changed = true;
                    break;
                }
                if (changed) {
                    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                    if (mixer_) mixer_->swap_session_atomic(next_session);
                    if (prearmed_jumps_) {
                        const auto rev = prearm_revision_.fetch_add(1,
                            std::memory_order_relaxed) + 1;
                        if (jump_debug_enabled()) {
                            debug_log(
                                "[LT_JUMP_DEBUG][prearm] request_all reason=set_song_markers revision=%llu markers=%zu\n",
                                static_cast<unsigned long long>(rev),
                                c.markers.size());
                        }
                        prearmed_jumps_->prepare_all_targets_async(
                            next_session, source_manager_.get(), rev);
                    }
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSongTiming>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                bool changed = false;
                for (auto& song : next_session->songs) {
                    if (song.id != c.song_id) continue;
                    song.bpm = std::clamp(c.bpm, 20.0, 300.0);
                    song.beats_per_bar = std::max(1, c.beats_per_bar);
                    song.beat_unit = std::max(1, c.beat_unit);

                    song.tempo_markers.clear();
                    song.tempo_markers.reserve(c.tempo_markers.size());
                    for (const auto& update : c.tempo_markers) {
                        TempoMarker marker;
                        marker.id = update.id;
                        marker.frame = std::max<Frame>(0, update.frame);
                        marker.bpm = std::clamp(update.bpm, 20.0, 300.0);
                        marker.ramp = update.ramp;
                        song.tempo_markers.push_back(std::move(marker));
                    }
                    std::sort(song.tempo_markers.begin(), song.tempo_markers.end(),
                        [](const TempoMarker& left, const TempoMarker& right) {
                            return left.frame < right.frame;
                        });

                    song.time_signature_markers.clear();
                    song.time_signature_markers.reserve(c.time_signature_markers.size());
                    for (const auto& update : c.time_signature_markers) {
                        TimeSignatureMarker marker;
                        marker.id = update.id;
                        marker.frame = std::max<Frame>(0, update.frame);
                        marker.beats_per_bar = std::max(1, update.beats_per_bar);
                        marker.beat_unit = std::max(1, update.beat_unit);
                        song.time_signature_markers.push_back(std::move(marker));
                    }
                    std::sort(song.time_signature_markers.begin(),
                        song.time_signature_markers.end(),
                        [](const TimeSignatureMarker& left,
                           const TimeSignatureMarker& right) {
                            return left.frame < right.frame;
                        });

                    changed = true;
                    break;
                }
                if (changed) {
                    if (bungee_voices_ && bungee_voices_->is_available()
                        && source_manager_ && clock_) {
                        bungee_voices_->retime_existing_for_session(
                            *next_session, *source_manager_,
                            clock_->position().frame);
                    }
                    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                    if (mixer_) mixer_->swap_session_atomic(next_session);
                    if (prearmed_jumps_) {
                        const auto rev = prearm_revision_.fetch_add(1,
                            std::memory_order_relaxed) + 1;
                        prearmed_jumps_->prepare_all_targets_async(
                            next_session, source_manager_.get(), rev);
                    }
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSongTimelineWindow>) {
            if (session_) {
                auto next_session = std::make_shared<Session>(*session_);
                bool changed = false;
                for (auto& song : next_session->songs) {
                    if (song.id != c.song_id) continue;

                    std::unordered_map<Id, std::vector<Clip>> by_track;
                    by_track.reserve(song.tracks.size());
                    for (const auto& update : c.clips) {
                        Clip clip;
                        clip.id = update.id;
                        clip.source_id = update.source_id;
                        clip.timeline_start_frame =
                            std::max<Frame>(0, update.timeline_start_frame);
                        clip.source_start_frame =
                            std::max<Frame>(0, update.source_start_frame);
                        clip.length_frames =
                            std::max<Frame>(0, update.length_frames);
                        clip.gain = update.gain;
                        clip.fade_in_frames =
                            std::max<Frame>(0, update.fade_in_frames);
                        clip.fade_out_frames =
                            std::max<Frame>(0, update.fade_out_frames);
                        clip.fade_in_curve_x = update.fade_in_curve_x;
                        clip.fade_in_curve_y = update.fade_in_curve_y;
                        clip.fade_out_curve_x = update.fade_out_curve_x;
                        clip.fade_out_curve_y = update.fade_out_curve_y;
                        clip.semitones = update.semitones;
                        clip.prerendered = update.prerendered;
                        clip.owner_region_id = update.owner_region_id;
                        by_track[update.track_id].push_back(std::move(clip));
                    }
                    for (auto& track : song.tracks) {
                        auto it = by_track.find(track.id);
                        if (it == by_track.end()) {
                            track.clips.clear();
                            continue;
                        }
                        auto& clips = it->second;
                        std::sort(clips.begin(), clips.end(),
                            [](const Clip& left, const Clip& right) {
                                return left.timeline_start_frame
                                    < right.timeline_start_frame;
                        });
                        track.clips = std::move(clips);
                    }
                    Frame max_end = song.start_frame + 1;
                    for (const auto& track : song.tracks) {
                        for (const auto& clip : track.clips) {
                            max_end = std::max(
                                max_end,
                                clip.timeline_start_frame + clip.length_frames);
                        }
                    }
                    song.end_frame = max_end;

                    song.regions.clear();
                    song.regions.reserve(c.regions.size());
                    for (const auto& update : c.regions) {
                        Region region;
                        region.id = update.id;
                        region.name = update.name;
                        region.start_frame = update.start_frame;
                        region.end_frame = update.end_frame;
                        region.transpose_semitones = update.transpose_semitones;
                        region.warp_enabled = update.warp_enabled;
                        region.warp_source_bpm = update.warp_source_bpm;
                        region.warp_segments = update.warp_segments;
                        region.pitch_changes = update.pitch_changes;
                        region.master_gain = update.master_gain;
                        region.fade_in_frames = update.fade_in_frames;
                        region.fade_out_frames = update.fade_out_frames;
                        region.voice_guide_count_style = update.voice_guide_count_style;
                        region.flows_into_next = update.flows_into_next;
                        region.crossfade_in_frames = update.crossfade_in_frames;
                        region.crossfade_curve = update.crossfade_curve;
                        region.crossfade_crossing = update.crossfade_crossing;
                        keep_region_gain_ramp(region, *session_);
                        song.regions.push_back(std::move(region));
                    }

                    song.markers.clear();
                    song.markers.reserve(c.markers.size());
                    for (const auto& update : c.markers) {
                        Marker marker;
                        marker.id = update.id;
                        marker.name = update.name;
                        marker.frame = update.frame;
                        marker.kind = marker_kind_from_string(update.kind);
                        marker.variant = update.variant;
                        marker.custom_cue = update.custom_cue;
                        marker.owner_region_id = update.owner_region_id;
                        marker.category_override = marker_category_override_from_string(update.category_override);
                        song.markers.push_back(std::move(marker));
                    }

                    song.bpm = std::clamp(c.bpm, 20.0, 300.0);
                    song.beats_per_bar = std::max(1, c.beats_per_bar);
                    song.beat_unit = std::max(1, c.beat_unit);
                    song.tempo_markers.clear();
                    song.tempo_markers.reserve(c.tempo_markers.size());
                    for (const auto& update : c.tempo_markers) {
                        TempoMarker marker;
                        marker.id = update.id;
                        marker.frame = std::max<Frame>(0, update.frame);
                        marker.bpm = std::clamp(update.bpm, 20.0, 300.0);
                        marker.ramp = update.ramp;
                        song.tempo_markers.push_back(std::move(marker));
                    }
                    std::sort(song.tempo_markers.begin(), song.tempo_markers.end(),
                        [](const TempoMarker& left, const TempoMarker& right) {
                            return left.frame < right.frame;
                        });
                    song.time_signature_markers.clear();
                    song.time_signature_markers.reserve(c.time_signature_markers.size());
                    for (const auto& update : c.time_signature_markers) {
                        TimeSignatureMarker marker;
                        marker.id = update.id;
                        marker.frame = std::max<Frame>(0, update.frame);
                        marker.beats_per_bar = std::max(1, update.beats_per_bar);
                        marker.beat_unit = std::max(1, update.beat_unit);
                        song.time_signature_markers.push_back(std::move(marker));
                    }
                    std::sort(song.time_signature_markers.begin(),
                        song.time_signature_markers.end(),
                        [](const TimeSignatureMarker& left,
                           const TimeSignatureMarker& right) {
                            return left.frame < right.frame;
                        });

                    changed = true;
                    break;
                }
                if (changed) {
                    if (bungee_voices_ && bungee_voices_->is_available()
                        && source_manager_ && clock_) {
                        bungee_voices_->retime_existing_for_session(
                            *next_session, *source_manager_,
                            clock_->position().frame, /*live=*/c.live);
                    }
                    std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
                    (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                    if (mixer_) mixer_->swap_session_atomic(next_session);
                    if (prearmed_jumps_) {
                        const auto rev = prearm_revision_.fetch_add(1,
                            std::memory_order_relaxed) + 1;
                        prearmed_jumps_->prepare_all_targets_async(
                            next_session, source_manager_.get(), rev);
                    }
                }
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdUpsertSongTracks>) {
            // Incremental structural edit (add/remove/move tracks & clips,
            // import audio) WITHOUT a full LoadSession. Copies the live session,
            // replaces the named song's track set, registers only NEW sources
            // (the prep queue skips already-decoded ones), and atomically swaps
            // the session pointer. Existing decoded sources are preserved, so
            // this no longer stalls the audio thread when used mid-playback.
            if (!session_)
                return Result<void>::ok();

            auto next_session = std::make_shared<Session>(*session_);
            bool changed = false;
            for (auto& song : next_session->songs) {
                if (song.id != c.song_id) continue;

                std::vector<Track> rebuilt;
                rebuilt.reserve(c.tracks.size());
                // Index existing tracks so we can preserve any runtime-only
                // fields not carried by the command (none today, but keeps the
                // upsert future-proof and cheap).
                std::unordered_map<Id, const Track*> existing;
                existing.reserve(song.tracks.size());
                for (const auto& t : song.tracks)
                    existing.emplace(t.id, &t);

                for (const auto& tu : c.tracks) {
                    Track track;
                    track.id   = tu.id;
                    track.name = tu.name;
                    track.gain = tu.gain;
                    track.pan  = std::clamp(tu.pan, -1.0f, 1.0f);
                    track.audio_to = tu.audio_to.empty() ? "master" : tu.audio_to;
                    track.channel_mode =
                        parse_track_channel_mode(tu.channel_mode, TrackChannelMode::Stereo);
                    track.mute = tu.mute;
                    track.solo = tu.solo;
                    track.transpose_behavior =
                        (tu.transpose_behavior == "never"
                         || tu.transpose_behavior == "never_transpose"
                         || tu.transpose_behavior == "NeverTranspose")
                            ? TransposeBehavior::NeverTranspose
                            : TransposeBehavior::FollowsSongOrRegion;
                    track.kind = (tu.kind == "folder")
                        ? TrackKind::Folder : TrackKind::Audio;
                    track.parent_track_id = tu.parent_track_id;
                    track.role = parse_track_role(tu.role);
                    track.eq = (track.kind == TrackKind::Audio) ? tu.eq : std::nullopt;

                    track.clips.reserve(tu.clips.size());
                    for (const auto& cu : tu.clips) {
                        Clip clip;
                        clip.id = cu.id;
                        clip.source_id = cu.source_id;
                        clip.timeline_start_frame = std::max<Frame>(0, cu.timeline_start_frame);
                        clip.source_start_frame = std::max<Frame>(0, cu.source_start_frame);
                        clip.length_frames = std::max<Frame>(0, cu.length_frames);
                        clip.gain = cu.gain;
                        clip.fade_in_frames = std::max<Frame>(0, cu.fade_in_frames);
                        clip.fade_out_frames = std::max<Frame>(0, cu.fade_out_frames);
                        clip.fade_in_curve_x = cu.fade_in_curve_x;
                        clip.fade_in_curve_y = cu.fade_in_curve_y;
                        clip.fade_out_curve_x = cu.fade_out_curve_x;
                        clip.fade_out_curve_y = cu.fade_out_curve_y;
                        clip.semitones = cu.semitones;
                        clip.prerendered = cu.prerendered;
                        clip.owner_region_id = cu.owner_region_id;
                        track.clips.push_back(std::move(clip));
                    }
                    std::sort(track.clips.begin(), track.clips.end(),
                        [](const Clip& l, const Clip& r) {
                            return l.timeline_start_frame < r.timeline_start_frame;
                        });
                    rebuilt.push_back(std::move(track));
                }
                song.tracks = std::move(rebuilt);

                Frame max_end = song.start_frame + 1;
                for (const auto& track : song.tracks)
                    for (const auto& clip : track.clips)
                        max_end = std::max(max_end,
                            clip.timeline_start_frame + clip.length_frames);
                song.end_frame = max_end;

                // Regions / markers / timing — applied like CmdSetSongTimelineWindow
                // so this command is a complete structural snapshot.
                song.regions.clear();
                song.regions.reserve(c.regions.size());
                for (const auto& update : c.regions) {
                    Region region;
                    region.id = update.id;
                    region.name = update.name;
                    region.start_frame = update.start_frame;
                    region.end_frame = update.end_frame;
                    region.transpose_semitones = update.transpose_semitones;
                    region.warp_enabled = update.warp_enabled;
                    region.warp_source_bpm = update.warp_source_bpm;
                    region.warp_segments = update.warp_segments;
                    region.pitch_changes = update.pitch_changes;
                    region.master_gain = update.master_gain;
                    region.fade_in_frames = update.fade_in_frames;
                    region.fade_out_frames = update.fade_out_frames;
                    region.voice_guide_count_style = update.voice_guide_count_style;
                    region.flows_into_next = update.flows_into_next;
                    region.crossfade_in_frames = update.crossfade_in_frames;
                    region.crossfade_curve = update.crossfade_curve;
                    region.crossfade_crossing = update.crossfade_crossing;
                    keep_region_gain_ramp(region, *session_);
                    song.regions.push_back(std::move(region));
                }

                song.markers.clear();
                song.markers.reserve(c.markers.size());
                for (const auto& update : c.markers) {
                    Marker marker;
                    marker.id = update.id;
                    marker.name = update.name;
                    marker.frame = update.frame;
                    marker.kind = marker_kind_from_string(update.kind);
                    marker.variant = update.variant;
                    marker.custom_cue = update.custom_cue;
                    marker.owner_region_id = update.owner_region_id;
                    marker.category_override = marker_category_override_from_string(update.category_override);
                    song.markers.push_back(std::move(marker));
                }

                song.bpm = std::clamp(c.bpm, 20.0, 300.0);
                song.beats_per_bar = std::max(1, c.beats_per_bar);
                song.beat_unit = std::max(1, c.beat_unit);
                song.tempo_markers.clear();
                song.tempo_markers.reserve(c.tempo_markers.size());
                for (const auto& update : c.tempo_markers) {
                    TempoMarker marker;
                    marker.id = update.id;
                    marker.frame = std::max<Frame>(0, update.frame);
                    marker.bpm = std::clamp(update.bpm, 20.0, 300.0);
                    marker.ramp = update.ramp;
                    song.tempo_markers.push_back(std::move(marker));
                }
                std::sort(song.tempo_markers.begin(), song.tempo_markers.end(),
                    [](const TempoMarker& l, const TempoMarker& r) {
                        return l.frame < r.frame;
                    });
                song.time_signature_markers.clear();
                song.time_signature_markers.reserve(c.time_signature_markers.size());
                for (const auto& update : c.time_signature_markers) {
                    TimeSignatureMarker marker;
                    marker.id = update.id;
                    marker.frame = std::max<Frame>(0, update.frame);
                    marker.beats_per_bar = std::max(1, update.beats_per_bar);
                    marker.beat_unit = std::max(1, update.beat_unit);
                    song.time_signature_markers.push_back(std::move(marker));
                }
                std::sort(song.time_signature_markers.begin(),
                    song.time_signature_markers.end(),
                    [](const TimeSignatureMarker& l, const TimeSignatureMarker& r) {
                        return l.frame < r.frame;
                    });

                changed = true;
                break;
            }
            if (!changed)
                return Result<void>::ok();

            // Register + enqueue only sources not already known. NO clear().
            {
                std::unordered_set<Id> known_sources;
                known_sources.reserve(next_session->sources.size());
                for (const auto& s : next_session->sources)
                    known_sources.insert(s.id);
                for (const auto& sref : c.sources) {
                    if (!known_sources.insert(sref.id).second)
                        continue;  // already in the session's source list
                    Source s;
                    s.id = sref.id;
                    s.file_path = sref.file_path;
                    next_session->sources.push_back(s);  // keep session list complete
                    if (prep_queue_)
                        prep_queue_->enqueue_source(s);  // idempotent; skips ready ones
                }
            }

            // Bungee: retime existing voices for the new clip layout (cheap;
            // does not rebuild from scratch). New/unloaded sources are skipped
            // and picked up when they finish decoding.
            if (bungee_voices_ && bungee_voices_->is_available()
                && source_manager_ && clock_) {
                bungee_voices_->retime_existing_for_session(
                    *next_session, *source_manager_, clock_->position().frame);
            }

            std::atomic_store(&session_, std::shared_ptr<const Session>(next_session));
            (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
            if (mixer_) {
                // Upsert can ADD/REMOVE/REORDER tracks, so the mixer must rebuild
                // its control slots (gain/pan/mute/solo/folder chains) — NOT a
                // bare swap_session_atomic, which only swaps the pointer and
                // leaves new tracks without control slots (their mixer commands
                // would silently no-op until a full LoadSession). preserve=true
                // keeps live slider state for tracks that still exist.
                mixer_->set_session(next_session, /*preserve_realtime_state=*/true);
                // El EQ del upsert es la foto confirmada del modelo (deshacer y
                // rehacer viajan por aqui): manda sobre el valor en vivo.
                mixer_->sync_track_eqs_from_song(c.song_id);
            }
            if (prearmed_jumps_) {
                const auto rev = prearm_revision_.fetch_add(1,
                    std::memory_order_relaxed) + 1;
                prearmed_jumps_->prepare_all_targets_async(
                    next_session, source_manager_.get(), rev);
            }
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdPrepareSources>) {
            // Decode→cache (+ same-pass peaks) files NOW, without a session, so
            // preparation starts the moment they're known (library import / OS
            // drag). The persistent prep queue skips already-prepared sources.
            if (!prep_queue_)
                return Result<void>::ok();
            const Frame playhead = clock_ ? clock_->position().frame : 0;
            for (const auto& sref : c.sources) {
                Source s;
                s.id = sref.id;
                s.file_path = sref.file_path;
                prep_queue_->enqueue_source(s);
            }
            (void)playhead;
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetOutputDevice>) {
            DeviceOpenRequest req;
            req.device_id = c.device_id;
            req.sample_rate = current_device_request_.sample_rate;
            req.buffer_size = current_device_request_.buffer_size;
            req.active_output_channels = c.active_channels;
            req.low_latency = current_device_request_.low_latency;
            // Idempotency guard: if the requested device + channels already match
            // what's currently open, do NOT reopen. open_device can take several
            // seconds on slow DirectSound stacks and runs under the Rust state
            // lock, so redundant reopens (re-applying unchanged settings) froze
            // playback. Require a device to actually be open (actual_sample_rate()
            // > 0) so the first real open after the silent default still proceeds.
            //
            // EXCEPTION: an empty device_id means "system default", which resolves
            // to whatever the OS currently treats as the default endpoint. That
            // underlying device can change (or differ from what's open) WITHOUT
            // the id string changing, so the guard must never short-circuit it —
            // otherwise picking "Default" while a different device is open does
            // nothing (and the SR-change re-decode / voice-guide reload never
            // fires). Only skip when a concrete, non-empty id matches.
            // The guard must also never fire while the fallback pump is
            // driving the clock: recovery retries re-send the SAME device id
            // that just died, and skipping them would leave the engine on the
            // silent fallback forever.
            if (device_manager_->actual_sample_rate() > 0
                && !device_manager_->fallback_active()
                && !force_device_reopen_
                && !req.device_id.empty()
                && req.device_id == current_device_request_.device_id
                && req.active_output_channels == current_device_request_.active_output_channels) {
                return Result<void>::ok();
            }
            bool was_playing = clock_ && clock_->position().state == TransportState::Playing;
            const int prev_sr = clock_ ? clock_->sample_rate() : 0;
            auto* callback = mixer_ ? static_cast<AudioRenderCallback*>(mixer_.get())
                                    : static_cast<AudioRenderCallback*>(silent_callback_.get());
            auto r = device_manager_->open_device(req, callback);
            if (r.is_err()) {
                // Always log a failed open — an unopen-able output device
                // leaves the app with a silent transport (clock pending
                // forever), and we want a paper trail every time.
                fprintf(stderr,
                        "[LT_AUDIO] SetOutputDevice OPEN FAILED device_id=\"%s\" "
                        "sr=%d bs=%d channels=%zu reason=\"%s\"\n",
                        req.device_id.c_str(), req.sample_rate, req.buffer_size,
                        req.active_output_channels.size(), r.error().c_str());
                push_event(EvDeviceError{ r.error() });
                // Also when the watchdog retries: nobody reads that result.
                report_problem("audio device could not be opened: " + r.error());
                if (was_playing && clock_) clock_->play();
                return r;
            }
            // Success-case dump is informational only; only print under
            // LIBRETRACKS_AUDIO_DEBUG to keep production logs quiet.
            if (lt_env_flag_enabled("LIBRETRACKS_AUDIO_DEBUG")) {
                fprintf(stderr,
                        "[LT_AUDIO_DEBUG] SetOutputDevice OPEN OK device=\"%s\" "
                        "backend=\"%s\" sr=%d bs=%d\n",
                        device_manager_->actual_device_name().c_str(),
                        device_manager_->actual_backend().c_str(),
                        device_manager_->actual_sample_rate(),
                        device_manager_->actual_buffer_size());
            }
            current_device_request_ = req;
            if (clock_ && device_manager_->actual_sample_rate() > 0)
                clock_->set_sample_rate(device_manager_->actual_sample_rate());
            if (was_playing && clock_) clock_->play();
            // If the new device negotiated a different sample rate than what
            // we had before, every already-decoded source is at the wrong
            // rate. Re-decode them — see resample_sources_for_new_sample_rate.
            // Without this, switching 48k → 44.1k makes audio play ~9% slow.
            const int new_sr = clock_ ? clock_->sample_rate() : 0;
            if (prev_sr > 0 && new_sr > 0 && new_sr != prev_sr) {
                // Re-bake the timeline (markers/clips/regions/tempo) at the new
                // rate FIRST — resample_sources re-registers session_->sources,
                // so the rescaled session must be in place before it runs.
                rescale_session_for_new_sample_rate(prev_sr);
                resample_sources_for_new_sample_rate();
            }
            // Prearm: device change can alter the negotiated sample rate /
            // buffer size, which changes prepared voice dimensions. Clear
            // the cache and reconfigure with new params; the next prearm
            // pass will rebuild voices with matching dimensions. We do NOT
            // automatically re-prearm here — that happens on the next
            // LoadSession or transpose change. Audio stays glitch-free
            // because jumps will fall back to reactive rebuild_for_seek.
            if (prearmed_jumps_) {
                prearmed_jumps_->clear();
                const int sr = device_manager_->actual_sample_rate() > 0
                    ? device_manager_->actual_sample_rate() : 48000;
                const int bs = device_manager_->actual_buffer_size() > 0
                    ? device_manager_->actual_buffer_size() : 1024;
                prearmed_jumps_->prepare(sr, /*channels=*/2, bs * 4);
                prearm_revision_.fetch_add(1, std::memory_order_relaxed);
            }
            push_event(EvDeviceChanged{
                device_manager_->actual_device_name(),
                device_manager_->actual_device_name(),
                device_manager_->actual_sample_rate(),
                device_manager_->actual_buffer_size(),
            });
            return Result<void>::ok();
        }
        else if constexpr (std::is_same_v<T, CmdSetSampleRate>) {
            DeviceOpenRequest req;
            req.device_id = current_device_request_.device_id;
            req.sample_rate = c.sample_rate;
            req.buffer_size = current_device_request_.buffer_size;
            req.active_output_channels = current_device_request_.active_output_channels;
            req.low_latency = current_device_request_.low_latency;
            const int prev_sr = clock_ ? clock_->sample_rate() : 0;
            auto* callback = mixer_ ? static_cast<AudioRenderCallback*>(mixer_.get())
                                    : static_cast<AudioRenderCallback*>(silent_callback_.get());
            auto r = device_manager_->open_device(req, callback);
            if (r.is_ok()) {
                current_device_request_ = req;
                if (clock_ && device_manager_->actual_sample_rate() > 0)
                    clock_->set_sample_rate(device_manager_->actual_sample_rate());
                (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                // Re-decode sources if SR actually changed. resample_sources_…
                // also re-prepares Bungee + prearmed_jumps, so the explicit
                // re-prepare code below is now subsumed when the SR diff hits.
                const int new_sr = clock_ ? clock_->sample_rate() : 0;
                if (prev_sr > 0 && new_sr > 0 && new_sr != prev_sr) {
                    rescale_session_for_new_sample_rate(prev_sr);
                    resample_sources_for_new_sample_rate();
                } else if (prearmed_jumps_) {
                    // SR didn't actually change; just keep the existing
                    // prearm-clear behaviour for safety.
                    prearmed_jumps_->clear();
                    const int sr = device_manager_->actual_sample_rate() > 0
                        ? device_manager_->actual_sample_rate() : 48000;
                    const int bs = device_manager_->actual_buffer_size() > 0
                        ? device_manager_->actual_buffer_size() : 1024;
                    prearmed_jumps_->prepare(sr, /*channels=*/2, bs * 4);
                    prearm_revision_.fetch_add(1, std::memory_order_relaxed);
                }
            }
            return r;
        }
        else if constexpr (std::is_same_v<T, CmdSetBufferSize>) {
            DeviceOpenRequest req;
            req.device_id = current_device_request_.device_id;
            req.sample_rate = current_device_request_.sample_rate;
            req.buffer_size = c.buffer_size;
            req.active_output_channels = current_device_request_.active_output_channels;
            req.low_latency = current_device_request_.low_latency;
            const int prev_sr = clock_ ? clock_->sample_rate() : 0;
            auto* callback = mixer_ ? static_cast<AudioRenderCallback*>(mixer_.get())
                                    : static_cast<AudioRenderCallback*>(silent_callback_.get());
            auto r = device_manager_->open_device(req, callback);
            if (r.is_ok()) {
                current_device_request_ = req;
                if (clock_ && device_manager_->actual_sample_rate() > 0)
                    clock_->set_sample_rate(device_manager_->actual_sample_rate());
                (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                // Buffer-size change rarely affects SR but devices can
                // renegotiate it; handle SR-change identically to SetSampleRate.
                const int new_sr = clock_ ? clock_->sample_rate() : 0;
                if (prev_sr > 0 && new_sr > 0 && new_sr != prev_sr) {
                    rescale_session_for_new_sample_rate(prev_sr);
                    resample_sources_for_new_sample_rate();
                } else if (prearmed_jumps_) {
                    prearmed_jumps_->clear();
                    const int sr = device_manager_->actual_sample_rate() > 0
                        ? device_manager_->actual_sample_rate() : 48000;
                    const int bs = device_manager_->actual_buffer_size() > 0
                        ? device_manager_->actual_buffer_size() : 1024;
                    prearmed_jumps_->prepare(sr, /*channels=*/2, bs * 4);
                    prearm_revision_.fetch_add(1, std::memory_order_relaxed);
                }
            }
            return r;
        }
        else if constexpr (std::is_same_v<T, CmdSetLowLatency>) {
            // Reopen the current endpoint with the new PerformanceMode. No-op on
            // desktop backends (their open_device ignores low_latency), so this
            // is safe to send unconditionally from the control layer; only the
            // Oboe backend acts on it.
            DeviceOpenRequest req = current_device_request_;
            req.low_latency = c.enabled;
            const int prev_sr = clock_ ? clock_->sample_rate() : 0;
            auto* callback = mixer_ ? static_cast<AudioRenderCallback*>(mixer_.get())
                                    : static_cast<AudioRenderCallback*>(silent_callback_.get());
            auto r = device_manager_->open_device(req, callback);
            if (r.is_ok()) {
                current_device_request_ = req;
                if (clock_ && device_manager_->actual_sample_rate() > 0)
                    clock_->set_sample_rate(device_manager_->actual_sample_rate());
                (void)session_generation_.fetch_add(1, std::memory_order_relaxed);
                // The mode switch can renegotiate SR (low-latency picks the
                // device's native rate); handle it exactly like the other
                // device-reopening commands so voice-guide / metronome stay
                // aligned to the running rate.
                const int new_sr = clock_ ? clock_->sample_rate() : 0;
                if (prev_sr > 0 && new_sr > 0 && new_sr != prev_sr) {
                    rescale_session_for_new_sample_rate(prev_sr);
                    resample_sources_for_new_sample_rate();
                } else if (prearmed_jumps_) {
                    prearmed_jumps_->clear();
                    const int sr = device_manager_->actual_sample_rate() > 0
                        ? device_manager_->actual_sample_rate() : 48000;
                    const int bs = device_manager_->actual_buffer_size() > 0
                        ? device_manager_->actual_buffer_size() : 1024;
                    prearmed_jumps_->prepare(sr, /*channels=*/2, bs * 4);
                    prearm_revision_.fetch_add(1, std::memory_order_relaxed);
                }
            }
            return r;
        }
        else if constexpr (std::is_same_v<T, CmdSetOutputSuspended>) {
            if (c.suspended == output_suspended_.load(std::memory_order_relaxed))
                return Result<void>::ok();
            // Never pause under the transport or a sounding pad: the host
            // decides when it is idle, but a Play may have landed since.
            if (c.suspended
                && (clock_->position().state == TransportState::Playing
                    || pad_config_.enabled
                    || (mixer_ && (mixer_->loop_renderer().wants_audio()
                                   || mixer_->one_shot_renderer().wants_audio()
                                   || mixer_->cue_preview().wants_audio())))) {
                return Result<void>::ok();
            }
            auto r = c.suspended ? device_manager_->stop() : device_manager_->start();
            if (!c.suspended && r.is_err()) {
                fprintf(stderr, "[LT_AUDIO] resume failed (%s); reopening device\n",
                        r.error().c_str());
                report_problem("audio device could not resume: " + r.error());
                output_suspended_.store(false, std::memory_order_relaxed);
                return dispatch_command(EngineCommand{CmdReopenOutputDevice{}});
            }
            if (r.is_ok()) {
                output_suspended_.store(c.suspended, std::memory_order_relaxed);
                fprintf(stderr, "[LT_AUDIO] output stream %s\n",
                        c.suspended ? "suspended while idle" : "resumed");
            }
            return r;
        }
        else if constexpr (std::is_same_v<T, CmdRecoverOutputDevice>) {
            // Watchdog retry while the engine runs on the internal fallback
            // clock. Re-dispatch a full SetOutputDevice with the last request
            // so every side effect of a real device change runs too (SR
            // re-negotiation → session rescale + source resample, prearm
            // reset, EvDeviceChanged). Intentionally retries ONLY the
            // configured device: silently hopping to a different endpoint
            // mid-set would surprise a live multi-output rig — if the device
            // is truly gone the user picks a new one in Settings, guided by
            // the "no audio output" badge.
            if (!device_manager_->fallback_active())
                return Result<void>::ok();
            CmdSetOutputDevice retry;
            retry.device_id = current_device_request_.device_id;
            retry.active_channels = current_device_request_.active_output_channels;
            fprintf(stderr,
                    "[LT_AUDIO] RecoverOutputDevice: retrying device_id=\"%s\"\n",
                    retry.device_id.empty() ? "<system default>"
                                            : retry.device_id.c_str());
            return dispatch_command(EngineCommand{std::move(retry)});
        }
        else if constexpr (std::is_same_v<T, CmdReopenOutputDevice>) {
            // Same request, fresh stream: the idempotency guard in
            // CmdSetOutputDevice would otherwise skip a concrete device id
            // that still looks open.
            CmdSetOutputDevice reopen;
            reopen.device_id = current_device_request_.device_id;
            reopen.active_channels = current_device_request_.active_output_channels;
            fprintf(stderr, "[LT_AUDIO] ReopenOutputDevice: device_id=\"%s\"\n",
                    reopen.device_id.empty() ? "<system default>"
                                             : reopen.device_id.c_str());
            force_device_reopen_ = true;
            auto r = dispatch_command(EngineCommand{std::move(reopen)});
            force_device_reopen_ = false;
            return r;
        }
        else if constexpr (std::is_same_v<T, CmdReleaseOutputDevice>) {
            return device_manager_->close_device();
        }
        else {
            // Track gain/mute/solo, pitch, scheduler jumps — handled in later phases.
            return Result<void>::ok();
        }
    }, cmd);
}

void EngineImpl::push_event(EngineEvent ev) {
    event_queue_->push(event_to_json(ev));
}

} // namespace lt
