#include <lt_engine/render/mixer.h>
#include <lt_engine/core/denormals.h>
#include <lt_engine/core/audio_thread_context.h>
#include <lt_engine/render/mix_math.h>
#include <lt_engine/devices/device_channel_layout.h>
#include <lt_engine/debug/logging.h>
#include <lt_engine/diagnostics/rt_guard.h>
#include <lt_engine/diagnostics/callback_budget.h>
#include <lt_engine/render/fade_processor.h>
#include <lt_engine/render/region_envelope.h>
#include <lt_engine/render/pitch_resolution.h>
#include <lt_engine/pitch/bungee_voice_manager.h>
#include <algorithm>
#include <array>
#include <chrono>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <limits>
#include <string>
#include <string_view>
#include <thread>

namespace lt {

namespace {
// Counts a render() call for prepare_render_resources. The fence pairs with
// the one there (store renderer_count_, fence, load renders_in_flight_): either
// the control thread sees this render, or this render sees the new count.
struct RenderInFlight {
    std::atomic<int>& count;
    explicit RenderInFlight(std::atomic<int>& c) noexcept : count(c) {
        count.fetch_add(1, std::memory_order_relaxed);
        std::atomic_thread_fence(std::memory_order_seq_cst);
    }
    ~RenderInFlight() { count.fetch_sub(1, std::memory_order_release); }
    RenderInFlight(const RenderInFlight&) = delete;
    RenderInFlight& operator=(const RenderInFlight&) = delete;
};
} // namespace


#if defined(LT_ENGINE_TEST_HOOKS)
void Mixer::force_control_count_zero_for_test() noexcept {
    control_count_.store(0, std::memory_order_release);
}
#endif

namespace {

// Release measurements and acceptance criteria:
// docs/plans/completed/audio-engine-performance/README.md. Keep the existing threshold
// until modest hardware is measured.
constexpr int kMinCostlyTracksForParallelRender = 8;

bool block_has_enough_costly_tracks(const Song& song, Frame timeline_frame,
                                    int block_frames, int threshold) noexcept {
    int costly_tracks = 0;
    const Frame block_end = timeline_frame + static_cast<Frame>(block_frames);

    for (const Track& track : song.tracks) {
        if (track.kind == TrackKind::Folder) continue;

        bool costly = false;
        for (const Clip& clip : track.clips) {
            const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
            if (timeline_frame >= clip_end || block_end <= clip.timeline_start_frame)
                continue;
            if (resolve_pitch_render_decision(track, clip, song, timeline_frame).path
                != ClipPathKind::Direct) {
                costly = true;
                break;
            }
        }

        if (costly && ++costly_tracks >= threshold) return true;
    }
    return false;
}

#if defined(LT_ENGINE_TEST_HOOKS)
#endif

void atomic_max_relaxed(std::atomic<float>& target, float value) noexcept {
    float current = target.load(std::memory_order_relaxed);
    while (current < value && !target.compare_exchange_weak(
               current, value, std::memory_order_relaxed, std::memory_order_relaxed)) {}
}

struct TrackMeterReading {
    float peak_l = 0.f, peak_r = 0.f;
    float rms_l = 0.f, rms_r = 0.f;
    // The block holds NaN/Inf. Found for free: the RMS sums already touch
    // every sample, and a NaN or Inf makes them non-finite (squares are summed
    // in double, so no real float sample can overflow them).
    bool non_finite = false;
};

// Medidor de pista en el punto que pide `mode` (ver TrackMeterMode en
// mixer.h). La rampa de paneo es la misma, muestra a muestra, que la de la
// fase B, asi que en PostPan/PostFader el medidor muestra exactamente lo que
// se mezcla.
//
// `fader_gain` es el fader PROPIO de la pista en este bloque: volumen x mute x
// solo, sin las carpetas padre (esas van en el medidor de la carpeta). Es
// constante en el bloque, asi que escala pico y RMS sin tocar el bucle; solo
// cuenta en PostFader. Mide los objetivos, no la rampa de 10 ms: un medidor no
// necesita esa precision y asi una pista muteada marca 0 en el acto.
TrackMeterReading measure_track(const float* mix_l, const float* mix_r,
                                int num_frames, float start_pan, float end_pan,
                                TrackChannelMode channel_mode, TrackMeterMode mode,
                                float fader_gain) noexcept {
    TrackMeterReading out;
    if (mode == TrackMeterMode::PostFader && fader_gain <= 0.0f) {
        // The meter loop is skipped, but a muted track still reaches phase B
        // (NaN * 0 is NaN), so scan it explicitly. Costs what the skipped loop
        // would have.
        out.non_finite = has_non_finite(mix_l, num_frames) || has_non_finite(mix_r, num_frames);
        return out;
    }
    const bool raw = mode == TrackMeterMode::PreFader;
    double sum_l = 0.0, sum_r = 0.0;
    for (int f = 0; f < num_frames; ++f) {
        float l = mix_l[f];
        float r = mix_r[f];
        if (!raw) {
            const float t = static_cast<float>(f + 1) / static_cast<float>(std::max(1, num_frames));
            const float pan = clamp_pan(start_pan + (end_pan - start_pan) * t);
            place_track_source(channel_mode, l, r);
            l *= pan_left_gain(pan);
            r *= pan_right_gain(pan);
        }
        out.peak_l = std::max(out.peak_l, std::abs(l));
        out.peak_r = std::max(out.peak_r, std::abs(r));
        sum_l += static_cast<double>(l) * l;
        sum_r += static_cast<double>(r) * r;
    }
    if (!std::isfinite(sum_l + sum_r)) {
        out.non_finite = true;
        return out;
    }
    out.rms_l = static_cast<float>(std::sqrt(sum_l / std::max(1, num_frames)));
    out.rms_r = static_cast<float>(std::sqrt(sum_r / std::max(1, num_frames)));
    if (mode == TrackMeterMode::PostFader) {
        out.peak_l *= fader_gain;
        out.peak_r *= fader_gain;
        out.rms_l *= fader_gain;
        out.rms_r *= fader_gain;
    }
    return out;
}

// Fader propio de la pista para el medidor PostFader: su volumen y su mute
// (no los de sus carpetas) por la ganancia de solo, que ya tiene en cuenta la
// jerarquia (una pista dentro de una carpeta en solo sigue sonando).
float track_meter_fader_gain(float own_gain, bool own_mute, float target_solo_gain) noexcept {
    if (own_mute) return 0.0f;
    return std::max(0.0f, own_gain) * target_solo_gain;
}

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

void jump_debug_log(const char* fmt, ...) {
    if (!jump_debug_enabled()) return;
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

std::string_view normalize_audio_route(std::string_view route) noexcept {
    while (!route.empty() && std::isspace(static_cast<unsigned char>(route.front())) != 0)
        route.remove_prefix(1);
    while (!route.empty() && std::isspace(static_cast<unsigned char>(route.back())) != 0)
        route.remove_suffix(1);
    return route;
}

bool route_equals(std::string_view value, std::string_view expected) noexcept {
    if (value.size() != expected.size()) return false;
    for (std::size_t i = 0; i < value.size(); ++i)
        if (static_cast<char>(std::tolower(static_cast<unsigned char>(value[i]))) != expected[i]) return false;
    return true;
}

bool route_starts_with(std::string_view value, std::string_view prefix) noexcept {
    return value.size() >= prefix.size() && route_equals(value.substr(0, prefix.size()), prefix);
}

const Track* find_track_in_song(const Song& song, const Id& track_id) {
    auto it = std::find_if(song.tracks.begin(), song.tracks.end(), [&](const Track& track) {
        return track.id == track_id;
    });
    return it == song.tracks.end() ? nullptr : &(*it);
}

std::string_view resolve_effective_audio_route(const Track& track, const Song& song) noexcept {
    const Track* current = &track;
    int depth = 0;

    while (current && depth < 8) {
        const std::string_view route = normalize_audio_route(current->audio_to);
        if (!route.empty() && !route_equals(route, "inherit"))
            return route;

        if (current->parent_track_id.empty())
            break;

        const Track* parent = find_track_in_song(song, current->parent_track_id);
        if (!parent || parent->kind != TrackKind::Folder)
            break;

        current = parent;
        ++depth;
    }

    return "master";
}

void route_channels(std::string_view audio_to, int available_channels,
                    const int* active_output_channels, int active_output_channel_count,
                    int& left_channel, int& right_channel) noexcept {
    const int channels = std::max(1, available_channels);
    const std::string_view normalized = normalize_audio_route(audio_to);
    auto stereo_pair = [channels, &left_channel, &right_channel](int start) {
        left_channel = std::max(0, std::min(start, channels - 1));
        right_channel = std::max(0, std::min(left_channel + 1, channels - 1));
    };

    if (normalized.empty() || route_equals(normalized, "master") || route_equals(normalized, "main"))
        return stereo_pair(0);
    if (route_equals(normalized, "monitor"))
        return stereo_pair(channels >= 4 ? 2 : 0);

    bool ext_zero_based = route_starts_with(normalized, "ext:");
    std::string_view numeric = normalized;
    for (const auto prefix : { std::string_view("ext:"), std::string_view("hardware:"), std::string_view("out_"), std::string_view("out ") }) {
        if (route_starts_with(normalized, prefix)) {
            numeric = normalized.substr(prefix.size());
            break;
        }
    }
    if (route_starts_with(numeric, "out"))
        numeric = numeric.substr(3);
    int found = 0;
    auto add_channel = [&](int parsed) {
        const int physical = ext_zero_based ? parsed : parsed - 1;
        const int callback_slot = device_layout::callback_channel_for_physical(
            physical, active_output_channels, active_output_channel_count, channels);
        if (callback_slot >= 0 && found < 2) {
            if (found++ == 0) left_channel = callback_slot;
            else right_channel = callback_slot;
        }
    };
    auto parse = [](std::string_view value, int& out) noexcept {
        if (value.empty()) return false;
        int n = 0;
        for (char c : value) {
            if (c < '0' || c > '9') return false;
            n = n * 10 + (c - '0');
        }
        out = n;
        return true;
    };
    const auto dash = numeric.find('-');
    int start = 0, end = 0;
    if (dash != std::string_view::npos && parse(numeric.substr(0, dash), start)
        && parse(numeric.substr(dash + 1), end) && end >= start) {
        for (int ch = start; ch <= end && found < 2; ++ch) add_channel(ch);
    } else if (parse(numeric, start)) {
        add_channel(start);
    }
    if (found == 0) stereo_pair(0);
    else if (found == 1) right_channel = -1;
}

} // namespace

#if defined(LT_ENGINE_TEST_HOOKS)
std::pair<int, int> Mixer::route_channels_for_test(std::string_view route,
                                                    int available_channels,
                                                    const int* active_channels,
                                                    int active_count) noexcept {
    int left = 0;
    int right = -1;
    route_channels(route, available_channels, active_channels, active_count, left, right);
    return {left, right};
}

void Mixer::accumulate_folder_meter_for_test(int meter_index, float value) noexcept {
    if (meter_index < 0 || static_cast<std::size_t>(meter_index) >= track_meters_.size()) return;
    atomic_max_relaxed(track_meters_[static_cast<std::size_t>(meter_index)]->left_peak, value);
}


float Mixer::folder_meter_peak_for_test(int meter_index) const noexcept {
    if (meter_index < 0 || static_cast<std::size_t>(meter_index) >= track_meters_.size()) return 0.0f;
    return track_meters_[static_cast<std::size_t>(meter_index)]->left_peak.load(std::memory_order_relaxed);
}
#endif

Mixer::Mixer(const Session*       session,
             const SourceManager* sources,
             TransportClock*      clock,
             JumpScheduler*       scheduler)
    : session_(session ? std::make_shared<Session>(*session) : nullptr)
    , sources_(sources)
    , clock_(clock)
    , scheduler_(scheduler)
{
    rebuild_control_slots(load_session(), false);
    rebuild_eq_table(load_session(), false);
    prepare_render_resources(kMaxBlockFrames);
}

Mixer::Mixer(std::shared_ptr<const Session> session,
             const SourceManager* sources,
             TransportClock* clock,
             JumpScheduler* scheduler)
    : session_(std::move(session))
    , sources_(sources)
    , clock_(clock)
    , scheduler_(scheduler)
{
    rebuild_control_slots(load_session(), false);
    rebuild_eq_table(load_session(), false);
    prepare_render_resources(kMaxBlockFrames);
}

void Mixer::set_active_output_channels(const std::vector<int>& channels) noexcept {
    std::lock_guard<std::mutex> lock(output_layout_mutex_);
    device_output_channels_ = channels;
    if (device_output_channels_.size() > static_cast<std::size_t>(kMaxOutputChannels))
        device_output_channels_.resize(static_cast<std::size_t>(kMaxOutputChannels));
    publish_output_layout_locked();
}

void Mixer::set_bus_outputs(device_layout::BusOutputPair master,
                            device_layout::BusOutputPair monitor) noexcept {
    std::lock_guard<std::mutex> lock(output_layout_mutex_);
    const auto same = [](device_layout::BusOutputPair a, device_layout::BusOutputPair b) {
        return a.left == b.left && a.right == b.right;
    };
    // Every settings change resends this: do not cost it a silent block.
    if (same(master, master_output_) && same(monitor, monitor_output_))
        return;
    master_output_ = master;
    monitor_output_ = monitor;
    // The device may be playing: a block must see the old layout or the new
    // one, never the old track routes over the new slot order.
    if (!begin_pool_resize())
        lt_debug_log("mixer: el hilo de audio no solto el bloque al cambiar las salidas");
    publish_output_layout_locked();
    end_pool_resize();
}

void Mixer::publish_output_layout_locked() noexcept {
    const std::vector<int> order = device_layout::slot_order_for_buses(
        device_output_channels_, master_output_, monitor_output_);
    std::vector<int> channels;
    channels.reserve(order.size());
    for (const int source : order)
        channels.push_back(device_output_channels_[static_cast<std::size_t>(source)]);
    const int count = std::min(static_cast<int>(channels.size()), kMaxOutputChannels);
    const int old_control_count = std::clamp(control_count_.load(std::memory_order_acquire), 0,
                                             static_cast<int>(controls_.size()));
    std::array<int, kMaxOutputChannels> active{};
    for (int slot = 0; slot < count; ++slot)
        active[static_cast<std::size_t>(slot)] = channels[static_cast<std::size_t>(slot)];
    control_count_.store(0, std::memory_order_release);
    active_output_channel_count_.store(0, std::memory_order_release);
    for (int slot = 0; slot < count; ++slot) {
        active_output_channels_[static_cast<std::size_t>(slot)].store(
            channels[static_cast<std::size_t>(slot)], std::memory_order_relaxed);
        active_slot_sources_[static_cast<std::size_t>(slot)].store(
            order[static_cast<std::size_t>(slot)], std::memory_order_relaxed);
    }
    recalculate_control_routing(load_session(), active.data(), count, old_control_count);
    active_output_channel_count_.store(count, std::memory_order_release);
    control_count_.store(old_control_count, std::memory_order_release);
}

void Mixer::recalculate_control_routing(const std::shared_ptr<const Session>& session,
                                        const int* active_output_channels,
                                        int active_output_channel_count,
                                        int control_count) noexcept {
    const int active_count = std::clamp(active_output_channel_count, 0, kMaxOutputChannels);
    const int bounded_control_count = std::clamp(control_count, 0, static_cast<int>(controls_.size()));
    const int available = std::max(1, active_count);
    if (!session) return;
    for (const auto& song : session->songs) {
        for (const auto& track : song.tracks) {
            int index = -1;
            for (int i = 0; i < bounded_control_count; ++i) {
                if (controls_[static_cast<std::size_t>(i)]->initialized
                    && controls_[static_cast<std::size_t>(i)]->track_id == track.id) {
                    index = i;
                    break;
                }
            }
            if (index < 0) continue;
            auto& slot = *controls_[static_cast<std::size_t>(index)];
            route_channels(resolve_effective_audio_route(track, song), available,
                           active_output_channels, active_count, slot.route_left_channel,
                           slot.route_right_channel);
        }
    }
}

std::shared_ptr<const Session> Mixer::load_session() const noexcept {
#if !defined(_MSC_VER)
    return std::atomic_load_explicit(&session_, std::memory_order_acquire);
#else
    return session_.load(std::memory_order_acquire);
#endif
}

void Mixer::store_session(std::shared_ptr<const Session> session) noexcept {
#if !defined(_MSC_VER)
    auto previous = std::atomic_exchange_explicit(&session_, std::move(session),
                                                  std::memory_order_acq_rel);
#else
    auto previous = session_.exchange(std::move(session), std::memory_order_acq_rel);
#endif
    retire_session(std::move(previous));
}

void Mixer::retire_session(std::shared_ptr<const Session> previous) noexcept {
    // Runs on the control thread. A retired session is no longer published, so
    // nothing can take a new reference to it: once use_count() reads 1, the
    // list is its only owner and it is safe to free it HERE. One the audio
    // thread still holds (count > 1) waits for the next swap.
    std::lock_guard lock(retired_sessions_mtx_);
    std::erase_if(retired_sessions_,
                  [](const std::shared_ptr<const Session>& s) { return s.use_count() == 1; });
    if (previous && previous.use_count() > 1) {
        try {
            retired_sessions_.push_back(std::move(previous));
        } catch (...) {
            // Out of memory: fall back to the old behaviour for this one.
        }
    }
}

bool Mixer::any_solo_active_in_slots() const noexcept {
    const int count = std::clamp(control_count_.load(std::memory_order_acquire), 0,
                                 static_cast<int>(controls_.size()));
    for (int i = 0; i < count; ++i) {
        if (controls_[static_cast<std::size_t>(i)]->initialized
            && controls_[static_cast<std::size_t>(i)]->solo.load(std::memory_order_relaxed))
            return true;
    }
    return false;
}

Mixer::TrackControlState* Mixer::control_for_track(const Id& track_id) noexcept {
    const int count = std::clamp(control_count_.load(std::memory_order_acquire), 0,
                                 static_cast<int>(controls_.size()));
    for (int i = 0; i < count; ++i) {
        if (controls_[static_cast<std::size_t>(i)]->initialized
            && controls_[static_cast<std::size_t>(i)]->track_id == track_id)
            return controls_[static_cast<std::size_t>(i)].get();
    }
    return nullptr;
}

const Mixer::TrackControlState* Mixer::control_for_track(const Id& track_id) const noexcept {
    const int count = std::clamp(control_count_.load(std::memory_order_acquire), 0,
                                 static_cast<int>(controls_.size()));
    for (int i = 0; i < count; ++i) {
        if (controls_[static_cast<std::size_t>(i)]->initialized
            && controls_[static_cast<std::size_t>(i)]->track_id == track_id)
            return controls_[static_cast<std::size_t>(i)].get();
    }
    return nullptr;
}

int Mixer::control_index_for_track(const Id& track_id) const noexcept {
    control_index_lookup_count_.fetch_add(1, std::memory_order_relaxed);
    if (track_id.empty()) return -1;
    const int count = std::clamp(control_count_.load(std::memory_order_acquire), 0,
                                 static_cast<int>(controls_.size()));
    for (int i = 0; i < count; ++i) {
        if (controls_[static_cast<std::size_t>(i)]->initialized
            && controls_[static_cast<std::size_t>(i)]->track_id == track_id)
            return i;
    }
    return -1;
}

Mixer::EffectiveControls Mixer::effective_controls_from_session(
        const Song& song, const Track& track, bool solo_active) const noexcept {
    // Mirror of compute_effective_controls for a track that has no control
    // slot. The chain is walked through the session (which is what still knows
    // the parent/child structure), but each ancestor's values come from its own
    // control slot when it has one.
    //
    // The previous code read only the track's own gain/pan/mute/solo, dropping
    // everything inherited from folders. The solo case was the damaging one:
    // solo eligibility is inherited, so a child of a soloed folder has
    // solo=false on itself and was muted the moment any solo was active — while
    // the metronome and voice guide, mixed after the track loop and independent
    // of control slots, kept sounding. That is the reported symptom:
    // "everything is muted, audio only returns at a marker with the count-in".
    float eff_gain  = 1.0f;
    float eff_pan   = 0.0f;
    bool  eff_muted = false;
    bool  eligible  = false;

    const Track* current = &track;
    int depth = 0;
    while (current && depth < kMaxFolderDepth) {
        // Prefer the live control slot for each ancestor: set_track_gain /
        // _mute / _solo write the slot table, not the session, so a folder the
        // user soloed at runtime still has solo=false in the session. Reading
        // only the session here is what silenced children of a soloed folder.
        const TrackControlState* slot = control_for_track(current->id);
        if (slot) {
            eff_gain *= slot->gain.load(std::memory_order_relaxed);
            eff_pan   = clamp_pan(eff_pan + slot->pan.load(std::memory_order_relaxed));
            if (slot->mute.load(std::memory_order_relaxed)) eff_muted = true;
            if (slot->solo.load(std::memory_order_relaxed)) eligible = true;
        } else {
            eff_gain *= current->gain;
            eff_pan   = clamp_pan(eff_pan + current->pan);
            if (current->mute) eff_muted = true;
            if (current->solo) eligible = true;
        }

        if (current->parent_track_id.empty()) break;
        const Track* parent = nullptr;
        for (const auto& candidate : song.tracks) {
            if (candidate.id == current->parent_track_id) {
                parent = &candidate;
                break;
            }
        }
        current = parent;
        ++depth;
    }

    const float target_solo_gain = (solo_active && !eligible) ? 0.0f : 1.0f;
    return { eff_gain, eff_pan, eff_muted, target_solo_gain };
}

bool Mixer::is_solo_eligible(int slot_index) const noexcept {
    // Walk parent chain: eligible if any ancestor or self is soloed.
    int depth = 0;
    int idx = slot_index;
    while (idx >= 0 && idx < static_cast<int>(controls_.size()) && depth < kMaxFolderDepth) {
        if (controls_[static_cast<std::size_t>(idx)]->solo.load(std::memory_order_relaxed))
            return true;
        idx = controls_[static_cast<std::size_t>(idx)]->parent_control_index;
        ++depth;
    }
    return false;
}

Mixer::EffectiveControls Mixer::compute_effective_controls(int slot_index, bool solo_active) const noexcept {
    float eff_gain = 1.0f;
    float eff_pan  = 0.0f;
    bool  eff_muted = false;

    // Walk the parent chain (bounded).
    int depth = 0;
    int idx = slot_index;
    while (idx >= 0 && idx < static_cast<int>(controls_.size()) && depth < kMaxFolderDepth) {
        const auto& slot = *controls_[static_cast<std::size_t>(idx)];
        eff_gain  *= slot.gain.load(std::memory_order_relaxed);
        eff_pan    = clamp_pan(eff_pan + slot.pan.load(std::memory_order_relaxed));
        if (slot.mute.load(std::memory_order_relaxed)) eff_muted = true;
        idx = slot.parent_control_index;
        ++depth;
    }

    const float target_solo_gain = (solo_active && !is_solo_eligible(slot_index)) ? 0.0f : 1.0f;
    return { eff_gain, eff_pan, eff_muted, target_solo_gain };
}

void Mixer::rebuild_control_slots(std::shared_ptr<const Session> session, bool preserve_realtime_state) {
    // Total slots this session needs, across every song.
    std::size_t needed = 0;
    if (session) {
        for (const auto& song : session->songs)
            needed += song.tracks.size();
    }
    needed = std::max<std::size_t>(needed, kInitialControlSlots);

    // Capture one coherent active-output snapshot for the whole table. The
    // table remains unpublished until every route has been derived from it.
    std::array<int, kMaxOutputChannels> active_channels{};
    const int active_count = std::clamp(active_output_channel_count_.load(std::memory_order_acquire), 0, kMaxOutputChannels);
    for (int i = 0; i < active_count; ++i)
        active_channels[static_cast<std::size_t>(i)] = active_output_channels_[static_cast<std::size_t>(i)].load(std::memory_order_relaxed);

    std::vector<std::unique_ptr<TrackControlState>> next;
    try {
        next.reserve(needed);
        while (next.size() < needed)
            next.push_back(std::make_unique<TrackControlState>());
    } catch (...) {
        // Out of memory: fall back to whatever capacity we already have. The
        // loop below bounds itself by that, so surplus tracks keep their
        // baked-in gain via fallback_control_ instead of crashing.
    }

    // How many slots were live before this rebuild. preserve_realtime_state
    // looks up the previous values below, and control_for_track bounds its scan
    // by control_count_ — which is about to become 0 — so capture it first.
    const std::size_t previous_count = static_cast<std::size_t>(
        std::clamp(control_count_.load(std::memory_order_acquire), 0,
                   static_cast<int>(controls_.size())));

    // Growing controls_ reallocates its buffer, so the audio thread must not be
    // scanning it. Publishing 0 first (release) makes every audio-thread lookup
    // bail out immediately and use fallback_control_, exactly as it already does
    // for the in-place rewrite below — see the long note further down. The
    // pre-existing code could grow nothing, so this store used to sit after the
    // sizing; it has to happen before any reallocation.
    control_count_.store(0, std::memory_order_release);
    // A block already past that check is still reading controls_ and the
    // renderer->slot maps rewritten below: keep new blocks out until the
    // rebuild is published and wait for that one (see pool_resizing_).
    if (!begin_pool_resize())
        lt_debug_log("mixer: el hilo de audio no solto el bloque al rehacer los controles");

    try {
        while (controls_.size() < needed)
            controls_.push_back(std::make_unique<TrackControlState>());
    } catch (...) {
        // As above: keep the capacity we already had.
    }
    const std::size_t capacity = std::min(next.size(), controls_.size());

    // Same job as control_for_track, but scanning the slots that were live
    // before control_count_ was zeroed above. Using control_for_track here would
    // now always miss and silently reset every fader on a session swap.
    const auto previous_control_for = [&](const Id& track_id) -> const TrackControlState* {
        for (std::size_t i = 0; i < previous_count; ++i) {
            if (controls_[i]->initialized && controls_[i]->track_id == track_id)
                return controls_[i].get();
        }
        return nullptr;
    };

    int count = 0;
    if (session) {
        for (const auto& song : session->songs) {
            for (const auto& track : song.tracks) {
                if (static_cast<std::size_t>(count) >= capacity)
                    break;
                auto& slot = *next[static_cast<std::size_t>(count)];
                const auto* previous = preserve_realtime_state ? previous_control_for(track.id) : nullptr;
                slot.track_id       = track.id;
                slot.parent_track_id = track.parent_track_id;
                slot.is_folder      = (track.kind == TrackKind::Folder);
                // parent_control_index resolved in second pass below.
                slot.parent_control_index = -1;
                route_channels(resolve_effective_audio_route(track, song), std::max(1, active_count),
                               active_channels.data(), active_count, slot.route_left_channel, slot.route_right_channel);
                slot.gain.store(previous ? previous->gain.load(std::memory_order_relaxed) : track.gain,
                                std::memory_order_relaxed);
                slot.pan.store(previous ? previous->pan.load(std::memory_order_relaxed)
                                        : std::clamp(track.pan, -1.0f, 1.0f),
                               std::memory_order_relaxed);
                slot.mute.store(previous ? previous->mute.load(std::memory_order_relaxed) : track.mute,
                                std::memory_order_relaxed);
                slot.solo.store(previous ? previous->solo.load(std::memory_order_relaxed) : track.solo,
                                std::memory_order_relaxed);
                slot.current_gain = previous ? previous->current_gain : track.gain;
                slot.current_pan = previous ? previous->current_pan : std::clamp(track.pan, -1.0f, 1.0f);
                slot.current_mute_gain = previous ? previous->current_mute_gain : (track.mute ? 0.0f : 1.0f);
                slot.current_solo_gain = previous ? previous->current_solo_gain : 1.0f;
                slot.initialized = true;
                ++count;
            }
        }
    }

    // count=0 was already published (release) above, BEFORE both the growth and
    // the in-place mutation below. The audio thread's lookups
    // (control_index_for_track / control_for_track / any_solo_active_in_slots)
    // all bound their scan by control_count_ with acquire, so while it reads 0
    // they skip every slot and fall back to fallback_control_ — which
    // render_timeline_span fills from the live track's own gain/pan/mute/solo.
    // So during the rebuild a track still plays with its correct values instead
    // of the audio thread reading a track_id (std::string) mid-move or a
    // half-resolved parent_control_index. This is what removes the
    // import-while-playing click: set_session used to mutate controls_ in place
    // while the callback was actively scanning it. The window is a few hundred ns
    // (a handful of string moves), well under one audio block.

    // Copy next into controls_ so control_index_for_track can find them.
    for (std::size_t i = 0; i < capacity; ++i) {
        auto& dst = *controls_[i];
        auto& src = *next[i];
        dst.track_id       = std::move(src.track_id);
        dst.parent_track_id = std::move(src.parent_track_id);
        dst.is_folder      = src.is_folder;
        dst.parent_control_index = src.parent_control_index;
        dst.route_left_channel = src.route_left_channel;
        dst.route_right_channel = src.route_right_channel;
        dst.gain.store(src.gain.load(std::memory_order_relaxed), std::memory_order_relaxed);
        dst.pan.store(src.pan.load(std::memory_order_relaxed), std::memory_order_relaxed);
        dst.mute.store(src.mute.load(std::memory_order_relaxed), std::memory_order_relaxed);
        dst.solo.store(src.solo.load(std::memory_order_relaxed), std::memory_order_relaxed);
        dst.current_gain = src.current_gain;
        dst.current_pan = src.current_pan;
        dst.current_mute_gain = src.current_mute_gain;
        dst.current_solo_gain = src.current_solo_gain;
        dst.initialized = src.initialized;
    }

    // Resolve parent_control_index BEFORE publishing the new count, scanning the
    // freshly written slots directly (control_index_for_track can't be used here:
    // it bounds its scan by control_count_, which is still 0). Doing this before
    // the release-store means the audio thread never sees a published slot with a
    // stale/half-resolved parent index.
    for (int i = 0; i < count; ++i) {
        auto& slot = *controls_[static_cast<std::size_t>(i)];
        slot.parent_control_index = -1;
        if (slot.parent_track_id.empty())
            continue;
        for (int j = 0; j < count; ++j) {
            if (controls_[static_cast<std::size_t>(j)]->initialized
                && controls_[static_cast<std::size_t>(j)]->track_id == slot.parent_track_id) {
                slot.parent_control_index = j;
                break;
            }
        }
    }

    // Publish the fully-built table in one release store. Audio-thread readers
    // acquire control_count_, so they see every slot's track_id and resolved
    // parent index consistently — or 0 (fallback) during the rebuild, never a
    // half-written state.
    // Build renderer-local indices while publication is still blocked.  The
    // renderer pool is reused per song, therefore the tables are flattened and
    // carry one offset per song.
    control_slot_for_renderer_.clear();
    ancestor_meter_indices_for_renderer_.clear();
    renderer_song_offsets_.clear();
    if (session) {
        std::size_t flat = 0;
        for (const auto& song : session->songs) {
            renderer_song_offsets_.push_back(static_cast<int>(flat));
            for (std::size_t ti = 0; ti < song.tracks.size(); ++ti, ++flat) {
                int slot_index = -1;
                for (int j = 0; j < count; ++j) {
                    if (controls_[static_cast<std::size_t>(j)]->initialized
                        && controls_[static_cast<std::size_t>(j)]->track_id == song.tracks[ti].id) {
                        slot_index = j;
                        break;
                    }
                }
                control_slot_for_renderer_.push_back(slot_index);
                std::array<int, kMaxFolderDepth> ancestors{};
                ancestors.fill(-1);
                const Track* current = &song.tracks[ti];
                int depth = 0;
                while (current && !current->parent_track_id.empty() && depth < kMaxFolderDepth) {
                    int parent_index = -1;
                    for (std::size_t pi = 0; pi < song.tracks.size(); ++pi) {
                        if (song.tracks[pi].id == current->parent_track_id) {
                            if (song.tracks[pi].kind == TrackKind::Folder)
                                parent_index = static_cast<int>(pi);
                            current = parent_index >= 0 ? &song.tracks[pi] : nullptr;
                            break;
                        }
                    }
                    if (parent_index < 0) break;
                    ancestors[static_cast<std::size_t>(depth++)] = parent_index;
                }
                ancestor_meter_indices_for_renderer_.push_back(ancestors);
            }
        }
    }
    control_count_.store(count, std::memory_order_release);
    end_pool_resize();
}

void Mixer::render_timeline_span(float** output_channels,
                                 int num_channels,
                                 int num_frames,
                                 int output_offset,
                                 const std::shared_ptr<const Session>& session) noexcept {
    if (num_frames <= 0 || !session || clock_->position().state != TransportState::Playing)
        return;

    const Frame timeline_frame = clock_->position().frame;
    note_crossfade_span(session.get(), timeline_frame, num_frames);
    push_loop_span(output_offset, num_frames, timeline_frame, LoopSpanKind::Playing);
    std::uint64_t rendered_this_block = 0;
    std::uint64_t skipped_this_block = 0;
    // Voz guia "solo en saltos": mientras anuncia un salto programado, las
    // pistas Guide (la guia grabada de la secuencia) se silencian por la misma
    // rampa que el mute. Pasado el salto el destino ya no esta pendiente y
    // vuelven solas.
    const VoiceGuideTarget jump_target = announceable_jump_target(session.get());
    const bool duck_guides = voice_guide_.ducks_guide_tracks(
        session.get(), jump_target, timeline_frame, clock_->sample_rate());

    // Renderer slots available to the audio thread this block. Grown off-thread
    // by prepare_render_resources; never exceed it here.
    const std::size_t renderer_slots =
        static_cast<std::size_t>(std::max(0, renderer_count_.load(std::memory_order_acquire)));

    std::size_t song_index = 0;
    for (const auto& song : session->songs) {
        const std::size_t this_song_index = song_index++;
        if (timeline_frame < song.start_frame || timeline_frame >= song.end_frame)
            continue;

        const bool solo_active = any_solo_active_in_slots();
        // Una lectura por bloque: todas las pistas se miden en el mismo punto.
        const TrackMeterMode meter_mode = track_meter_mode();

        // La fase B se salta las ranuras que la A no marco. Sin este reseteo
        // arrastraria el estado del bloque anterior y una pista saltada seguiria
        // sumando su bus viejo a la salida.
        for (std::size_t ti = 0; ti < renderer_slots && ti < track_block_state_.size(); ++ti) {
            track_block_state_[ti].rendered = false;
            track_block_state_[ti].folder_eq_active = false;
        }

        // -- FASE A: por pista e independiente entre pistas ------------------
        // Tabla de EQ: adquirida aqui y soltada al acabar la fase A.
        const TrackEqTable* eq_table = eq_table_.acquire();
        for (std::size_t ti = 0; ti < song.tracks.size() && ti < renderer_slots; ++ti) {
            const Track& track = song.tracks[ti];

            if (track.kind == TrackKind::Folder) {
                prepare_folder_eq(ti, track, eq_table, num_frames);
                ++skipped_this_block;
                continue;
            }

            const std::size_t map_index = (this_song_index < renderer_song_offsets_.size())
                ? static_cast<std::size_t>(renderer_song_offsets_[this_song_index]) + ti
                : control_slot_for_renderer_.size();
            const bool published_slots = control_count_.load(std::memory_order_acquire) > 0;
            int slot_idx = (published_slots && map_index < control_slot_for_renderer_.size())
                ? control_slot_for_renderer_[map_index]
                : control_index_for_track(track.id);
            TrackControlState* control = (slot_idx >= 0) ? controls_[static_cast<std::size_t>(slot_idx)].get() : nullptr;

            EffectiveControls fallback_eff{};
            if (!control) {
                fallback_eff = effective_controls_from_session(song, track, solo_active);
                fallback_control_.track_id = track.id;
                fallback_control_.parent_track_id = track.parent_track_id;
                fallback_control_.parent_control_index = -1;
                fallback_control_.is_folder = false;
                fallback_control_.gain.store(track.gain, std::memory_order_relaxed);
                fallback_control_.pan.store(std::clamp(track.pan, -1.0f, 1.0f), std::memory_order_relaxed);
                fallback_control_.mute.store(track.mute, std::memory_order_relaxed);
                fallback_control_.solo.store(track.solo, std::memory_order_relaxed);
                fallback_control_.current_gain = fallback_eff.target_gain;
                fallback_control_.current_pan = fallback_eff.target_pan;
                fallback_control_.current_mute_gain = fallback_eff.target_muted ? 0.0f : 1.0f;
                fallback_control_.current_solo_gain = fallback_eff.target_solo_gain;
                fallback_control_.initialized = true;
                control = &fallback_control_;
                slot_idx = -1;
            }

            const EffectiveControls eff = (slot_idx >= 0)
                ? compute_effective_controls(slot_idx, solo_active)
                : fallback_eff;

            const float gain = eff.target_gain;
            const float pan_target = eff.target_pan;
            const float target_mute_gain =
                (eff.target_muted || (duck_guides && track.role == TrackRole::Guide))
                    ? 0.0f : 1.0f;
            const float target_solo_gain = eff.target_solo_gain;

            const float smooth_ms = 10.0f;
            const float coeff = std::clamp(static_cast<float>(num_frames) /
                std::max(1.0f, static_cast<float>(clock_->sample_rate()) * smooth_ms * 0.001f), 0.0f, 1.0f);
            const float start_gain = control->current_gain;
            const float start_pan = control->current_pan;
            const float start_mute_gain = control->current_mute_gain;
            const float start_solo_gain = control->current_solo_gain;
            const float end_gain = start_gain + (gain - start_gain) * coeff;
            const float end_pan = start_pan + (pan_target - start_pan) * coeff;
            const float end_mute_gain = start_mute_gain + (target_mute_gain - start_mute_gain) * coeff;
            const float end_solo_gain = start_solo_gain + (target_solo_gain - start_solo_gain) * coeff;
            control->current_gain = end_gain;
            control->current_pan = end_pan;
            control->current_mute_gain = end_mute_gain;
            control->current_solo_gain = end_solo_gain;
            const bool settled_silent = std::abs(end_gain * end_mute_gain * end_solo_gain) <= 1.0e-6f
                && std::abs(start_gain * start_mute_gain * start_solo_gain) <= 1.0e-6f
                && std::abs(gain * target_mute_gain * target_solo_gain) <= 1.0e-6f;
            if (settled_silent && track.clips.empty()) {
                ++skipped_this_block;
                continue;
            }
            // Plan crossfade (paso 05, D14): modo reducido, pista de la saliente
            // ya en silencio. Sin crossfade (`crossfade_short_` falso) no se evalúa.
            const bool xf_short = crossfade_short_.load(std::memory_order_relaxed);
            const bool xf_solo = crossfade_solo_in_.load(std::memory_order_relaxed);
            if ((xf_short || xf_solo)
                && crossfade_track_is_silent(song, track, timeline_frame, num_frames,
                                             static_cast<Frame>(clock_->sample_rate()) / 2,
                                             xf_short, xf_solo)) {
                ++skipped_this_block;
                continue;
            }

            // Bus propio de esta ranura: es lo que permite que la fase A sea
            // independiente entre pistas.
            TrackBusSlot& bus = *track_buses_[ti];
            float* mix_l = bus.left.data();
            float* mix_r = bus.right.data();
            float* bus_channels[2] = { mix_l, mix_r };
            std::fill(mix_l, mix_l + num_frames, 0.f);
            std::fill(mix_r, mix_r + num_frames, 0.f);

            // gain_override=1.0f: the mixer applies track gain/pan/mute itself
            // below, so we neutralize them here WITHOUT copying the Track (that
            // per-block heap allocation contended the global allocator lock with
            // import-time allocations and stalled the audio thread).
            renderers_[ti]->render(track, timeline_frame, num_frames,
                                   bus_channels, 2, *sources_, bungee_voices_,
                                   clock_->sample_rate(), 0, &song,
                                   /*track_is_silent=*/settled_silent,
                                   /*track_gain_override=*/1.0f,
                                   crossfade_short_.load(std::memory_order_relaxed),
                                   static_cast<Frame>(clock_->sample_rate()) / 2,
                                   crossfade_solo_in_.load(std::memory_order_relaxed));
            ++rendered_this_block;
            // EQ antes de medir y del fader: es un inserto de canal (D4).
            process_track_eq(bus, track, eq_table, mix_l, mix_r, num_frames, settled_silent);

            TrackMeterReading meter = measure_track(
                mix_l, mix_r, num_frames, start_pan, end_pan, track.channel_mode,
                meter_mode,
                track_meter_fader_gain(control->gain.load(std::memory_order_relaxed),
                                       control->mute.load(std::memory_order_relaxed),
                                       target_solo_gain));
            if (meter.non_finite) {
                // A NaN/Inf block from the DSP: silence this track for the block
                // instead of letting it poison the bus, the meters and the device.
                sanitize_non_finite(mix_l, num_frames);
                sanitize_non_finite(mix_r, num_frames);
                meter = TrackMeterReading{};
                non_finite_track_blocks_.fetch_add(1, std::memory_order_relaxed);
            }
            track_meters_[ti]->left_peak.store(meter.peak_l, std::memory_order_relaxed);
            track_meters_[ti]->right_peak.store(meter.peak_r, std::memory_order_relaxed);
            track_meters_[ti]->left_rms.store(meter.rms_l, std::memory_order_relaxed);
            track_meters_[ti]->right_rms.store(meter.rms_r, std::memory_order_relaxed);

            // Los medidores de CARPETA acumulan entre pistas, asi que no pueden
            // ir aqui: van en la fase B, en orden de ranura. El routing si se
            // resuelve aqui y se guarda, porque depende de `control`, que es
            // estado de esta pista.
            int left_channel = 0;
            int right_channel = -1;
            if (slot_idx >= 0 && active_output_channel_count_.load(std::memory_order_acquire) > 0) {
                left_channel = control->route_left_channel;
                right_channel = control->route_right_channel;
            } else {
                route_channels(resolve_effective_audio_route(track, song), num_channels,
                               render_output_channels_.data(), render_output_channel_count_,
                               left_channel, right_channel);
            }

            TrackBlockState& st = track_block_state_[ti];
            st.rendered         = true;
            st.start_gain       = start_gain;      st.end_gain       = end_gain;
            st.start_pan        = start_pan;       st.end_pan        = end_pan;
            st.start_mute_gain  = start_mute_gain; st.end_mute_gain  = end_mute_gain;
            st.start_solo_gain  = start_solo_gain; st.end_solo_gain  = end_solo_gain;
            st.meter_peak_l     = meter.peak_l;    st.meter_peak_r   = meter.peak_r;
            st.meter_rms_l      = meter.rms_l;     st.meter_rms_r    = meter.rms_r;
            st.left_channel     = left_channel;    st.right_channel  = right_channel;
            st.track            = &track;
            st.map_index        = map_index;
            st.has_ancestor_map =
                published_slots && map_index < ancestor_meter_indices_for_renderer_.size();
            st.meter_mode       = meter_mode;
        }
        eq_table_.end_block();

        // -- FASE B: reduccion, siempre en el director y EN ORDEN ASCENDENTE --
        //
        // El orden es el contrato de bit-exactitud del plan: la suma de
        // flotantes no es asociativa, asi que recorrer las ranuras de menor a
        // mayor hace que la salida sea identica la calcule un hilo o los que
        // sean. No lo cambies "para optimizar".
        bool any_folder_eq = false;
        for (std::size_t ti = 0; ti < song.tracks.size() && ti < renderer_slots; ++ti)
            any_folder_eq = any_folder_eq || track_block_state_[ti].folder_eq_active;
        for (std::size_t ti = 0; ti < song.tracks.size() && ti < renderer_slots; ++ti) {
            TrackBlockState& st = track_block_state_[ti];
            if (!st.rendered) continue;

            const Track& track = *st.track;
            const float* mix_l = track_buses_[ti]->left.data();
            const float* mix_r = track_buses_[ti]->right.data();
            // Hija de una carpeta con EQ (E9): suma en el bus de la carpeta.
            float* folder_l = nullptr;
            float* folder_r = nullptr;
            if (any_folder_eq) {
                const int folder = folder_eq_destination(song, ti, renderer_slots);
                if (folder >= 0) {
                    TrackBlockState& fst = track_block_state_[static_cast<std::size_t>(folder)];
                    if (!fst.folder_bus_used) {
                        fst.folder_bus_used = true;
                        fst.folder_left_channel = st.left_channel;
                        fst.folder_right_channel = st.right_channel;
                    }
                    folder_l = track_buses_[static_cast<std::size_t>(folder)]->left.data();
                    folder_r = track_buses_[static_cast<std::size_t>(folder)]->right.data();
                }
            }

            update_ancestor_folder_meters(
                song, track, st.meter_peak_l, st.meter_peak_r, st.meter_rms_l, st.meter_rms_r,
                st.has_ancestor_map
                    ? &ancestor_meter_indices_for_renderer_[st.map_index] : nullptr,
                st.meter_mode == TrackMeterMode::PostFader, st.map_index - ti);

            const float start_gain = st.start_gain, end_gain = st.end_gain;
            const float start_pan = st.start_pan, end_pan = st.end_pan;
            const float start_mute_gain = st.start_mute_gain, end_mute_gain = st.end_mute_gain;
            const float start_solo_gain = st.start_solo_gain, end_solo_gain = st.end_solo_gain;
            const int   left_channel = st.left_channel, right_channel = st.right_channel;
            // Pista sumada a mono: los dos canales se funden en uno y ese uno
            // se coloca con el paneo, como el boton de mono de un canal de
            // mezcla. Va ANTES de las ganancias de paneo a proposito, para que
            // "mono + paneo a la izquierda" haga lo que dice.
            //
            // LEY DE SUMA: (L+R)/2. Sumar sin atenuar puede pasar de +-1.0 y
            // es exactamente lo que investiga el paso 11; la mitad no satura
            // nunca y deja una senal correlacionada (lo normal en un estereo
            // que alguien quiere en mono) exactamente al mismo nivel. Es lo
            // que hace el Utility de Ableton, que es la referencia del
            // proyecto.
            const TrackChannelMode channel_mode = track.channel_mode;

            for (int f = 0; f < num_frames; ++f) {
                const float t = static_cast<float>(f + 1) / static_cast<float>(std::max(1, num_frames));
                const float sample_gain = start_gain + (end_gain - start_gain) * t;
                const float sample_mute_gain = start_mute_gain + (end_mute_gain - start_mute_gain) * t;
                const float sample_solo_gain = start_solo_gain + (end_solo_gain - start_solo_gain) * t;
                const float effective_gain = sample_gain * sample_mute_gain * sample_solo_gain;
                const float pan = clamp_pan(start_pan + (end_pan - start_pan) * t);
                const float left_gain = pan_left_gain(pan);
                const float right_gain = pan_right_gain(pan);
                float source_l = mix_l[f];
                float source_r = mix_r[f];
                place_track_source(channel_mode, source_l, source_r);

                float out_l = source_l * effective_gain * left_gain;
                float out_r = source_r * effective_gain * right_gain;
                if (folder_l) {
                    folder_l[f] += out_l;
                    folder_r[f] += out_r;
                } else if (right_channel < 0) {
                    if (left_channel >= 0 && left_channel < num_channels)
                        output_channels[left_channel][output_offset + f] += 0.5f * (out_l + out_r);
                } else {
                    if (left_channel >= 0 && left_channel < num_channels)
                        output_channels[left_channel][output_offset + f] += out_l;
                    if (right_channel >= 0 && right_channel < num_channels)
                        output_channels[right_channel][output_offset + f] += out_r;
                }
            }
        }
        if (any_folder_eq)
            mix_folder_eq_buses(song, output_channels, num_channels, num_frames, output_offset,
                                renderer_slots);
        break;
    }

    rendered_track_count_.fetch_add(rendered_this_block, std::memory_order_relaxed);
    skipped_track_count_.fetch_add(skipped_this_block, std::memory_order_relaxed);

    // Song master volume attenuates ONLY the tracks — apply it to this span's
    // window before the metronome/voice-guide mix so they keep their own level.
    apply_region_master_gain_to_tracks(output_channels, num_channels, num_frames,
                                       output_offset, session.get(), timeline_frame);
    // Same for the jump transition fade: the song fades, the cues do not.
    apply_master_fade_to_tracks(output_channels, num_channels, num_frames, output_offset);
    apply_song_master_eq(output_channels, num_channels, num_frames, output_offset, session.get(),
                         timeline_frame);
    capture_region_track_peaks(output_channels, num_channels, num_frames, output_offset);

    std::array<float*, 64> shifted_channels{};
    float** metronome_channels = output_channels;
    if (num_channels <= static_cast<int>(shifted_channels.size())) {
        for (int ch = 0; ch < num_channels; ++ch)
            shifted_channels[static_cast<std::size_t>(ch)] = output_channels[ch] + output_offset;
        metronome_channels = shifted_channels.data();
    }
    metronome_.render(metronome_channels, num_channels, num_frames,
                      clock_->sample_rate(), timeline_frame, session.get(),
                      render_output_channels_.data(), render_output_channel_count_);
    voice_guide_.render(metronome_channels, num_channels, num_frames,
                        clock_->sample_rate(), timeline_frame, session.get(),
                        jump_target,
                        render_output_channels_.data(), render_output_channel_count_);
    // The pad is NOT rendered here: render() drives it once per callback on the
    // full block after this span returns. A due_jump splits the block into two
    // render_timeline_span calls, so rendering the pad here would advance its
    // read cursor two or three times in a single callback.

    const bool was_pending_start = clock_->pending_start();
    if (was_pending_start)
        clock_->clear_pending_start();
    clock_->advance(num_frames);
}

void Mixer::render(float** output_channels,
                   int     num_channels,
                   int     num_frames,
                   double  /*sample_rate*/) noexcept {
    lt::rt::ScopedRealtimeSection rt_section;
    // First, before anything touches the track pools (see pool_resizing_).
    RenderInFlight in_flight(renders_in_flight_);
    if (pool_resizing_.load(std::memory_order_relaxed)) {
        // The control thread is reallocating the pools: silence for this
        // block, and the transport keeps moving as it would have.
        for (int ch = 0; ch < num_channels; ++ch)
            std::fill(output_channels[ch], output_channels[ch] + num_frames, 0.f);
        clock_->advance(num_frames);
        return;
    }
    // Tells realtime-aware callees (SourceManager::request_blocks) to take
    // their lock-free path.
    lt::audio_context::ScopedRender render_scope;
    // FTZ/DAZ on the callback thread. Not scoped: restoring the mode at the
    // end of every block costs two MXCSR writes, and a write serialises the
    // pipeline (measured ~1 us per block, +4% on a 24-track callback). This
    // reads the register and writes it only when the flag is missing, i.e.
    // on the first block a thread renders. Hosts leave FTZ on the driver
    // thread the same way; nothing in the drivers relies on denormals.
    lt::disable_denormals_for_current_thread();
    auto t0 = std::chrono::steady_clock::now();
    callback_count_.fetch_add(1, std::memory_order_relaxed);

    // Redundancy (docs/plans/completed/redundancy step 02): WHEN the transport was at
    // the first frame of this block, taken before anything advances it. Atomic
    // stores only.
    if (audio_clock_stamp_) {
        const auto position = clock_->position();
        audio_clock_stamp_->publish(
            std::chrono::duration_cast<std::chrono::nanoseconds>(t0.time_since_epoch()).count(),
            block_host_time_ns_,
            position.frame,
            clock_->sample_rate(),
            position.state == TransportState::Playing && !clock_->pending_start());
        block_host_time_ns_ = 0;
    }

    render_output_channel_count_ = std::clamp(
        active_output_channel_count_.load(std::memory_order_acquire), 0,
        std::min(num_channels, kMaxOutputChannels));
    for (int slot = 0; slot < render_output_channel_count_; ++slot) {
        render_output_channels_[static_cast<std::size_t>(slot)] =
            active_output_channels_[static_cast<std::size_t>(slot)].load(
                std::memory_order_relaxed);
    }
    // From here on the block is written in slot order (Master in 0/1, Monitor
    // in 2/3); the pointers take each slot to its device channel.
    if (render_output_channel_count_ == num_channels) {
        for (int slot = 0; slot < num_channels; ++slot) {
            const int source = active_slot_sources_[static_cast<std::size_t>(slot)].load(
                std::memory_order_relaxed);
            render_slot_buffers_[static_cast<std::size_t>(slot)] =
                output_channels[std::clamp(source, 0, num_channels - 1)];
        }
        output_channels = render_slot_buffers_.data();
    }

    // Phase timing (diagnostic). diag_phases_ is read once at construction.
    const bool diag = diag_phases_;
    auto phase_mark = [diag](std::chrono::steady_clock::time_point& last,
                             std::atomic<std::uint64_t>& slot) {
        if (!diag) return;
        const auto now = std::chrono::steady_clock::now();
        const auto us = static_cast<std::uint64_t>(
            std::chrono::duration_cast<std::chrono::microseconds>(now - last).count());
        std::uint64_t prev = slot.load(std::memory_order_relaxed);
        while (us > prev && !slot.compare_exchange_weak(prev, us, std::memory_order_relaxed)) {}
        last = now;
    };
    auto phase_t = t0;

    auto session = load_session();
    phase_mark(phase_t, phase_load_us_);  // shared_ptr atomic_load cost

    // Drain pending scheduler ops (at top of block, before clock advance).
    scheduler_->drain_pending();

    auto due_jump = session ? scheduler_->check_due(*clock_, *session, num_frames) : std::nullopt;
    phase_mark(phase_t, phase_sched_us_);  // scheduler drain + check_due

    // Zero output buses.
    for (int ch = 0; ch < num_channels; ++ch)
        std::fill(output_channels[ch], output_channels[ch] + num_frames, 0.f);

    Frame timeline_frame = clock_->position().frame;
    loop_span_count_ = 0;

    reset_track_meters();

    // Resolve the transition fade for this block before anything renders: the
    // track spans below multiply themselves by it, and end_master_fade_block()
    // advances the ramp once at the end of the callback.
    begin_master_fade_block();

    bool fade_processed_in_split = false;
    // Where in this block the vamp between songs starts clicking: 0 while it
    // holds, or the song-end frame in the block that just entered it.
    int song_gap_vamp_offset = 0;
    if (due_jump) {
        const Frame block_start = clock_->position().frame;
        const int pre_frames = static_cast<int>(std::clamp<Frame>(
            due_jump->trigger_frame - block_start, 0, num_frames));
        const auto prepared_summary =
            summarize_prepared_voice_map(due_jump->prepared_voice_map);
        jump_debug_log(
            "[LT_JUMP_DEBUG][mixer] due block_start=%lld block_frames=%d trigger_frame=%lld pre_frames=%d post_frames=%d target_frame=%lld prepared=%d prepared_voices=%d prepared_fifo_min=%d prepared_fifo_max=%d prepared_fifo_total=%d suppress_seek_fade=%d pending_start=%d\n",
            static_cast<long long>(block_start),
            num_frames,
            static_cast<long long>(due_jump->trigger_frame),
            pre_frames,
            num_frames - pre_frames,
            static_cast<long long>(due_jump->target_frame),
            due_jump->prepared_voice_map ? 1 : 0,
            prepared_summary.voices,
            prepared_summary.queued_min,
            prepared_summary.queued_max,
            prepared_summary.queued_total,
            due_jump->suppress_seek_fade ? 1 : 0,
            clock_->pending_start() ? 1 : 0);

        const bool apply_seek_fade =
            !due_jump->suppress_seek_fade || due_jump->prepared_voice_map;

        render_timeline_span(output_channels, num_channels, pre_frames, 0, session);
        if (apply_seek_fade && pre_frames > 0)
            fade_.capture_previous_sample(output_channels, num_channels, pre_frames - 1);

        const Frame from = clock_->position().frame;
        if (bungee_voices_ && due_jump->prepared_voice_map) {
            const auto publish_summary =
                summarize_prepared_voice_map(due_jump->prepared_voice_map);
            jump_debug_log(
                "[LT_JUMP_DEBUG][mixer] publish_prepared target_frame=%lld from_frame=%lld voices=%d fifo_min=%d fifo_max=%d fifo_total=%d\n",
                static_cast<long long>(due_jump->target_frame),
                static_cast<long long>(from),
                publish_summary.voices,
                publish_summary.queued_min,
                publish_summary.queued_max,
                publish_summary.queued_total);
            bungee_voices_->publish_prepared_voice_map_realtime(due_jump->prepared_voice_map);
            pending_prepared_jump_frame_.store(due_jump->target_frame, std::memory_order_release);
        }
        clock_->seek(due_jump->target_frame);
        // Warp lives inside the single Bungee voice now (one stretcher per
        // clip handles pitch + warp via render_block's pitch_scale +
        // time_ratio parameters), so the prepared pitch voice map above
        // already covers warp.
        clock_->clear_pending_start();
        scheduler_->mark_executed(from, due_jump->target_frame);
        if (apply_seek_fade)
            fade_.trigger_crossfade();
        if (!due_jump->prepared_voice_map) {
            // Unprepared scheduled jump. The voices stay published on purpose:
            // publishing an empty map here silenced every warped or transposed
            // track until the control thread repaired them, which is the hole
            // heard on scheduled markers.
            //
            // That was the right trade when the renderer integrated a cursor —
            // a stale voice played the wrong position indefinitely. Now the
            // read position comes from the timeline, so the voice re-anchors on
            // the next block and is correct within one pipeline flush. The
            // crossfade below covers the seam.
            pending_scheduled_jump_frame_.store(due_jump->target_frame, std::memory_order_release);
            jump_debug_log(
                "[LT_JUMP_DEBUG][mixer] scheduled_jump_needs_control_repair target_frame=%lld\n",
                static_cast<long long>(due_jump->target_frame));
        }
        scheduled_jump_executed_count_.fetch_add(1, std::memory_order_relaxed);

        render_timeline_span(output_channels, num_channels, num_frames - pre_frames,
                             pre_frames, session);
        jump_debug_log(
            "[LT_JUMP_DEBUG][mixer] rendered_post_jump post_frames=%d clock_frame_after=%lld executed_count=%llu applied_seek_fade=%d\n",
            num_frames - pre_frames,
            static_cast<long long>(clock_->position().frame),
            static_cast<unsigned long long>(
                scheduled_jump_executed_count_.load(std::memory_order_relaxed)),
            apply_seek_fade ? 1 : 0);
        const int post_frames = num_frames - pre_frames;
        if (apply_seek_fade) {
            std::array<float*, 64> shifted_channels{};
            float** fade_channels = output_channels;
            if (num_channels <= static_cast<int>(shifted_channels.size())) {
                for (int ch = 0; ch < num_channels; ++ch)
                    shifted_channels[static_cast<std::size_t>(ch)] = output_channels[ch] + pre_frames;
                fade_channels = shifted_channels.data();
            }
            fade_.process(fade_channels, num_channels, post_frames);
        }
        fade_processed_in_split = true;
    } else if (const auto pause_frame = song_end_pause_frame(session.get(), num_frames)) {
        // "Pause at song end": render up to the frame the song ends on, then
        // pause there. The rest of the block stays silent, and the same
        // crossfade a jump uses ramps the last rendered sample down to it so
        // the cut does not click. Play resumes from that frame, which is where
        // the next song starts.
        const Frame block_start = clock_->position().frame;
        const int pre_frames = static_cast<int>(std::clamp<Frame>(
            *pause_frame - block_start, 0, num_frames));
        render_timeline_span(output_channels, num_channels, pre_frames, 0, session);
        if (pre_frames > 0)
            fade_.capture_previous_sample(output_channels, num_channels, pre_frames - 1);
        clock_->pause();
        song_end_pause_count_.fetch_add(1, std::memory_order_relaxed);
        fade_.trigger_crossfade();
        if (song_gap_vamp_enabled_.load(std::memory_order_relaxed)) {
            // Freeze the click of the song that just ended (its last frame,
            // so a tempo change on the next song's first frame is not taken)
            // and keep it running from the end frame on.
            MetronomeRenderer::freeze_timing_at(session.get(), *pause_frame - 1,
                                                song_gap_vamp_timing_);
            song_gap_vamp_frame_ = *pause_frame;
            song_gap_vamp_offset = pre_frames;
            song_gap_vamp_active_.store(true, std::memory_order_release);
        }

        const int post_frames = num_frames - pre_frames;
        std::array<float*, 64> shifted_channels{};
        float** fade_channels = output_channels;
        if (num_channels <= static_cast<int>(shifted_channels.size())) {
            for (int ch = 0; ch < num_channels; ++ch)
                shifted_channels[static_cast<std::size_t>(ch)] = output_channels[ch] + pre_frames;
            fade_channels = shifted_channels.data();
        }
        fade_.process(fade_channels, num_channels, post_frames);
        fade_processed_in_split = true;
    } else if (clock_->position().state == TransportState::Playing && session) {
        note_crossfade_span(session.get(), timeline_frame, num_frames);
        push_loop_span(0, num_frames, timeline_frame, LoopSpanKind::Playing);
        std::uint64_t rendered_this_block = 0;
        std::uint64_t skipped_this_block = 0;
        // Ver render_timeline_span: guia de la secuencia callada durante el
        // anuncio de un salto con la voz guia en "solo en saltos".
        const VoiceGuideTarget jump_target = announceable_jump_target(session.get());
        const bool duck_guides = voice_guide_.ducks_guide_tracks(
            session.get(), jump_target, timeline_frame, clock_->sample_rate());
        // Renderer slots available to the audio thread this block (see the note
        // in render_timeline_span).
        const std::size_t renderer_slots =
            static_cast<std::size_t>(std::max(0, renderer_count_.load(std::memory_order_acquire)));
        // Find the current song.
        std::size_t song_index = 0;
        for (const auto& song : session->songs) {
            const std::size_t this_song_index = song_index++;
            if (timeline_frame < song.start_frame || timeline_frame >= song.end_frame)
                continue;

            const bool solo_active = any_solo_active_in_slots();
            const TrackMeterMode meter_mode = track_meter_mode();

            for (std::size_t ti = 0; ti < renderer_slots && ti < track_block_state_.size(); ++ti) {
                track_block_state_[ti].rendered = false;
                track_block_state_[ti].folder_eq_active = false;
            }

            // Los contadores de pistas los tocan varios hilos en la fase A, asi
            // que no pueden ser las variables locales de antes.
            std::atomic<std::uint64_t> rendered_atomic{0};
            std::atomic<std::uint64_t> skipped_atomic{0};

            // -- FASE A: por pista e independiente entre pistas. La reparte
            //    el pool; con un hilo, run_block ejecuta el bucle tal cual. --
            const std::size_t phase_a_count =
                std::min(song.tracks.size(), renderer_slots);
            // Tabla de EQ: la adquiere el director (unico lector del
            // publicador) y la suelta cuando el pool ha terminado la fase A.
            const TrackEqTable* eq_table = eq_table_.acquire();
            auto phase_a = [&](int index) noexcept {
                const std::size_t ti = static_cast<std::size_t>(index);
                const Track& track = song.tracks[ti];

                // Folder tracks are not audio sources — skip rendering them.
                if (track.kind == TrackKind::Folder) {
                    prepare_folder_eq(ti, track, eq_table, num_frames);
                    skipped_atomic.fetch_add(1, std::memory_order_relaxed);
                    return;
                }

                const std::size_t map_index = (this_song_index < renderer_song_offsets_.size())
                    ? static_cast<std::size_t>(renderer_song_offsets_[this_song_index]) + ti
                    : control_slot_for_renderer_.size();
                const bool published_slots = control_count_.load(std::memory_order_acquire) > 0;
                int slot_idx = (published_slots && map_index < control_slot_for_renderer_.size())
                    ? control_slot_for_renderer_[map_index]
                    : control_index_for_track(track.id);
                TrackControlState* control = (slot_idx >= 0) ? controls_[static_cast<std::size_t>(slot_idx)].get() : nullptr;

                EffectiveControls fallback_eff{};
                if (!control) {
                    fallback_eff = effective_controls_from_session(song, track, solo_active);
                    fallback_control_.track_id = track.id;
                    fallback_control_.parent_track_id = track.parent_track_id;
                    fallback_control_.parent_control_index = -1;
                    fallback_control_.is_folder = false;
                    fallback_control_.gain.store(track.gain, std::memory_order_relaxed);
                    fallback_control_.pan.store(std::clamp(track.pan, -1.0f, 1.0f), std::memory_order_relaxed);
                    fallback_control_.mute.store(track.mute, std::memory_order_relaxed);
                    fallback_control_.solo.store(track.solo, std::memory_order_relaxed);
                    fallback_control_.current_gain = fallback_eff.target_gain;
                    fallback_control_.current_pan = fallback_eff.target_pan;
                    fallback_control_.current_mute_gain = fallback_eff.target_muted ? 0.0f : 1.0f;
                    fallback_control_.current_solo_gain = fallback_eff.target_solo_gain;
                    fallback_control_.initialized = true;
                    control = &fallback_control_;
                    slot_idx = -1;
                }

                // Compute effective target controls including parent folder chain.
                const EffectiveControls eff = (slot_idx >= 0)
                    ? compute_effective_controls(slot_idx, solo_active)
                    : fallback_eff;

                const float gain        = eff.target_gain;
                const float pan_target  = eff.target_pan;
                const float target_mute_gain =
                    (eff.target_muted || (duck_guides && track.role == TrackRole::Guide))
                        ? 0.0f : 1.0f;
                const float target_solo_gain = eff.target_solo_gain;

                const float smooth_ms = 10.0f;
                const float coeff = std::clamp(static_cast<float>(num_frames) /
                    std::max(1.0f, static_cast<float>(clock_->sample_rate()) * smooth_ms * 0.001f), 0.0f, 1.0f);
                const float start_gain = control->current_gain;
                const float start_pan = control->current_pan;
                const float start_mute_gain = control->current_mute_gain;
                const float start_solo_gain = control->current_solo_gain;
                const float end_gain = start_gain + (gain - start_gain) * coeff;
                const float end_pan = start_pan + (pan_target - start_pan) * coeff;
                const float end_mute_gain = start_mute_gain + (target_mute_gain - start_mute_gain) * coeff;
                const float end_solo_gain = start_solo_gain + (target_solo_gain - start_solo_gain) * coeff;
                control->current_gain = end_gain;
                control->current_pan = end_pan;
                control->current_mute_gain = end_mute_gain;
                control->current_solo_gain = end_solo_gain;
                const bool settled_silent = std::abs(end_gain * end_mute_gain * end_solo_gain) <= 1.0e-6f
                    && std::abs(start_gain * start_mute_gain * start_solo_gain) <= 1.0e-6f
                    && std::abs(gain * target_mute_gain * target_solo_gain) <= 1.0e-6f;
                if (settled_silent && track.clips.empty()) {
                    skipped_atomic.fetch_add(1, std::memory_order_relaxed);
                    return;
                }
                // Render into this slot's own bus.
                //
                // Este camino (bloque partido por un salto) se queda de UNA
                // sola fase: el paso 08 no lo paraleliza, porque un salto ya es
                // un evento raro y partir tambien esta rama duplicaria la
                // superficie de riesgo sin ganar nada medible. Usa el bus de la
                // ranura igualmente para que no quede ningun bus compartido en
                // el mixer.
                TrackBusSlot& bus = *track_buses_[ti];
                float* mix_l = bus.left.data();
                float* mix_r = bus.right.data();
                float* bus_channels[2] = { mix_l, mix_r };
                std::fill(mix_l, mix_l + num_frames, 0.f);
                std::fill(mix_r, mix_r + num_frames, 0.f);

                // `track_is_silent`: when both endpoints of the mute/gain
                // smoothing window are zero, the stretched Bungee path is
                // wasted work — its output gets multiplied by zero downstream.
                // Telling the renderer lets it advance its source cursor
                // without running the grain pipeline.
                //
                // gain_override=1.0f neutralizes the track gain in the renderer
                // (the mixer applies gain/pan/mute below) WITHOUT copying the
                // Track per block — that copy allocated on the audio thread and
                // contended the global heap lock with import allocations,
                // stalling playback (LT_AUDIO_DIAG cbwork spikes).
                renderers_[ti]->render(track, timeline_frame, num_frames,
                                       bus_channels, 2, *sources_, bungee_voices_,
                                       clock_->sample_rate(), 0, &song,
                                       /*track_is_silent=*/settled_silent,
                                       /*track_gain_override=*/1.0f,
                                       crossfade_short_.load(std::memory_order_relaxed),
                                       static_cast<Frame>(clock_->sample_rate()) / 2,
                                       crossfade_solo_in_.load(std::memory_order_relaxed));
                rendered_atomic.fetch_add(1, std::memory_order_relaxed);
                // EQ antes de medir y del fader: es un inserto de canal (D4).
                // La ranura es de este hilo durante la fase A; la tabla es
                // inmutable mientras el director la tenga adquirida.
                process_track_eq(bus, track, eq_table, mix_l, mix_r, num_frames, settled_silent);

                TrackMeterReading meter = measure_track(
                    mix_l, mix_r, num_frames, start_pan, end_pan, track.channel_mode,
                    meter_mode,
                    track_meter_fader_gain(control->gain.load(std::memory_order_relaxed),
                                           control->mute.load(std::memory_order_relaxed),
                                           target_solo_gain));
                if (meter.non_finite) {
                    // A NaN/Inf block from the DSP: silence this track for the block
                    // instead of letting it poison the bus, the meters and the device.
                    sanitize_non_finite(mix_l, num_frames);
                    sanitize_non_finite(mix_r, num_frames);
                    meter = TrackMeterReading{};
                    non_finite_track_blocks_.fetch_add(1, std::memory_order_relaxed);
                }
                track_meters_[ti]->left_peak.store(meter.peak_l, std::memory_order_relaxed);
                track_meters_[ti]->right_peak.store(meter.peak_r, std::memory_order_relaxed);
                track_meters_[ti]->left_rms.store(meter.rms_l, std::memory_order_relaxed);
                track_meters_[ti]->right_rms.store(meter.rms_r, std::memory_order_relaxed);

                // Los medidores de CARPETA acumulan entre pistas: van en la
                // fase B. El routing se resuelve aqui porque depende de
                // `control`, que es estado de esta pista.
                int left_channel = 0;
                int right_channel = -1;
                if (slot_idx >= 0 && active_output_channel_count_.load(std::memory_order_acquire) > 0) {
                    left_channel = control->route_left_channel;
                    right_channel = control->route_right_channel;
                } else {
                    route_channels(resolve_effective_audio_route(track, song), num_channels,
                                   render_output_channels_.data(), render_output_channel_count_,
                                   left_channel, right_channel);
                }

                TrackBlockState& st = track_block_state_[ti];
                st.rendered         = true;
                st.start_gain       = start_gain;      st.end_gain       = end_gain;
                st.start_pan        = start_pan;       st.end_pan        = end_pan;
                st.start_mute_gain  = start_mute_gain; st.end_mute_gain  = end_mute_gain;
                st.start_solo_gain  = start_solo_gain; st.end_solo_gain  = end_solo_gain;
                st.meter_peak_l     = meter.peak_l;    st.meter_peak_r   = meter.peak_r;
                st.meter_rms_l      = meter.rms_l;     st.meter_rms_r    = meter.rms_r;
                st.left_channel     = left_channel;    st.right_channel  = right_channel;
                st.track            = &track;
                st.map_index        = map_index;
                st.has_ancestor_map =
                    published_slots && map_index < ancestor_meter_indices_for_renderer_.size();
                st.meter_mode       = meter_mode;
            };

            {
                RenderJobRef job(phase_a);
                render_pool_.run_block(
                    static_cast<int>(phase_a_count), job,
                    block_has_enough_costly_tracks(song, timeline_frame, num_frames,
#if defined(LT_ENGINE_BENCHMARK_HOOKS)
                        render_parallel_threshold_for_benchmark_
#else
                        kMinCostlyTracksForParallelRender
#endif
                    ));
            }
            eq_table_.end_block();
            rendered_this_block += rendered_atomic.exchange(0, std::memory_order_relaxed);
            skipped_this_block  += skipped_atomic.exchange(0, std::memory_order_relaxed);

            // -- FASE B: reduccion, siempre en el director y EN ORDEN
            //    ASCENDENTE. Es el contrato de bit-exactitud del plan: la suma
            //    de flotantes no es asociativa, asi que este orden hace que la
            //    salida no dependa de cuantos hilos la calculen. --
            bool any_folder_eq = false;
            for (std::size_t ti = 0; ti < song.tracks.size() && ti < renderer_slots; ++ti)
                any_folder_eq = any_folder_eq || track_block_state_[ti].folder_eq_active;
            for (std::size_t ti = 0; ti < song.tracks.size() && ti < renderer_slots; ++ti) {
                TrackBlockState& st = track_block_state_[ti];
                if (!st.rendered) continue;

                const Track& track = *st.track;
                const float* mix_l = track_buses_[ti]->left.data();
                const float* mix_r = track_buses_[ti]->right.data();
                // Hija de una carpeta con EQ (E9): suma en el bus de la carpeta.
                float* folder_l = nullptr;
                float* folder_r = nullptr;
                if (any_folder_eq) {
                    const int folder = folder_eq_destination(song, ti, renderer_slots);
                    if (folder >= 0) {
                        TrackBlockState& fst = track_block_state_[static_cast<std::size_t>(folder)];
                        if (!fst.folder_bus_used) {
                            fst.folder_bus_used = true;
                            fst.folder_left_channel = st.left_channel;
                            fst.folder_right_channel = st.right_channel;
                        }
                        folder_l = track_buses_[static_cast<std::size_t>(folder)]->left.data();
                        folder_r = track_buses_[static_cast<std::size_t>(folder)]->right.data();
                    }
                }

                update_ancestor_folder_meters(
                    song, track, st.meter_peak_l, st.meter_peak_r, st.meter_rms_l, st.meter_rms_r,
                    st.has_ancestor_map
                        ? &ancestor_meter_indices_for_renderer_[st.map_index] : nullptr,
                    st.meter_mode == TrackMeterMode::PostFader, st.map_index - ti);

                const float start_gain = st.start_gain, end_gain = st.end_gain;
                const float start_pan = st.start_pan, end_pan = st.end_pan;
                const float start_mute_gain = st.start_mute_gain, end_mute_gain = st.end_mute_gain;
                const float start_solo_gain = st.start_solo_gain, end_solo_gain = st.end_solo_gain;
                const int   left_channel = st.left_channel, right_channel = st.right_channel;
                // El MISMO downmix que el camino de arriba. Son dos caminos de
                // mezcla (uno por ruta de salida, otro no) y una pista no puede
                // sonar distinto segun por cual entre.
                const TrackChannelMode channel_mode = track.channel_mode;

                // Accumulate into selected output route.
                for (int f = 0; f < num_frames; ++f) {
                    const float t = static_cast<float>(f + 1) / static_cast<float>(std::max(1, num_frames));
                    const float sample_gain = start_gain + (end_gain - start_gain) * t;
                    const float sample_mute_gain = start_mute_gain + (end_mute_gain - start_mute_gain) * t;
                    const float sample_solo_gain = start_solo_gain + (end_solo_gain - start_solo_gain) * t;
                    const float effective_gain = sample_gain * sample_mute_gain * sample_solo_gain;
                    const float pan = clamp_pan(start_pan + (end_pan - start_pan) * t);
                    const float left_gain = pan_left_gain(pan);
                    const float right_gain = pan_right_gain(pan);
                    float source_l = mix_l[f];
                    float source_r = mix_r[f];
                    place_track_source(channel_mode, source_l, source_r);

                    float out_l = source_l * effective_gain * left_gain;
                    float out_r = source_r * effective_gain * right_gain;
                    if (folder_l) {
                        folder_l[f] += out_l;
                        folder_r[f] += out_r;
                    } else if (right_channel < 0) {
                        if (left_channel >= 0 && left_channel < num_channels)
                            output_channels[left_channel][f] += 0.5f * (out_l + out_r);
                    } else {
                        if (left_channel >= 0 && left_channel < num_channels)
                            output_channels[left_channel][f] += out_l;
                        output_channels[right_channel][f] += out_r;
                    }
                }
            }
            if (any_folder_eq)
                mix_folder_eq_buses(song, output_channels, num_channels, num_frames, 0,
                                    renderer_slots);
            break;
        }
        rendered_track_count_.fetch_add(rendered_this_block, std::memory_order_relaxed);
        skipped_track_count_.fetch_add(skipped_this_block, std::memory_order_relaxed);

        // Song master volume attenuates ONLY the tracks — apply it before the
        // metronome/voice-guide mix so the click and guide voice keep their own
        // level regardless of how low the song is turned down.
        apply_region_master_gain_to_tracks(output_channels, num_channels, num_frames,
                                           /*output_offset=*/0, session.get(), timeline_frame);
        // Same for the jump transition fade: the song fades, the cues do not.
        apply_master_fade_to_tracks(output_channels, num_channels, num_frames,
                                    /*output_offset=*/0);
        apply_song_master_eq(output_channels, num_channels, num_frames, /*output_offset=*/0,
                             session.get(), timeline_frame);
        capture_region_track_peaks(output_channels, num_channels, num_frames,
                                   /*output_offset=*/0);

        metronome_.render(output_channels, num_channels, num_frames,
                          clock_->sample_rate(), timeline_frame, session.get(),
                          render_output_channels_.data(), render_output_channel_count_);
        voice_guide_.render(output_channels, num_channels, num_frames,
                            clock_->sample_rate(), timeline_frame, session.get(),
                            jump_target,
                            render_output_channels_.data(), render_output_channel_count_);

        const bool was_pending_start = clock_->pending_start();
        if (was_pending_start)
            clock_->clear_pending_start();
        clock_->advance(num_frames);
    }

    // Ambient pads are decoupled from the transport: they must sound whenever
    // enabled, with or without play. The renderer keeps its own read cursor and
    // never consults the clock, so we drive it here — once per callback, on the
    // full block, outside the Playing branch above. It stays after the track
    // render (so it is attenuated neither by the song master gain nor by a
    // jump's transition fade, matching the metronome / voice guide). The
    // Playing and due_jump branches deliberately no longer call it, so it
    // renders exactly once per callback (no double cursor advance).
    // …unless the user opted into "stop with playback", in which case the pad
    // follows the transport through a gate instead of its enabled switch, so it
    // fades out on stop/pause and returns on play with the switch still on.
    // The vamp between songs: the transport is parked on the next song's first
    // frame, the click of the song that ended keeps going until Play.
    bool song_gap_vamp_holding = false;
    if (song_gap_vamp_active_.load(std::memory_order_acquire)) {
        if (clock_->position().state == TransportState::Playing) {
            song_gap_vamp_active_.store(false, std::memory_order_release);
        } else {
            song_gap_vamp_holding = true;
            render_song_gap_vamp(output_channels, num_channels,
                                 num_frames - song_gap_vamp_offset, song_gap_vamp_offset);
        }
    }

    pad_.set_transport_gate(!pad_.stop_with_transport() || song_gap_vamp_holding ||
                            clock_->position().state == TransportState::Playing);
    pad_.render(output_channels, num_channels, num_frames, clock_->sample_rate(),
                render_output_channels_.data(), render_output_channel_count_);

    // Loops de batería: lo que no cubrió el transporte ni el vamp corre como
    // parado, a la BPM de la canción bajo el playhead.
    {
        int covered = 0;
        for (int i = 0; i < loop_span_count_; ++i)
            covered = std::max(covered, loop_spans_[static_cast<std::size_t>(i)].offset
                                            + loop_spans_[static_cast<std::size_t>(i)].frames);
        if (covered < num_frames)
            push_loop_span(covered, num_frames - covered, clock_->position().frame,
                           LoopSpanKind::Stopped);
        loop_.render(output_channels, num_channels, num_frames, clock_->sample_rate(),
                     session.get(), loop_spans_.data(), loop_span_count_, sample_bank_,
                     render_output_channels_.data(), render_output_channel_count_);
        // Después del loop: los one shots cuantizados sin rejilla de canción
        // caen en los tiempos que el loop marcó en este bloque.
        one_shots_.render(output_channels, num_channels, num_frames, clock_->sample_rate(),
                          session.get(), loop_spans_.data(), loop_span_count_, sample_bank_,
                          &loop_, render_output_channels_.data(), render_output_channel_count_);
    }
    cue_preview_.render(output_channels, num_channels, num_frames, clock_->sample_rate(),
                        render_output_channels_.data(), render_output_channel_count_);

    phase_mark(phase_t, phase_tracks_us_);  // track render loop (+ jump split)

    // Apply crossfade ramp (Phase 7).
    if (!fade_processed_in_split)
        fade_.process(output_channels, num_channels, num_frames);

    // The transition fade was already applied to the tracks (and only to them);
    // here the ramp just moves on by one block's worth of frames, whether or
    // not the transport rendered anything.
    end_master_fade_block(num_frames);
    apply_output_limiter(output_channels, num_channels, num_frames);
    // Redundancy pilot tone: after the master fade and the limiter, replacing
    // its channel (exclusive while armed).
    pilot_tone_.render(output_channels, num_channels, num_frames, clock_->sample_rate(),
                       render_output_channels_.data(), render_output_channel_count_);

    update_region_meters(num_frames, session.get(), timeline_frame);

    // Peak meters.
    float peak_l = 0.f, peak_r = 0.f;
    double sum_l = 0.0, sum_r = 0.0;
    for (int f = 0; f < num_frames; ++f) {
        peak_l = std::max(peak_l, std::abs(output_channels[0][f]));
        sum_l += static_cast<double>(output_channels[0][f]) * output_channels[0][f];
        if (num_channels >= 2)
        {
            peak_r = std::max(peak_r, std::abs(output_channels[1][f]));
            sum_r += static_cast<double>(output_channels[1][f]) * output_channels[1][f];
        }
    }
#if LT_ENGINE_ENABLE_E2E_CAPTURE
    std::uint64_t cap_write =
        capture_write_frames_.load(std::memory_order_relaxed);
    for (int f = 0; f < num_frames; ++f) {
        const float left = output_channels[0][f];
        const float right = num_channels >= 2 ? output_channels[1][f] : left;
        const std::size_t slot =
            static_cast<std::size_t>(
                (cap_write + static_cast<std::uint64_t>(f)) % kCaptureFrames) * 2;
        capture_ring_[slot] = left;
        capture_ring_[slot + 1] = right;
    }
    capture_write_frames_.store(
        cap_write + static_cast<std::uint64_t>(num_frames),
        std::memory_order_release);
    capture_sample_rate_.store(
        static_cast<int>(clock_->sample_rate()),
        std::memory_order_relaxed);
#endif
    meter_l_.store(peak_l, std::memory_order_relaxed);
    meter_r_.store(peak_r, std::memory_order_relaxed);
    meter_l_rms_.store(static_cast<float>(std::sqrt(sum_l / std::max(1, num_frames))), std::memory_order_relaxed);
    meter_r_rms_.store(static_cast<float>(std::sqrt(sum_r / std::max(1, num_frames))), std::memory_order_relaxed);

    // advance() ticks the clock forward — keeping playhead and audio aligned.
    if (session) {
        int count = 0;
        for (const auto& song : session->songs) {
            if (timeline_frame >= song.start_frame && timeline_frame < song.end_frame) {
                count = static_cast<int>(std::min<std::size_t>(
                    song.tracks.size(), track_meters_.size()));
                break;
            }
        }
        track_meter_count_.store(count, std::memory_order_relaxed);
    } else {
        track_meter_count_.store(0, std::memory_order_relaxed);
    }

    phase_mark(phase_t, phase_post_us_);  // fade + master gain + meters

    auto t1 = std::chrono::steady_clock::now();
    double dur = std::chrono::duration<double, std::milli>(t1 - t0).count();
    double prev = callback_duration_ms_.load(std::memory_order_relaxed);
    callback_duration_ms_.store(0.9 * prev + 0.1 * dur, std::memory_order_relaxed);
    double max_prev = callback_duration_max_ms_.load(std::memory_order_relaxed);
    while (dur > max_prev
           && !callback_duration_max_ms_.compare_exchange_weak(
               max_prev, dur, std::memory_order_relaxed)) {}
    const double budget_ms = clock_ ? (static_cast<double>(num_frames) * 1000.0
        / static_cast<double>(std::max(1, clock_->sample_rate()))) : 0.0;
    const auto budget_status = classify_callback_budget(dur, budget_ms);
    if (budget_status.low_headroom)
        callback_over_budget_count_.fetch_add(1, std::memory_order_relaxed);
    if (budget_status.deadline_missed)
        callback_deadline_miss_count_.fetch_add(1, std::memory_order_relaxed);

    // Callback load = fraction of the per-buffer time budget spent rendering,
    // as a percentage (Ableton's transport "CPU meter"; >100% => dropouts).
    // Smoothed with the same EMA as the duration so the meter doesn't jitter.
    // Computed here, where num_frames and the real sample rate are known,
    // rather than from device_info which may not match the live callback size.
    if (budget_ms > 0.0) {
        double load = (dur / budget_ms) * 100.0;
        double prev_load = callback_load_percent_.load(std::memory_order_relaxed);
        callback_load_percent_.store(0.9 * prev_load + 0.1 * load,
                                     std::memory_order_relaxed);
    }
}

// ── EQ por pista (plan track-eq) ────────────────────────────────────────────

void Mixer::publish_eq_table_locked(std::vector<TrackEqEntry> entries) {
    auto table = std::make_unique<TrackEqTable>();
    table->entries = std::move(entries);
    table->version = ++eq_table_version_;
    eq_table_.publish(std::move(table));
}

void Mixer::set_track_eq(const Id& track_id, const std::optional<TrackEqParams>& eq,
                         double smoothing_ms) {
    std::lock_guard<std::mutex> lock(eq_writer_mutex_);
    std::vector<TrackEqEntry> entries;
    if (const auto* current = eq_table_.current_for_writer())
        entries = current->entries;
    std::optional<TrackEqParams> clamped;
    if (eq) clamped = clamp_params(*eq);
    bool found = false;
    for (auto& entry : entries) {
        if (entry.track_id == track_id) {
            entry.params = clamped;
            entry.smoothing_ms = smoothing_ms;
            found = true;
            break;
        }
    }
    if (!found)
        entries.push_back(TrackEqEntry{ track_id, clamped, smoothing_ms });
    publish_eq_table_locked(std::move(entries));
}

namespace {

// Clave del EQ de máster de una región en la tabla de EQ: un prefijo que
// ningún id de pista puede llevar (separador de unidad ASCII).
constexpr std::string_view kMasterEqKeyPrefix = "\x1fmaster:";

bool is_master_eq_key(const Id& key, const Id& region_id) noexcept {
    return key.size() == kMasterEqKeyPrefix.size() + region_id.size()
        && std::string_view(key).substr(0, kMasterEqKeyPrefix.size()) == kMasterEqKeyPrefix
        && std::string_view(key).substr(kMasterEqKeyPrefix.size()) == region_id;
}

Id master_eq_key(const Id& region_id) {
    Id key(kMasterEqKeyPrefix);
    key += region_id;
    return key;
}

} // namespace

void Mixer::set_song_master_eq(const Id& region_id, const std::optional<TrackEqParams>& eq) {
    set_track_eq(master_eq_key(region_id), eq);
}

void Mixer::note_crossfade_span(const Session* session, Frame start, int frames) noexcept {
    // Un tramo que no empieza donde acabó el anterior es una discontinuidad
    // (salto programado, seek del usuario, vamp, parada y arranque): todos
    // pasan por aquí, así que el estado no depende de quién la provoca.
    if (session) {
        if (crossfade_expected_frame_ >= 0 && start != crossfade_expected_frame_) {
            crossfade_solo_in_.store(crossfade_landing_is_solo_in(*session, start),
                                     std::memory_order_relaxed);
        } else if (crossfade_solo_in_.load(std::memory_order_relaxed)) {
            // Se desarma al salir de la ventana.
            CrossfadeWindow w;
            if (!crossfade_window_in_range(*session, start, start + 1, w)
                || !crossfade_window_contains(w, start))
                crossfade_solo_in_.store(false, std::memory_order_relaxed);
        }
    }
    crossfade_expected_frame_ = start + frames;
}

void Mixer::apply_song_master_eq(float** output_channels, int num_channels, int num_frames,
                                 int output_offset, const Session* session,
                                 Frame timeline_frame) noexcept {
    if (!session || num_channels <= 0 || num_frames <= 0)
        return;
    const double sample_rate = static_cast<double>(clock_->sample_rate());
    bool snap = false;
    if (master_eq_sample_rate_ != sample_rate) {
        master_eq_.prepare(sample_rate);
        master_eq_sample_rate_ = sample_rate;
        master_eq_read_ = false;
        snap = true;
    }
    // Plan crossfade (paso 05, D7): en la ventana el EQ de máster pasa de la
    // saliente a la entrante en el punto medio; fuera, la región de siempre.
    const Region* region = master_eq_region_at(*session, timeline_frame);
    const TrackEqTable* table = eq_table_.acquire();
    const std::uint64_t version = table ? table->version : 0;
    if (!master_eq_read_ || region != master_eq_region_ || version != master_eq_table_version_) {
        const TrackEqParams* params = nullptr;
        if (table && region) {
            for (const auto& entry : table->entries) {
                if (is_master_eq_key(entry.track_id, region->id)) {
                    if (entry.params) params = &*entry.params;
                    break;
                }
            }
        }
        master_eq_.set_target(params ? *params : TrackEqParams{});
        if (snap) master_eq_.snap_to_target();
        master_eq_region_ = region;
        master_eq_table_version_ = version;
        master_eq_read_ = true;
    }
    eq_table_.end_block();
    if (master_eq_.is_transparent())
        return;
    int left_channel = 0;
    int right_channel = -1;
    route_channels("master", num_channels, render_output_channels_.data(),
                   render_output_channel_count_, left_channel, right_channel);
    if (left_channel < 0 || left_channel >= num_channels || !output_channels[left_channel])
        return;
    float* left = output_channels[left_channel] + output_offset;
    if (right_channel >= 0 && right_channel < num_channels && right_channel != left_channel
        && output_channels[right_channel]) {
        master_eq_.process(left, output_channels[right_channel] + output_offset,
                           static_cast<std::size_t>(num_frames));
        return;
    }
    // Máster mono: el mismo canal por los dos lados del EQ, a trozos.
    std::array<float, 256> twin{};
    for (int offset = 0; offset < num_frames; offset += static_cast<int>(twin.size())) {
        const int n = std::min(static_cast<int>(twin.size()), num_frames - offset);
        std::copy(left + offset, left + offset + n, twin.begin());
        master_eq_.process(left + offset, twin.data(), static_cast<std::size_t>(n));
    }
}

void Mixer::rebuild_eq_table(const std::shared_ptr<const Session>& session, bool preserve_realtime_state) {
    std::lock_guard<std::mutex> lock(eq_writer_mutex_);
    const auto* previous = eq_table_.current_for_writer();
    std::vector<TrackEqEntry> entries;
    if (session) {
        for (const auto& song : session->songs) {
            for (const auto& track : song.tracks) {
                // Audio y carpetas (plan track-eq-2, E9).
                if (track.kind != TrackKind::Audio && track.kind != TrackKind::Folder)
                    continue;
                // Igual que la ganancia: con preserve, el valor en vivo de una
                // pista que ya existia manda sobre el de la sesion.
                const TrackEqEntry* kept = nullptr;
                if (preserve_realtime_state && previous) {
                    for (const auto& entry : previous->entries) {
                        if (entry.track_id == track.id) {
                            kept = &entry;
                            break;
                        }
                    }
                }
                entries.push_back(kept ? *kept : TrackEqEntry{ track.id, track.eq });
            }
            // EQ de máster de cada canción (plan track-eq-2, E10).
            for (const auto& region : song.regions) {
                const Id key = master_eq_key(region.id);
                const TrackEqEntry* kept = nullptr;
                if (preserve_realtime_state && previous) {
                    for (const auto& entry : previous->entries) {
                        if (entry.track_id == key) {
                            kept = &entry;
                            break;
                        }
                    }
                }
                if (kept)
                    entries.push_back(*kept);
                else if (region.master_eq)
                    entries.push_back(TrackEqEntry{ key, region.master_eq });
            }
        }
    }
    publish_eq_table_locked(std::move(entries));
}

void Mixer::sync_track_eqs_from_song(const Id& song_id) {
    const auto session = load_session();
    if (!session)
        return;
    std::lock_guard<std::mutex> lock(eq_writer_mutex_);
    std::vector<TrackEqEntry> entries;
    if (const auto* current = eq_table_.current_for_writer())
        entries = current->entries;
    for (const auto& song : session->songs) {
        if (song.id != song_id)
            continue;
        for (const auto& track : song.tracks) {
            if (track.kind != TrackKind::Audio && track.kind != TrackKind::Folder)
                continue;
            bool found = false;
            for (auto& entry : entries) {
                if (entry.track_id == track.id) {
                    entry.params = track.eq;
                    found = true;
                    break;
                }
            }
            if (!found)
                entries.push_back(TrackEqEntry{ track.id, track.eq });
        }
    }
    publish_eq_table_locked(std::move(entries));
}

std::optional<TrackEqParams> Mixer::track_eq_for_test(const Id& track_id) const {
    std::lock_guard<std::mutex> lock(eq_writer_mutex_);
    if (const auto* current = eq_table_.current_for_writer()) {
        for (const auto& entry : current->entries) {
            if (entry.track_id == track_id)
                return entry.params;
        }
    }
    return std::nullopt;
}

void Mixer::process_track_eq(TrackBusSlot& bus, const Track& track, const TrackEqTable* table,
                             float* left, float* right, int frames, bool settled_silent) noexcept {
    sync_track_eq_target(bus, track, table);
    // Pista en silencio asentado: su salida se multiplica por cero, no se
    // procesa. Al volver, los filtros arrancan sin el estado viejo (D6).
    if (settled_silent) {
        bus.eq_was_silent = true;
        return;
    }
    if (bus.eq_was_silent) {
        bus.eq.reset();
        bus.eq_was_silent = false;
    }
    bus.eq.process(left, right, static_cast<std::size_t>(std::max(0, frames)));
    // RTA: después del EQ y antes del fader. Solo una pista coincide, así que
    // hay un único productor por bloque.
    const std::size_t analyzed = analyzer_track_hash_.load(std::memory_order_relaxed);
    if (analyzed != 0 && analyzed == bus.eq_id_hash)
        analyzer_tap_.write(left, right, static_cast<std::size_t>(std::max(0, frames)));
}

void Mixer::sync_track_eq_target(TrackBusSlot& bus, const Track& track,
                                 const TrackEqTable* table) noexcept {
    // Cambio de frecuencia de muestreo: prepare() no aloja ni bloquea, asi
    // que es seguro aqui; deja el EQ apagado y fuerza releer la tabla.
    const double sample_rate = static_cast<double>(clock_->sample_rate());
    bool snap = false;
    if (bus.eq_sample_rate != sample_rate) {
        bus.eq.prepare(sample_rate);
        bus.eq_sample_rate = sample_rate;
        bus.eq_track = nullptr;
        bus.eq_id_hash = 0;
        snap = true;
    }
    // La sesion cambia de puntero en cada swap aunque la pista sea la misma:
    // solo un id distinto es otra pista.
    bool reread = false;
    if (bus.eq_track != &track) {
        const std::size_t id_hash = std::hash<std::string>{}(track.id);
        if (bus.eq_track == nullptr || id_hash != bus.eq_id_hash)
            snap = true;
        bus.eq_track = &track;
        bus.eq_id_hash = id_hash;
        reread = true;
    }
    const std::uint64_t version = table ? table->version : 0;
    if (reread || version != bus.eq_table_version) {
        bus.eq_table_version = version;
        const TrackEqParams* params = nullptr;
        double smoothing_ms = 0.0;
        if (table) {
            for (const auto& entry : table->entries) {
                if (entry.track_id == track.id) {
                    if (entry.params) params = &*entry.params;
                    smoothing_ms = entry.smoothing_ms;
                    break;
                }
            }
        }
        bus.eq.set_target(params ? *params : TrackEqParams{},
                          smoothing_frames_for(smoothing_ms, sample_rate));
        if (snap) {
            bus.eq.snap_to_target();
            bus.eq_was_silent = false;
        }
    }
}

// ── EQ en carpetas (plan track-eq-2, E9) ────────────────────────────────────

namespace {

bool inherits_audio_route(const Track& track) noexcept {
    const std::string_view route = normalize_audio_route(track.audio_to);
    return route.empty() || route_equals(route, "inherit");
}

} // namespace

void Mixer::prepare_folder_eq(std::size_t slot, const Track& folder, const TrackEqTable* table,
                              int frames) noexcept {
    if (slot >= track_buses_.size() || slot >= track_block_state_.size())
        return;
    TrackBusSlot& bus = *track_buses_[slot];
    sync_track_eq_target(bus, folder, table);
    TrackBlockState& st = track_block_state_[slot];
    st.folder_eq_active = !bus.eq.is_transparent();
    st.folder_bus_used = false;
    if (st.folder_eq_active) {
        const std::size_t n = static_cast<std::size_t>(std::max(0, frames));
        std::fill(bus.left.begin(), bus.left.begin() + static_cast<std::ptrdiff_t>(n), 0.f);
        std::fill(bus.right.begin(), bus.right.begin() + static_cast<std::ptrdiff_t>(n), 0.f);
    }
}

int Mixer::folder_eq_destination(const Song& song, std::size_t slot,
                                 std::size_t slots) const noexcept {
    if (slot >= song.tracks.size())
        return -1;
    const Track* current = &song.tracks[slot];
    for (int depth = 0; depth < kMaxFolderDepth; ++depth) {
        // Una pista con salida propia no pasa por el EQ de sus carpetas.
        if (!inherits_audio_route(*current) || current->parent_track_id.empty())
            return -1;
        std::size_t parent = song.tracks.size();
        for (std::size_t i = 0; i < song.tracks.size(); ++i) {
            if (song.tracks[i].id == current->parent_track_id) {
                parent = i;
                break;
            }
        }
        if (parent >= song.tracks.size() || song.tracks[parent].kind != TrackKind::Folder)
            return -1;
        if (parent < slots && parent < track_block_state_.size()
            && track_block_state_[parent].folder_eq_active)
            return static_cast<int>(parent);
        current = &song.tracks[parent];
    }
    return -1;
}

void Mixer::mix_folder_eq_buses(const Song& song, float** output_channels, int num_channels,
                                int num_frames, int output_offset, std::size_t slots) noexcept {
    const std::size_t count = std::min({slots, song.tracks.size(), track_block_state_.size()});
    for (std::size_t index = count; index-- > 0;) {
        TrackBlockState& st = track_block_state_[index];
        if (!st.folder_eq_active)
            continue;
        TrackBusSlot& bus = *track_buses_[index];
        if (!st.folder_bus_used) {
            // Nada sonó dentro: no se procesa y los filtros arrancan limpios
            // cuando vuelva (como una pista en silencio asentado).
            bus.eq_was_silent = true;
            continue;
        }
        if (bus.eq_was_silent) {
            bus.eq.reset();
            bus.eq_was_silent = false;
        }
        float* left = bus.left.data();
        float* right = bus.right.data();
        bus.eq.process(left, right, static_cast<std::size_t>(std::max(0, num_frames)));
        // RTA de la carpeta: después de su EQ. Fase B, un solo hilo; ninguna
        // pista comparte el hash de la carpeta, así que sigue habiendo un
        // único productor por bloque.
        const std::size_t analyzed = analyzer_track_hash_.load(std::memory_order_relaxed);
        if (analyzed != 0 && analyzed == bus.eq_id_hash)
            analyzer_tap_.write(left, right, static_cast<std::size_t>(std::max(0, num_frames)));
        const int parent = folder_eq_destination(song, index, slots);
        if (parent >= 0) {
            TrackBlockState& up = track_block_state_[static_cast<std::size_t>(parent)];
            float* up_l = track_buses_[static_cast<std::size_t>(parent)]->left.data();
            float* up_r = track_buses_[static_cast<std::size_t>(parent)]->right.data();
            if (!up.folder_bus_used) {
                up.folder_bus_used = true;
                up.folder_left_channel = st.folder_left_channel;
                up.folder_right_channel = st.folder_right_channel;
            }
            for (int f = 0; f < num_frames; ++f) {
                up_l[f] += left[f];
                up_r[f] += right[f];
            }
            continue;
        }
        const int left_channel = st.folder_left_channel;
        const int right_channel = st.folder_right_channel;
        for (int f = 0; f < num_frames; ++f) {
            if (right_channel < 0) {
                if (left_channel >= 0 && left_channel < num_channels)
                    output_channels[left_channel][output_offset + f] += 0.5f * (left[f] + right[f]);
            } else {
                if (left_channel >= 0 && left_channel < num_channels)
                    output_channels[left_channel][output_offset + f] += left[f];
                if (right_channel < num_channels)
                    output_channels[right_channel][output_offset + f] += right[f];
            }
        }
    }
}

void Mixer::set_analyzer_track(const Id& track_id) noexcept {
    analyzer_track_hash_.store(track_id.empty() ? 0 : std::hash<std::string>{}(track_id),
                               std::memory_order_relaxed);
}

void Mixer::set_track_gain(const Id& track_id, Gain gain) {
    if (auto* control = control_for_track(track_id))
        control->gain.store(std::max(0.0f, gain), std::memory_order_relaxed);
}

void Mixer::set_track_pan(const Id& track_id, float pan) {
    if (auto* control = control_for_track(track_id))
        control->pan.store(std::clamp(pan, -1.0f, 1.0f), std::memory_order_relaxed);
}

void Mixer::set_track_mute(const Id& track_id, bool mute) {
    if (auto* control = control_for_track(track_id))
        control->mute.store(mute, std::memory_order_relaxed);
}

void Mixer::set_track_solo(const Id& track_id, bool solo) {
    if (auto* control = control_for_track(track_id))
        control->solo.store(solo, std::memory_order_relaxed);
}

void Mixer::start_master_fade(float target_gain, double duration_seconds,
                              float from_gain) noexcept {
    master_fade_from_gain_.store(from_gain < 0.0f ? -1.0f : std::min(from_gain, 1.0f),
                                 std::memory_order_relaxed);
    master_fade_target_gain_.store(std::clamp(target_gain, 0.0f, 1.0f),
                                   std::memory_order_relaxed);
    master_fade_duration_seconds_.store(std::max(0.0, duration_seconds),
                                        std::memory_order_relaxed);
    master_fade_request_seq_.fetch_add(1, std::memory_order_release);
}

void Mixer::set_pause_at_song_end(bool enabled) noexcept {
    pause_at_song_end_.store(enabled, std::memory_order_relaxed);
}

void Mixer::set_song_gap_vamp(bool enabled) noexcept {
    song_gap_vamp_enabled_.store(enabled, std::memory_order_relaxed);
    if (!enabled)
        end_song_gap_vamp();
}

void Mixer::set_track_meter_mode(TrackMeterMode mode) noexcept {
    track_meter_mode_.store(static_cast<int>(mode), std::memory_order_relaxed);
}

TrackMeterMode Mixer::track_meter_mode() const noexcept {
    const int raw = track_meter_mode_.load(std::memory_order_relaxed);
    switch (raw) {
        case static_cast<int>(TrackMeterMode::PostPan):  return TrackMeterMode::PostPan;
        case static_cast<int>(TrackMeterMode::PreFader): return TrackMeterMode::PreFader;
        default:                                         return TrackMeterMode::PostFader;
    }
}

void Mixer::end_song_gap_vamp() noexcept {
    song_gap_vamp_active_.store(false, std::memory_order_release);
}

bool Mixer::song_gap_vamp_active() const noexcept {
    return song_gap_vamp_active_.load(std::memory_order_acquire);
}

void Mixer::push_loop_span(int offset, int frames, Frame timeline_frame, LoopSpanKind kind,
                           const Song* frozen_song) noexcept {
    if (frames <= 0 || loop_span_count_ >= static_cast<int>(loop_spans_.size())) return;
    LoopSpan& span = loop_spans_[static_cast<std::size_t>(loop_span_count_++)];
    span.offset = offset;
    span.frames = frames;
    span.timeline_frame = timeline_frame;
    span.kind = kind;
    span.frozen_song = frozen_song;
}

void Mixer::render_song_gap_vamp(float** output_channels,
                                 int num_channels,
                                 int num_frames,
                                 int output_offset) noexcept {
    if (num_frames <= 0 || num_channels <= 0)
        return;
    std::array<float*, 64> shifted_channels{};
    float** channels = output_channels;
    if (output_offset > 0) {
        if (num_channels > static_cast<int>(shifted_channels.size()))
            return;
        for (int ch = 0; ch < num_channels; ++ch)
            shifted_channels[static_cast<std::size_t>(ch)] = output_channels[ch] + output_offset;
        channels = shifted_channels.data();
    }
    push_loop_span(output_offset, num_frames, song_gap_vamp_frame_, LoopSpanKind::Vamp,
                   &song_gap_vamp_timing_);
    metronome_.render_song(channels, num_channels, num_frames, clock_->sample_rate(),
                           song_gap_vamp_frame_, &song_gap_vamp_timing_,
                           render_output_channels_.data(), render_output_channel_count_);
    song_gap_vamp_frame_ += num_frames;
}

std::optional<Frame> Mixer::song_end_pause_frame(const Session* session,
                                                 int num_frames) const noexcept {
    if (!session || num_frames <= 0
        || (!pause_at_song_end_.load(std::memory_order_relaxed)
            && !song_gap_vamp_enabled_.load(std::memory_order_relaxed)))
        return std::nullopt;
    const auto position = clock_->position();
    if (position.state != TransportState::Playing || clock_->pending_start())
        return std::nullopt;
    // A transition fade heading to silence belongs to a jump the host is about
    // to perform across this boundary (fade-out song changes). Pausing here
    // would swallow the jump the user asked for.
    if (master_gain_target_ <= 0.0f)
        return std::nullopt;

    // Strictly after the current frame: after pausing on a song end the
    // playhead sits on it, and pressing Play must start the next song instead
    // of pausing again on the spot.
    const Frame cur = position.frame;
    const Frame block_end = cur + num_frames;
    std::optional<Frame> earliest;
    for (const auto& song : session->songs) {
        for (const auto& region : song.regions) {
            // Dentro de un medley la canción sigue de corrido en la siguiente.
            if (region.flows_into_next) continue;
            if (region.end_frame > cur && region.end_frame <= block_end
                && (!earliest || region.end_frame < *earliest))
                earliest = region.end_frame;
        }
    }
    return earliest;
}

void Mixer::set_session(std::shared_ptr<const Session> session, bool preserve_realtime_state) {
    store_session(std::move(session));
    rebuild_control_slots(load_session(), preserve_realtime_state);
    rebuild_eq_table(load_session(), preserve_realtime_state);
    prepare_render_resources(kMaxBlockFrames);
    reset_track_meters();
}

void Mixer::swap_session_atomic(std::shared_ptr<const Session> session) noexcept {
    store_session(std::move(session));
}

void Mixer::set_bungee_voice_manager(BungeeVoiceManager* mgr) noexcept {
    bungee_voices_ = mgr;
}

void Mixer::clear_session() {
    store_session(std::shared_ptr<const Session>{});
    reset_track_meters();
}

void Mixer::prepare_render_resources(int max_block_frames) noexcept {
    const int frames = std::clamp(max_block_frames, 1, kMaxBlockFrames);

    // Grow the pool to cover the largest single song in the session. The render
    // loops walk one song's tracks at a time, so the per-song maximum (not the
    // session total) is what has to fit.
    std::size_t needed = kInitialTrackCapacity;
    if (auto session = load_session()) {
        for (const auto& song : session->songs)
            needed = std::max(needed, song.tracks.size());
    }

    // Allocation happens here on the CONTROL thread. Growing either vector
    // reallocates its buffer of pointers, so the audio thread must not be
    // indexing them meanwhile: publish 0 first (release) and it renders silence
    // for the handful of microseconds the growth takes, then raise the count
    // again at the end once every new renderer has its scratch buffers. The
    // boxed slots themselves never move, so a renderer mid-render stays valid.
    // Skip the whole dance when nothing has to grow, which is the common case
    // (same or smaller session) and must not drop audio.
    const bool needs_growth =
        renderers_.size() < needed || track_meters_.size() < needed
        || track_buses_.size() < needed || track_block_state_.size() < needed;
    if (needs_growth) {
        // A block already running is still indexing the vectors about to
        // reallocate: keep new ones out and wait for it. An audio thread stuck
        // for half a second is not something to race against, so give up
        // growing instead.
        if (!begin_pool_resize()) {
            lt_debug_log("mixer: el hilo de audio no solto el bloque; no se amplian las pistas");
            end_pool_resize();
            return;
        }
        renderer_count_.store(0, std::memory_order_release);
    }
    try {
        while (renderers_.size() < needed)
            renderers_.push_back(std::make_unique<TrackRenderer>());
        while (track_meters_.size() < needed)
            track_meters_.push_back(std::make_unique<TrackMeterSlot>());
        // Un bus por ranura. Boxeados igual que los medidores: crecer el vector
        // exterior mueve punteros, nunca los buffers que el hilo de audio pueda
        // estar escribiendo.
        while (track_buses_.size() < needed)
            track_buses_.push_back(std::make_unique<TrackBusSlot>());
        if (track_block_state_.size() < needed)
            track_block_state_.resize(needed);
    } catch (...) {
        // Out of memory: keep whatever we already had. The render loops clamp to
        // renderer_count_ below, so this degrades to "extra tracks stay silent"
        // rather than a crash or an out-of-bounds write.
    }

    std::size_t usable = std::min(renderers_.size(), track_meters_.size());
    usable = std::min(usable, track_buses_.size());
    usable = std::min(usable, track_block_state_.size());
    for (auto& renderer : renderers_)
        renderer->prepare(frames);
    // Los buses se dimensionan al mismo tamano de bloque que los scratch de
    // TrackRenderer. Coste: 2 canales x frames x 4 B por ranura -- 512 frames y
    // 64 ranuras son 256 KB, y con el maximo teorico de 4096 son 2 MB. Es el
    // mismo orden que los 6x block que TrackRenderer ya reserva por ranura, asi
    // que no cambia la clase de consumo del render.
    try {
        // Only the buses that need it: assign() on a bus the audio thread is
        // mixing into would zero it under its feet.
        for (auto& bus : track_buses_) {
            if (bus->left.size() != static_cast<std::size_t>(frames))
                bus->left.assign(static_cast<std::size_t>(frames), 0.0f);
            if (bus->right.size() != static_cast<std::size_t>(frames))
                bus->right.assign(static_cast<std::size_t>(frames), 0.0f);
        }
    } catch (...) {
        // Igual que arriba: si no hay memoria, lo que queda es lo que habia.
        // El bucle se limita a renderer_count_, asi que degrada a silencio en
        // las ranuras nuevas en vez de escribir fuera de rango.
        usable = 0;
        for (const auto& bus : track_buses_) {
            if (bus->left.size() < static_cast<std::size_t>(frames)) break;
            ++usable;
        }
        usable = std::min(usable, std::min(renderers_.size(), track_meters_.size()));
    }
    renderer_count_.store(static_cast<int>(usable), std::memory_order_release);
    if (needs_growth)
        end_pool_resize();
}

bool Mixer::begin_pool_resize() noexcept {
    pool_resizing_.store(true, std::memory_order_relaxed);
    // Pairs with the fence in RenderInFlight: either we see that render in
    // renders_in_flight_, or it sees pool_resizing_ and touches nothing.
    std::atomic_thread_fence(std::memory_order_seq_cst);
    // Blocks last a few ms and leave gaps between them.
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(500);
    while (renders_in_flight_.load(std::memory_order_acquire) != 0) {
        if (std::chrono::steady_clock::now() > deadline)
            return false;
        std::this_thread::yield();
    }
    return true;
}

void Mixer::end_pool_resize() noexcept {
    pool_resizing_.store(false, std::memory_order_release);
}

void Mixer::set_render_thread_count(int threads) {
    // Solo hebra de control. start() para el pool anterior antes de crear el
    // nuevo, asi que cambiar en caliente entre bloques es seguro.
    render_pool_.set_timing_enabled(diag_phases_);
    render_pool_.start(threads);
}

RenderThreadPoolDiagnostics Mixer::render_pool_diagnostics() const noexcept {
    return render_pool_.diagnostics();
}

void Mixer::trigger_crossfade() noexcept {
    fade_.trigger_crossfade();
}

void Mixer::apply_region_master_gain_to_tracks(float** output_channels,
                                               int num_channels,
                                               int num_frames,
                                               int output_offset,
                                               const Session* session,
                                               Frame timeline_frame) noexcept {
    if (!session || num_channels <= 0 || num_frames <= 0)
        return;

    // Master gain times the song's fade in/out, per sample (region_envelope.h).
    // The fades need a per-sample envelope; a block-constant gain would step
    // audibly. Walked in fixed chunks so the scratch buffer lives on the stack.
    std::array<float, kRegionEnvelopeChunk> gains{};
    for (int chunk_start = 0; chunk_start < num_frames; chunk_start += kRegionEnvelopeChunk) {
        const int count = std::min(kRegionEnvelopeChunk, num_frames - chunk_start);
        if (fill_region_envelope(*session, timeline_frame + chunk_start, count, gains.data()))
            continue;
        for (int ch = 0; ch < num_channels; ++ch) {
            if (!output_channels[ch]) continue;
            float* buf = output_channels[ch] + output_offset + chunk_start;
            for (int f = 0; f < count; ++f)
                buf[f] *= gains[static_cast<std::size_t>(f)];
        }
    }
}

void Mixer::capture_region_track_peaks(float** output_channels,
                                       int num_channels,
                                       int num_frames,
                                       int output_offset) noexcept {
    if (num_channels <= 0 || num_frames <= 0)
        return;
    for (int ch = 0; ch < std::min(num_channels, 2); ++ch) {
        if (!output_channels[ch]) continue;
        const float* buf = output_channels[ch] + output_offset;
        float peak = region_block_peaks_[ch];
        for (int f = 0; f < num_frames; ++f)
            peak = std::max(peak, std::abs(buf[f]));
        region_block_peaks_[ch] = peak;
    }
    if (num_channels == 1)
        region_block_peaks_[1] = region_block_peaks_[0];
}

void Mixer::update_region_meters(int num_frames,
                                 const Session* session,
                                 Frame timeline_frame) noexcept {
    // Consume this callback's track peaks whatever happens below.
    const float captured_peaks[2] = {region_block_peaks_[0], region_block_peaks_[1]};
    region_block_peaks_[0] = region_block_peaks_[1] = 0.f;
    if (!session || num_frames <= 0)
        return;

    // Refresh region-slot mapping. The session pointer can swap atomically
    // between blocks (CmdSetRegionMasterGain swaps it), so we rebuild the
    // slot table cheaply per block instead of relying on rebuild_control_slots.
    int region_count = 0;
    int active_index = -1;
    // Plan crossfade (paso 05): en una ventana suenan dos canciones; las dos
    // medidores están activos.
    int second_active_index = -1;
    for (const auto& song : session->songs) {
        for (const auto& region : song.regions) {
            if (region_count >= kMaxRegions) break;
            auto& slot = region_meters_[static_cast<std::size_t>(region_count)];
            slot.region_id = region.id;
            if (timeline_frame >= region.start_frame
                && timeline_frame < region.end_frame) {
                if (active_index < 0) active_index = region_count;
                else second_active_index = region_count;
            }
            ++region_count;
        }
        if (region_count >= kMaxRegions) break;
    }
    region_meter_count_.store(region_count, std::memory_order_release);

    // The active region takes the track-bus peak captured before the click,
    // voice guide and pad were mixed in (L, R; a mono bus feeds both). Every
    // other slot gets a 200ms release so inactive bars decay smoothly toward
    // zero instead of snapping off when the playhead crosses a boundary.
    float block_peaks[2] = {0.f, 0.f};
    if (active_index >= 0) {
        block_peaks[0] = captured_peaks[0];
        block_peaks[1] = captured_peaks[1];
    }

    const int sr = clock_ ? std::max(1, clock_->sample_rate()) : 48000;
    // exp(-num_frames / (release_seconds * sample_rate)), release = 200ms.
    const float release_coef = std::exp(
        -static_cast<float>(num_frames) / (0.2f * static_cast<float>(sr)));

    // Peak follows the block: rise instantly to the new peak if higher,
    // otherwise fall by release_coef. Standard PPM behaviour.
    auto advance = [release_coef](std::atomic<float>& meter, bool active, float block_peak) {
        const float prev = meter.load(std::memory_order_relaxed);
        float next;
        if (active && block_peak >= prev) {
            next = block_peak;
        } else {
            next = prev * release_coef;
            if (!active && next < 1e-6f) next = 0.f;
        }
        meter.store(next, std::memory_order_relaxed);
    };
    for (int i = 0; i < region_count; ++i) {
        auto& slot = region_meters_[static_cast<std::size_t>(i)];
        const bool active = i == active_index || i == second_active_index;
        advance(slot.left_peak, active, block_peaks[0]);
        advance(slot.right_peak, active, block_peaks[1]);
    }
}

std::vector<RegionMeterValues> Mixer::region_meters() const {
    std::vector<RegionMeterValues> values;
    int count = region_meter_count_.load(std::memory_order_acquire);
    count = std::max(0, std::min(count, kMaxRegions));
    values.reserve(static_cast<std::size_t>(count));
    for (int i = 0; i < count; ++i) {
        const auto& slot = region_meters_[static_cast<std::size_t>(i)];
        RegionMeterValues out;
        out.region_id = slot.region_id;
        out.left_peak = slot.left_peak.load(std::memory_order_relaxed);
        out.right_peak = slot.right_peak.load(std::memory_order_relaxed);
        out.peak = std::max(out.left_peak, out.right_peak);
        values.push_back(std::move(out));
    }
    return values;
}

void Mixer::begin_master_fade_block() noexcept {
    const auto seq = master_fade_request_seq_.load(std::memory_order_acquire);
    if (seq != master_fade_applied_seq_) {
        master_fade_applied_seq_ = seq;
        const float from_gain = master_fade_from_gain_.load(std::memory_order_relaxed);
        if (from_gain >= 0.0f)
            master_gain_current_ = from_gain;
        master_gain_start_ = master_gain_current_;
        master_gain_target_ = master_fade_target_gain_.load(std::memory_order_relaxed);
        const double duration = master_fade_duration_seconds_.load(std::memory_order_relaxed);
        const int sr = clock_ ? std::max(1, clock_->sample_rate()) : 48000;
        if (duration <= 0.0) {
            master_gain_current_ = master_gain_target_;
            master_gain_start_ = master_gain_target_;
            master_fade_total_frames_ = 0;
            master_fade_processed_frames_ = 0;
        } else {
            master_fade_total_frames_ = std::max(1, static_cast<int>(std::ceil(duration * sr)));
            master_fade_processed_frames_ = 0;
        }
        jump_debug_log(
            "[LT_JUMP_DEBUG][mixer] start_master_fade current=%.6f target=%.6f duration=%.9f frames=%d\n",
            static_cast<double>(master_gain_start_),
            static_cast<double>(master_gain_target_),
            duration,
            master_fade_total_frames_);
    }

    master_fade_block_start_frames_ = master_fade_processed_frames_;
}

float Mixer::master_fade_gain_at(int frame_in_block) const noexcept {
    if (master_fade_processed_frames_ >= master_fade_total_frames_)
        return master_gain_current_;   // ramp finished (or never started)

    const int index = master_fade_block_start_frames_ + std::max(0, frame_in_block);
    if (index >= master_fade_total_frames_)
        return master_gain_target_;

    const float t = master_fade_total_frames_ <= 1
        ? 1.0f
        : static_cast<float>(index) / static_cast<float>(master_fade_total_frames_ - 1);
    const float eased = t * t * (3.0f - 2.0f * t);
    return master_gain_start_ + (master_gain_target_ - master_gain_start_) * eased;
}

void Mixer::apply_master_fade_to_tracks(float** output_channels,
                                        int num_channels,
                                        int num_frames,
                                        int output_offset) noexcept {
    if (num_channels <= 0 || num_frames <= 0)
        return;

    // Steady unity gain with no ramp running: nothing to do.
    if (master_fade_processed_frames_ >= master_fade_total_frames_ &&
        std::abs(master_gain_current_ - 1.0f) <= 0.000001f)
        return;

    for (int f = 0; f < num_frames; ++f) {
        const float gain = master_fade_gain_at(output_offset + f);
        if (std::abs(gain - 1.0f) <= 0.000001f)
            continue;
        for (int ch = 0; ch < num_channels; ++ch) {
            if (output_channels[ch])
                output_channels[ch][output_offset + f] *= gain;
        }
    }
}

void Mixer::end_master_fade_block(int num_frames) noexcept {
    if (num_frames <= 0)
        return;

    if (master_fade_processed_frames_ < master_fade_total_frames_) {
        master_gain_current_ = master_fade_gain_at(num_frames - 1);
        master_fade_processed_frames_ =
            std::min(master_fade_processed_frames_ + num_frames, master_fade_total_frames_);
        if (master_fade_processed_frames_ >= master_fade_total_frames_)
            master_gain_current_ = master_gain_target_;
    }
}

void Mixer::apply_output_limiter(float** output_channels, int num_channels, int num_frames) noexcept {
    if (num_channels <= 0 || num_frames <= 0)
        return;

    for (int ch = 0; ch < num_channels; ++ch) {
        if (!output_channels[ch])
            continue;
        for (int f = 0; f < num_frames; ++f)
            output_channels[ch][f] = soft_limit_output(output_channels[ch][f]);
    }
}

void Mixer::set_metronome_config(const MetronomeConfig& config) {
    metronome_.set_config(config);
}

void Mixer::set_metronome_enabled(bool enabled) {
    metronome_.set_enabled(enabled);
}

void Mixer::set_metronome_volume(float volume) {
    metronome_.set_volume(volume);
}

MetronomeDiagnostics Mixer::metronome_diagnostics() const {
    return metronome_.diagnostics();
}

void Mixer::set_voice_guide_config(const VoiceGuideConfig& config) {
    voice_guide_.set_config(config);
    cue_preview_.set_output(config.output_route.empty() ? "monitor" : config.output_route,
                            config.volume * VoiceGuideRenderer::kClipGain);
}

void Mixer::set_voice_guide_enabled(bool enabled) {
    voice_guide_.set_enabled(enabled);
}

void Mixer::set_voice_guide_clip_bank(std::shared_ptr<const VoiceGuideClipBank> bank) noexcept {
    voice_guide_.set_clip_bank(std::move(bank));
}

VoiceGuideDiagnostics Mixer::voice_guide_diagnostics() const {
    return voice_guide_.diagnostics();
}

void Mixer::set_pad_config(const PadConfig& config) {
    pad_.set_config(config);
}

void Mixer::set_pad_enabled(bool enabled) {
    pad_.set_enabled(enabled);
}

void Mixer::set_pad_transport_gate(bool open) {
    pad_.set_transport_gate(open);
}

void Mixer::set_pad_volume(float volume) {
    pad_.set_volume(volume);
}

void Mixer::set_pad_clip(std::shared_ptr<const PadClip> clip) noexcept {
    pad_.set_clip(std::move(clip));
}

PadDiagnostics Mixer::pad_diagnostics() const {
    return pad_.diagnostics();
}

VoiceGuideTarget Mixer::announceable_jump_target(const Session* session) const noexcept {
    VoiceGuideTarget target;
    if (!session || !scheduler_) return target;
    auto jump = scheduler_->peek_announceable_jump(*session, *clock_);
    if (jump && jump->has_marker_target) {
        target.active = true;
        // The count lands at the jump's TRIGGER frame (the moment of the jump,
        // in the current playback position) while naming the DESTINATION section.
        target.at_frame = jump->trigger_frame;
        // Where the destination marker sits on the timeline — used to pick up any
        // dynamic cues attached to it so they are announced too (e.g. jumping to
        // a "Solo" that has a "Guitar" cue on the same downbeat).
        target.destination_frame = jump->target_frame;
        target.kind = jump->target_kind;
        target.variant = jump->target_variant;
    }
    return target;
}

MeterValues Mixer::meters() const noexcept {
    MeterValues m;
    m.left_peak  = meter_l_.load(std::memory_order_relaxed);
    m.right_peak = meter_r_.load(std::memory_order_relaxed);
    m.left_rms   = meter_l_rms_.load(std::memory_order_relaxed);
    m.right_rms  = meter_r_rms_.load(std::memory_order_relaxed);
    return m;
}

#if LT_ENGINE_ENABLE_E2E_CAPTURE
std::size_t Mixer::capture_output_samples(std::vector<float>& out,
                                          int& sample_rate_out) const {
    const std::uint64_t write =
        capture_write_frames_.load(std::memory_order_acquire);
    sample_rate_out = capture_sample_rate_.load(std::memory_order_relaxed);

    const std::size_t available =
        static_cast<std::size_t>(std::min<std::uint64_t>(write, kCaptureFrames));
    out.clear();
    out.resize(available * 2);
    const std::uint64_t start = write - available;
    for (std::size_t i = 0; i < available; ++i) {
        const std::size_t slot =
            static_cast<std::size_t>((start + i) % kCaptureFrames) * 2;
        out[i * 2] = capture_ring_[slot];
        out[i * 2 + 1] = capture_ring_[slot + 1];
    }
    return available;
}
#endif

std::vector<TrackMeterValues> Mixer::track_meters() const {
    std::vector<TrackMeterValues> values;
    auto session = load_session();
    if (!session) return values;
    Frame frame = clock_ ? clock_->position().frame : 0;
    const Song* active_song = nullptr;
    for (const auto& song : session->songs) {
        if (frame >= song.start_frame && frame < song.end_frame) {
            active_song = &song;
            break;
        }
    }
    if (!active_song && !session->songs.empty()) {
        active_song = &session->songs.front();
    }
    if (!active_song) return values;

    int count = static_cast<int>(std::min<std::size_t>(active_song->tracks.size(),
                                                       track_meters_.size()));
    values.reserve(static_cast<std::size_t>(count));
    for (int i = 0; i < count; ++i) {
        TrackMeterValues meter;
        meter.track_id = active_song->tracks[static_cast<std::size_t>(i)].id;
        meter.left_peak = track_meters_[i]->left_peak.load(std::memory_order_relaxed);
        meter.right_peak = track_meters_[i]->right_peak.load(std::memory_order_relaxed);
        meter.left_rms = track_meters_[i]->left_rms.load(std::memory_order_relaxed);
        meter.right_rms = track_meters_[i]->right_rms.load(std::memory_order_relaxed);
        values.push_back(std::move(meter));
    }
    return values;
}

void Mixer::reset_track_meters() noexcept {
    int count = track_meter_count_.load(std::memory_order_relaxed);
    count = std::max(0, std::min(count, static_cast<int>(track_meters_.size())));
    for (int i = 0; i < count; ++i) {
        track_meters_[i]->left_peak.store(0.f, std::memory_order_relaxed);
        track_meters_[i]->right_peak.store(0.f, std::memory_order_relaxed);
        track_meters_[i]->left_rms.store(0.f, std::memory_order_relaxed);
        track_meters_[i]->right_rms.store(0.f, std::memory_order_relaxed);
    }
}

void Mixer::update_ancestor_folder_meters(const Song& song,
                                          const Track& track,
                                          float left_peak,
                                          float right_peak,
                                          float left_rms,
                                          float right_rms,
                                          const std::array<int, kMaxFolderDepth>* precomputed_ancestors,
                                          bool apply_folder_faders,
                                          std::size_t song_slot_base) noexcept {
    // En PostFader cada carpeta mide DESPUES de su propio fader: lo que le llega
    // de la hija se escala por el volumen/mute de cada carpeta que se cruza al
    // subir (la de fuera tambien lleva el de la de dentro, como dos grupos
    // anidados). En los otros modos la carpeta acumula lo que marcan sus hijas.
    float scale = 1.0f;
    auto accumulate = [&](std::size_t meter_index, float folder_gain, bool folder_mute) noexcept {
        if (apply_folder_faders)
            scale *= folder_mute ? 0.0f : std::max(0.0f, folder_gain);
        auto& meter = *track_meters_[meter_index];
        atomic_max_relaxed(meter.left_peak, left_peak * scale);
        atomic_max_relaxed(meter.right_peak, right_peak * scale);
        atomic_max_relaxed(meter.left_rms, left_rms * scale);
        atomic_max_relaxed(meter.right_rms, right_rms * scale);
    };
    if (precomputed_ancestors) {
        for (int depth = 0; depth < kMaxFolderDepth; ++depth) {
            const int parent_index = (*precomputed_ancestors)[static_cast<std::size_t>(depth)];
            if (parent_index < 0 || static_cast<std::size_t>(parent_index) >= track_meters_.size()) break;
            float folder_gain = 1.0f;
            bool folder_mute = false;
            if (apply_folder_faders) {
                const std::size_t map = song_slot_base + static_cast<std::size_t>(parent_index);
                const int slot = map < control_slot_for_renderer_.size()
                    ? control_slot_for_renderer_[map] : -1;
                if (slot >= 0 && static_cast<std::size_t>(slot) < controls_.size()) {
                    const auto& control = *controls_[static_cast<std::size_t>(slot)];
                    folder_gain = control.gain.load(std::memory_order_relaxed);
                    folder_mute = control.mute.load(std::memory_order_relaxed);
                } else if (static_cast<std::size_t>(parent_index) < song.tracks.size()) {
                    folder_gain = song.tracks[static_cast<std::size_t>(parent_index)].gain;
                    folder_mute = song.tracks[static_cast<std::size_t>(parent_index)].mute;
                }
            }
            accumulate(static_cast<std::size_t>(parent_index), folder_gain, folder_mute);
        }
        return;
    }
    const Track* current = &track;
    int depth = 0;
    while (!current->parent_track_id.empty() && depth < kMaxFolderDepth) {
        const auto parent = std::find_if(
            song.tracks.begin(), song.tracks.end(),
            [&](const Track& candidate) {
                return candidate.id == current->parent_track_id;
            });
        if (parent == song.tracks.end() || parent->kind != TrackKind::Folder)
            break;

        const auto parent_index = static_cast<std::size_t>(
            std::distance(song.tracks.begin(), parent));
        if (parent_index >= track_meters_.size())
            break;

        // Sin tabla de ranuras publicada (ventana de reconstruccion): los
        // valores de la sesion, como hace effective_controls_from_session.
        accumulate(parent_index, parent->gain, parent->mute);

        current = &(*parent);
        ++depth;
    }
}

int    Mixer::callback_count()       const noexcept { return callback_count_.load(std::memory_order_relaxed); }
double Mixer::callback_duration_ms() const noexcept { return callback_duration_ms_.load(std::memory_order_relaxed); }
double Mixer::callback_duration_max_ms() const noexcept { return callback_duration_max_ms_.load(std::memory_order_relaxed); }
double Mixer::callback_load_percent() const noexcept { return callback_load_percent_.load(std::memory_order_relaxed); }
std::uint64_t Mixer::callback_over_budget_count() const noexcept { return callback_over_budget_count_.load(std::memory_order_relaxed); }
std::uint64_t Mixer::callback_deadline_miss_count() const noexcept { return callback_deadline_miss_count_.load(std::memory_order_relaxed); }
std::uint64_t Mixer::rendered_track_count() const noexcept { return rendered_track_count_.load(std::memory_order_relaxed); }
std::uint64_t Mixer::skipped_track_count() const noexcept { return skipped_track_count_.load(std::memory_order_relaxed); }
std::uint64_t Mixer::non_finite_track_blocks() const noexcept { return non_finite_track_blocks_.load(std::memory_order_relaxed); }
std::uint64_t Mixer::scheduled_jump_executed_count() const noexcept { return scheduled_jump_executed_count_.load(std::memory_order_relaxed); }
std::uint64_t Mixer::song_end_pause_count() const noexcept { return song_end_pause_count_.load(std::memory_order_relaxed); }

Frame Mixer::take_pending_scheduled_jump() noexcept {
    const Frame f = pending_scheduled_jump_frame_.load(std::memory_order_acquire);
    if (f == kNoJumpPending) return kNoJumpPending;
    // Use compare_exchange to ensure only one control thread call "wins" the jump.
    Frame expected = f;
    if (pending_scheduled_jump_frame_.compare_exchange_strong(
            expected, kNoJumpPending, std::memory_order_acq_rel))
        return f;
    return kNoJumpPending;
}

Frame Mixer::take_pending_prepared_jump() noexcept {
    return pending_prepared_jump_frame_.exchange(kNoJumpPending, std::memory_order_acq_rel);
}

} // namespace lt
