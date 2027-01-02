#include <lt_engine/core/problems.h>
#include <lt_engine/render/pad_renderer.h>
#include <lt_engine/core/fs_path.h>
#include <lt_engine/devices/device_channel_layout.h>

#include <lt_engine/sources/audio_decoder.h>

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <iterator>
#include <system_error>
#include <string>
#include <utility>

namespace lt {

namespace {

// Shortest swap: what a key change takes with the crossfade set to 0. Both
// clips overlap for 12 ms, without a silent midpoint.
constexpr double kPadSwapCrossfadeSeconds = 0.012;
// A change that arrives during a long crossfade cannot wait for it, nor can the
// two voices be dropped for a third: the louder one wins within this time (half
// of it at most) and the new change crossfades from there.
constexpr double kPadInterruptedSwapSeconds = 0.12;
constexpr float kPadSilentGain = 0.000001f;
constexpr double kPadGainRampSeconds = 0.005;

void copy_text(std::array<char, 64>& dst, const std::string& text) noexcept {
    std::fill(dst.begin(), dst.end(), '\0');
    const std::size_t count = std::min(dst.size() - 1, text.size());
    std::memcpy(dst.data(), text.data(), count);
}

std::string array_text(const std::array<char, 64>& src) {
    return std::string(src.data());
}

std::string normalize_route(std::string route) {
    std::transform(route.begin(), route.end(), route.begin(),
                   [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    route.erase(route.begin(), std::find_if(route.begin(), route.end(), [](unsigned char c) {
        return std::isspace(c) == 0;
    }));
    route.erase(std::find_if(route.rbegin(), route.rend(), [](unsigned char c) {
        return std::isspace(c) == 0;
    }).base(), route.end());
    return route;
}

// Filesystem-safe stem for each of the 12 keys (sharp spelling avoids '#').
const char* key_stem(int key) noexcept {
    switch (key) {
        case 0:  return "C";
        case 1:  return "Cs";
        case 2:  return "D";
        case 3:  return "Ds";
        case 4:  return "E";
        case 5:  return "F";
        case 6:  return "Fs";
        case 7:  return "G";
        case 8:  return "Gs";
        case 9:  return "A";
        case 10: return "As";
        case 11: return "B";
        default: return nullptr;
    }
}

bool file_exists(const std::string& path) noexcept {
    if (FILE* f = open_file(path, "rb")) {
        std::fclose(f);
        return true;
    }
    return false;
}

// Rate a clip's frames are at; an unknown one is read at the device rate.
double clip_rate(const PadClip& clip, double device_rate) noexcept {
    return clip.sample_rate > 0.0 ? clip.sample_rate : device_rate;
}

// The file decoded for a key. Probes the shipped/decodable formats in
// preference order: WAV first (what a download or a user key installs, cheaper
// to decode than MP3), then the compressed ones. Empty when none exists.
std::string resolve_pad_key_path(const std::string& pads_dir,
                                 const std::string& pad_id,
                                 int key) {
    const char* stem = key_stem(key);
    if (pads_dir.empty() || pad_id.empty() || !stem) return {};
    const std::string base = pads_dir + "/" + pad_id + "/" + stem;
    static const char* kExts[] = {".wav", ".flac", ".mp3", ".ogg", ".m4a", ".aac"};
    for (const char* ext : kExts) {
        std::string candidate = base + ext;
        if (file_exists(candidate)) return candidate;
    }
    return {};
}

} // namespace

// ── Clip loading (off the audio thread) ──────────────────────────────────────

std::shared_ptr<PadClip> load_pad_clip(const std::string& pads_dir,
                                       const std::string& pad_id,
                                       int key,
                                       int target_sample_rate) {
    auto clip = std::make_shared<PadClip>();
    clip->key = key;
    clip->sample_rate = static_cast<double>(target_sample_rate);

    const char* stem = key_stem(key);
    if (pads_dir.empty() || pad_id.empty() || !stem || target_sample_rate <= 0)
        return clip;  // empty

    const std::string path = resolve_pad_key_path(pads_dir, pad_id, key);
    if (path.empty()) {
        report_problem("pad failed to load: " + pads_dir + "/" + pad_id + "/" + stem
                       + ".wav: no such file");
        return clip;
    }

    int channels = 0;
    Frame duration = 0;
    int native_rate = 0;
    // Native rate: no offline resample. That step (r8brain over every frame of
    // an 11-minute pack, 44.1k file on a 48k device) was most of the wait when
    // switching packs; render() now steps through the clip at the device rate.
    auto decoded = decode_file_to_float32(path, /*target_sample_rate=*/0, &channels,
                                          &duration, {}, {}, &native_rate);
    if (!decoded.is_ok() || channels <= 0) {
        report_problem("pad failed to load: " + path + ": "
                       + (decoded.is_ok() ? std::string("no audio channels") : decoded.error()));
        return clip;  // empty on failure
    }
    if (native_rate > 0) clip->sample_rate = static_cast<double>(native_rate);

    clip->channels = std::min(channels, 2);  // we only ever mix a stereo pair
    if (channels <= 2) {
        clip->samples = decoded.unwrap();
        clip->channels = channels;
    } else {
        // Downmix >2 channels to interleaved stereo (front L/R average of rest).
        const std::vector<float>& in = decoded.unwrap();
        const std::size_t frames = in.size() / static_cast<std::size_t>(channels);
        clip->samples.assign(frames * 2, 0.0f);
        for (std::size_t f = 0; f < frames; ++f) {
            float l = 0.0f;
            float r = 0.0f;
            for (int c = 0; c < channels; ++c) {
                float s = in[f * static_cast<std::size_t>(channels)
                              + static_cast<std::size_t>(c)];
                if (c % 2 == 0) l += s; else r += s;
            }
            const int left_ch = (channels + 1) / 2;
            const int right_ch = channels / 2;
            clip->samples[f * 2] = left_ch ? l / static_cast<float>(left_ch) : 0.0f;
            clip->samples[f * 2 + 1] = right_ch ? r / static_cast<float>(right_ch) : 0.0f;
        }
        clip->channels = 2;
    }
    return clip;
}

std::string pad_clip_source_signature(const std::string& pads_dir,
                                      const std::string& pad_id,
                                      int key) {
    const std::string path = resolve_pad_key_path(pads_dir, pad_id, key);
    if (path.empty()) return {};
    std::error_code ec;
    const std::filesystem::path fs_path(native_path(path));
    const auto size = std::filesystem::file_size(fs_path, ec);
    if (ec) return {};
    const auto mtime = std::filesystem::last_write_time(fs_path, ec);
    if (ec) return {};
    // El libc++ de Apple cuenta file_time_type con __int128 y to_string no
    // tiene sobrecarga para él (ambigua: rompió el build de iOS). Como firma
    // basta con 64 bits: en nanosegundos da hasta el año 2262.
    return path + "|" + std::to_string(size) + "|" +
           std::to_string(static_cast<long long>(mtime.time_since_epoch().count()));
}

// ── Config ───────────────────────────────────────────────────────────────────

void PadRenderer::set_config(const PadConfig& config) {
    set_enabled(config.enabled);
    stop_with_transport_.store(config.stop_with_transport, std::memory_order_release);
    // Turning the option off must not leave a closed gate behind (the pad would
    // stay silent forever with the switch on). The Mixer reopens it every block
    // anyway, but be explicit so a stopped transport recovers immediately.
    if (!config.stop_with_transport)
        set_transport_gate(true);
    set_volume(config.volume);
    set_fade_in_seconds(config.fade_in_seconds);
    set_fade_out_seconds(config.fade_out_seconds);
    set_crossfade_seconds(config.crossfade_seconds);
    key_.store(std::clamp(config.key, 0, 11), std::memory_order_release);
    copy_text(pad_id_, config.pad_id);

    std::string route = normalize_route(config.output_route.empty() ? "master"
                                                                     : config.output_route);
    copy_text(output_route_, route);
    if (route.rfind("ext:", 0) == 0) {
        route_mode_.store(static_cast<int>(RouteMode::Ext), std::memory_order_release);
        std::string spec = route.substr(4);
        auto dash = spec.find('-');
        int start = 0;
        int end = 0;
        try {
            if (dash == std::string::npos) {
                start = end = std::max(0, std::stoi(spec));
            } else {
                start = std::max(0, std::stoi(spec.substr(0, dash)));
                end = std::max(start, std::stoi(spec.substr(dash + 1)));
            }
        } catch (...) {
            start = 2;
            end = 3;
        }
        route_start_.store(start, std::memory_order_release);
        route_end_.store(end, std::memory_order_release);
    } else if (route == "monitor") {
        route_mode_.store(static_cast<int>(RouteMode::Monitor), std::memory_order_release);
        route_start_.store(2, std::memory_order_release);
        route_end_.store(3, std::memory_order_release);
    } else {
        route_mode_.store(static_cast<int>(RouteMode::Master), std::memory_order_release);
        route_start_.store(0, std::memory_order_release);
        route_end_.store(1, std::memory_order_release);
    }
}

void PadRenderer::set_enabled(bool enabled) {
    enabled_.store(enabled, std::memory_order_release);
}

void PadRenderer::set_transport_gate(bool open) {
    transport_gate_.store(open, std::memory_order_release);
}

void PadRenderer::set_volume(float volume) {
    volume_.store(std::clamp(volume, 0.0f, kMaxAuxGain), std::memory_order_release);
}

void PadRenderer::set_fade_in_seconds(float seconds) {
    // Clamp to a sane musical range; 0 keeps the near-instant default.
    fade_in_seconds_.store(std::clamp(seconds, 0.0f, 30.0f), std::memory_order_release);
}

void PadRenderer::set_fade_out_seconds(float seconds) {
    fade_out_seconds_.store(std::clamp(seconds, 0.0f, 30.0f), std::memory_order_release);
}

void PadRenderer::set_crossfade_seconds(float seconds) {
    crossfade_seconds_.store(std::clamp(seconds, 0.0f, 30.0f), std::memory_order_release);
}

PadConfig PadRenderer::config() const {
    PadConfig config;
    config.enabled = enabled_.load(std::memory_order_acquire);
    config.volume = volume_.load(std::memory_order_acquire);
    config.fade_in_seconds = fade_in_seconds_.load(std::memory_order_acquire);
    config.fade_out_seconds = fade_out_seconds_.load(std::memory_order_acquire);
    config.crossfade_seconds = crossfade_seconds_.load(std::memory_order_acquire);
    config.output_route = array_text(output_route_);
    config.key = key_.load(std::memory_order_acquire);
    config.pad_id = array_text(pad_id_);
    return config;
}

void PadRenderer::set_clip(std::shared_ptr<const PadClip> clip) noexcept {
    if (clip) {
        std::lock_guard<std::mutex> lock(kept_clips_mutex_);
        kept_clips_.push_back(clip);
    }
    clip_present_.store(clip != nullptr && !clip->empty(), std::memory_order_release);
    clip_key_.store(clip ? clip->key : -1, std::memory_order_release);
#if !defined(_MSC_VER)
    std::atomic_store_explicit(&clip_, std::move(clip), std::memory_order_release);
#else
    clip_.store(std::move(clip), std::memory_order_release);
#endif
    // Signal the audio thread to reset its read cursor to the new clip's start.
    clip_seq_.fetch_add(1, std::memory_order_release);
}

void PadRenderer::collect_retired() {
    std::vector<std::shared_ptr<const PadClip>> unused;
    {
        std::lock_guard<std::mutex> lock(kept_clips_mutex_);
        auto in_use = [](const auto& clip) { return clip.use_count() > 1; };
        const auto first = std::stable_partition(kept_clips_.begin(), kept_clips_.end(), in_use);
        std::move(first, kept_clips_.end(), std::back_inserter(unused));
        kept_clips_.erase(first, kept_clips_.end());
    }
    // A count of 1 is ours alone: nobody can take a new reference from it. The
    // fence pairs with the audio thread's release of its own.
    std::atomic_thread_fence(std::memory_order_acquire);
}

// ── Render ───────────────────────────────────────────────────────────────────

void PadRenderer::render(float** output_channels,
                         int num_channels,
                         int num_frames,
                         double sample_rate,
                         const int* active_output_channels,
                         int active_output_channel_count) noexcept {
    if (num_channels <= 0 || num_frames <= 0 || sample_rate <= 0.0) return;

    // The user's switch AND the transport gate. The gate is open unless the
    // user asked the pad to follow the transport, so it normally reduces to
    // `enabled`. Folding them together here means a transport stop reuses the
    // exact same edge detection, fade-out and mute path as a manual disable —
    // while `enabled_` (what the UI shows) is left untouched.
    const bool enabled = enabled_.load(std::memory_order_acquire) &&
                         transport_gate_.load(std::memory_order_acquire);
    const float volume = volume_.load(std::memory_order_acquire);
    const float target_gain = enabled ? volume : 0.0f;
    const float fade_in_seconds = fade_in_seconds_.load(std::memory_order_acquire);
    const float fade_out_seconds = fade_out_seconds_.load(std::memory_order_acquire);

    // Pick the level-ramp duration from the enabled edge: a soft entrance on
    // enable, a soft exit on disable, and the fast default for volume tweaks
    // (and whenever the corresponding fade is 0). On any change to the target we
    // (re)capture a constant linear per-sample step so the fade is a straight
    // ramp across however many blocks it spans, not an ever-slowing tail.
    const bool enable_edge = enabled && !was_enabled_;
    const bool disable_edge = !enabled && was_enabled_;
    was_enabled_ = enabled;

    if (target_gain != current_output_gain_ && gain_step_ == 0.0f) {
        // A level change is pending but no ramp is in flight — start one.
        double ramp_seconds = kPadGainRampSeconds;
        if (enable_edge && fade_in_seconds > 0.0f) {
            ramp_seconds = fade_in_seconds;
        } else if (disable_edge && fade_out_seconds > 0.0f) {
            ramp_seconds = fade_out_seconds;
        }
        const double ramp_frames = std::max(1.0, sample_rate * ramp_seconds);
        gain_step_ = static_cast<float>(
            std::abs(target_gain - current_output_gain_) / ramp_frames);
    } else if (enable_edge && fade_in_seconds > 0.0f) {
        // A soft entrance always (re)arms its own slow ramp even mid-flight.
        const double ramp_frames = std::max(1.0, sample_rate * fade_in_seconds);
        gain_step_ = static_cast<float>(volume / ramp_frames);
    } else if (disable_edge && fade_out_seconds > 0.0f) {
        const double ramp_frames = std::max(1.0, sample_rate * fade_out_seconds);
        gain_step_ = static_cast<float>(current_output_gain_ / ramp_frames);
    }

    const bool silent = current_output_gain_ <= kPadSilentGain;
    if (silent && outgoing_clip_) {
        // A swap caught by a fade-out: nobody hears the old key any more, so it
        // must not come back when the pad does.
        outgoing_clip_.reset();
        outgoing_read_frame_ = 0.0;
        crossfade_step_ = 0.0;
    }
    if (!enabled && silent) {
        copy_text(muted_reason_, "disabled");
        return;
    }

    // The newest decoded clip becomes the incoming voice while the previous
    // one remains audible for the brief overlap.
#if !defined(_MSC_VER)
    std::shared_ptr<const PadClip> pending =
        std::atomic_load_explicit(&clip_, std::memory_order_acquire);
#else
    std::shared_ptr<const PadClip> pending = clip_.load(std::memory_order_acquire);
#endif

    // Detect a newly decoded key or pack.
    const std::uint64_t seq = clip_seq_.load(std::memory_order_acquire);
    const bool pending_usable = pending && !pending->empty();
    if (seq != applied_clip_seq_ && pending_usable && outgoing_clip_) {
        // Mid-crossfade: settle on the louder voice first (see
        // kPadInterruptedSwapSeconds) and adopt the newest clip once it is alone.
        if (crossfade_progress_ < 0.5) {
            std::swap(active_clip_, outgoing_clip_);
            std::swap(read_frame_, outgoing_read_frame_);
            crossfade_progress_ = 1.0 - crossfade_progress_;
        }
        crossfade_step_ = std::max(
            crossfade_step_, 1.0 / (sample_rate * kPadInterruptedSwapSeconds));
    } else if (seq != applied_clip_seq_) {
        applied_clip_seq_ = seq;
        if (pending_usable) {
            double start_frame = 0.0;
            if (active_clip_) {
                // Same point in time in the new clip, whose rate may differ.
                const double pending_frames = static_cast<double>(
                    pending->samples.size() / static_cast<std::size_t>(pending->channels));
                const double old_rate = clip_rate(*active_clip_, sample_rate);
                const double pending_rate = clip_rate(*pending, sample_rate);
                if (pending_frames > 0.0)
                    start_frame = std::fmod(read_frame_ * pending_rate / old_rate,
                                            pending_frames);
            }
            double swap_seconds = kPadSwapCrossfadeSeconds;
            if (active_clip_ && !silent) {
                // Adopt now while retaining the old clip as the outgoing voice.
                outgoing_clip_ = active_clip_;
                outgoing_read_frame_ = read_frame_;
                swap_seconds = std::max(
                    swap_seconds,
                    static_cast<double>(crossfade_seconds_.load(std::memory_order_acquire)));
            }
            // Coming from silence there is no outgoing voice: it only fades in.
            active_clip_ = pending;
            read_frame_ = start_frame;
            crossfade_progress_ = 0.0;
            crossfade_step_ = 1.0 / std::max(1.0, sample_rate * swap_seconds);
        }
    }

    const std::shared_ptr<const PadClip>& clip = active_clip_;
    if (!clip || clip->empty()) {
        copy_text(muted_reason_, "no_clip");
        return;
    }
    if (silent && clip->key >= 0 && clip->key != key_.load(std::memory_order_acquire)) {
        // Turned on in another key whose clip is still being decoded (an
        // automation cue does this): wait for it instead of opening with the
        // previous key and sliding to the right one.
        copy_text(muted_reason_, "waiting_clip");
        return;
    }

    // Resolve the configured output route (same scheme as the metronome / voice
    // guide: master = main pair, monitor = 2-3 when present, ext = explicit).
    int left = 0;
    int right = std::min(1, num_channels - 1);
    const int mode = route_mode_.load(std::memory_order_acquire);
    if (mode == static_cast<int>(RouteMode::Monitor)) {
        if (num_channels >= 4) {
            left = 2;
            right = 3;
            copy_text(route_resolved_, "monitor");
        } else {
            copy_text(route_resolved_, "monitor_fallback_master");
        }
    } else if (mode == static_cast<int>(RouteMode::Ext)) {
        const int mapped_left = device_layout::callback_channel_for_physical(
            route_start_.load(std::memory_order_acquire), active_output_channels,
            active_output_channel_count, num_channels);
        const int mapped_right = device_layout::callback_channel_for_physical(
            route_end_.load(std::memory_order_acquire), active_output_channels,
            active_output_channel_count, num_channels);
        if (mapped_left >= 0 && mapped_right >= 0) {
            left = mapped_left;
            right = mapped_right;
            copy_text(route_resolved_, "ext");
        } else {
            copy_text(route_resolved_, "ext_fallback_master");
        }
    } else {
        copy_text(route_resolved_, "master");
    }
    copy_text(muted_reason_, "");

    // Immutable playback data for each voice. `step` is how many clip frames
    // one output frame advances: the clip stays at its file's rate.
    auto clip_params = [sample_rate](const std::shared_ptr<const PadClip>& c,
                                     int& ch_out, std::int64_t& total_out,
                                     const float*& data_out, std::int64_t& xfade_out,
                                     double& step_out) {
        ch_out = c ? c->channels : 0;
        total_out = c && ch_out > 0
            ? static_cast<std::int64_t>(c->samples.size() / static_cast<std::size_t>(ch_out))
            : 0;
        data_out = c ? c->samples.data() : nullptr;
        const double rate = c ? clip_rate(*c, sample_rate) : sample_rate;
        step_out = rate / sample_rate;
        // Loop-seam crossfade so the wrap is click-free (20 ms of the clip).
        xfade_out = total_out > 0
            ? std::min<std::int64_t>(total_out / 4,
                                     static_cast<std::int64_t>(rate * 0.020))
            : 0;
    };

    int ch = 0;
    std::int64_t total_frames = 0;
    const float* data = nullptr;
    std::int64_t xfade = 0;
    double step = 1.0;
    clip_params(clip, ch, total_frames, data, xfade, step);

    int outgoing_ch = 0;
    std::int64_t outgoing_total_frames = 0;
    const float* outgoing_data = nullptr;
    std::int64_t outgoing_xfade = 0;
    double outgoing_step = 1.0;
    clip_params(outgoing_clip_, outgoing_ch, outgoing_total_frames,
                outgoing_data, outgoing_xfade, outgoing_step);

    // Fallback per-sample step if none was armed above (e.g. gain already at
    // target when a fresh clip arrives): the fast default keeps behaviour intact.
    const float default_step = static_cast<float>(
        1.0 / std::max(1.0, sample_rate * kPadGainRampSeconds));

    // One frame of the looped clip as heard: inside the seam the tail blends
    // into the head. Indices past the end continue where the loop resumes.
    auto frame_at = [](const float* clip_data, int clip_channels,
                       std::int64_t clip_frames, std::int64_t seam_xfade,
                       std::int64_t index, float& left_sample, float& right_sample) {
        std::int64_t pos = index;
        if (pos < 0) pos = 0;
        if (pos >= clip_frames) {
            const std::int64_t span = clip_frames - seam_xfade;
            pos = span > 0 ? seam_xfade + (pos - clip_frames) % span : pos % clip_frames;
        }
        left_sample = clip_data[pos * clip_channels];
        right_sample = clip_channels >= 2 ? clip_data[pos * clip_channels + 1] : left_sample;
        if (seam_xfade > 0 && pos >= clip_frames - seam_xfade) {
            const std::int64_t into = pos - (clip_frames - seam_xfade);
            const float t = static_cast<float>(into) / static_cast<float>(seam_xfade);
            const float head_left = clip_data[into * clip_channels];
            const float head_right = clip_channels >= 2
                ? clip_data[into * clip_channels + 1]
                : head_left;
            left_sample = left_sample * (1.0f - t) + head_left * t;
            right_sample = right_sample * (1.0f - t) + head_right * t;
        }
    };

    // 4-point Hermite between the frames around a fractional position. At an
    // integer position (clip and device at the same rate) it is that frame
    // exactly, so nothing changes in the common case.
    auto sample_clip = [&frame_at](const float* clip_data, int clip_channels,
                                   std::int64_t clip_frames, std::int64_t seam_xfade,
                                   double position, float& left_sample,
                                   float& right_sample) {
        left_sample = 0.0f;
        right_sample = 0.0f;
        if (!clip_data || clip_channels <= 0 || clip_frames <= 0) return;

        const std::int64_t i1 = static_cast<std::int64_t>(position);
        const float t = static_cast<float>(position - static_cast<double>(i1));
        frame_at(clip_data, clip_channels, clip_frames, seam_xfade, i1,
                 left_sample, right_sample);
        if (t <= 0.0f) return;

        float l0, r0, l2, r2, l3, r3;
        frame_at(clip_data, clip_channels, clip_frames, seam_xfade, i1 - 1, l0, r0);
        frame_at(clip_data, clip_channels, clip_frames, seam_xfade, i1 + 1, l2, r2);
        frame_at(clip_data, clip_channels, clip_frames, seam_xfade, i1 + 2, l3, r3);
        auto hermite = [t](float y0, float y1, float y2, float y3) {
            const float c1 = 0.5f * (y2 - y0);
            const float c2 = y0 - 2.5f * y1 + 2.0f * y2 - 0.5f * y3;
            const float c3 = 0.5f * (y3 - y0) + 1.5f * (y1 - y2);
            return ((c3 * t + c2) * t + c1) * t + y1;
        };
        left_sample = hermite(l0, left_sample, l2, l3);
        right_sample = hermite(r0, right_sample, r2, r3);
    };

    constexpr float kHalfPi = 1.57079632679489661923f;

    for (int f = 0; f < num_frames; ++f) {
        // Linear ramp toward the target at the armed step (or the fast default).
        if (current_output_gain_ != target_gain) {
            const float step = gain_step_ > 0.0f ? gain_step_ : default_step;
            if (current_output_gain_ < target_gain) {
                current_output_gain_ = std::min(target_gain, current_output_gain_ + step);
            } else {
                current_output_gain_ = std::max(target_gain, current_output_gain_ - step);
            }
            if (current_output_gain_ == target_gain)
                gain_step_ = 0.0f;  // ramp complete; next change re-arms
        }

        // Constant-power overlap. There is no shared silent midpoint between
        // the outgoing and incoming voices.
        float incoming_mix = 1.0f;
        float outgoing_mix = 0.0f;
        if (crossfade_step_ > 0.0) {
            const float progress = static_cast<float>(crossfade_progress_);
            incoming_mix = std::sin(progress * kHalfPi);
            outgoing_mix = outgoing_clip_
                ? std::cos(progress * kHalfPi)
                : 0.0f;
        }

        float incoming_left = 0.0f;
        float incoming_right = 0.0f;
        sample_clip(data, ch, total_frames, xfade, read_frame_,
                    incoming_left, incoming_right);

        float outgoing_left = 0.0f;
        float outgoing_right = 0.0f;
        if (outgoing_mix > 0.0f) {
            sample_clip(outgoing_data, outgoing_ch, outgoing_total_frames,
                        outgoing_xfade, outgoing_read_frame_,
                        outgoing_left, outgoing_right);
        }

        const float g = current_output_gain_;
        const float sl = (incoming_left * incoming_mix
                          + outgoing_left * outgoing_mix) * g;
        const float sr = (incoming_right * incoming_mix
                          + outgoing_right * outgoing_mix) * g;

        output_channels[left][f] += sl;
        if (right != left)
            output_channels[right][f] += sr;

        read_frame_ += step;
        if (read_frame_ >= static_cast<double>(total_frames))
            read_frame_ = static_cast<double>(xfade) +
                          (read_frame_ - static_cast<double>(total_frames));

        if (outgoing_clip_) {
            outgoing_read_frame_ += outgoing_step;
            if (outgoing_read_frame_ >= static_cast<double>(outgoing_total_frames))
                outgoing_read_frame_ = static_cast<double>(outgoing_xfade) +
                    (outgoing_read_frame_ - static_cast<double>(outgoing_total_frames));
        }

        if (crossfade_step_ > 0.0) {
            crossfade_progress_ += crossfade_step_;
            if (crossfade_progress_ >= 1.0) {
                crossfade_step_ = 0.0;
                outgoing_clip_.reset();
                outgoing_read_frame_ = 0.0;
            }
        }
    }
}

PadDiagnostics PadRenderer::diagnostics() const {
    PadDiagnostics d;
    d.enabled = enabled_.load(std::memory_order_acquire);
    d.volume = volume_.load(std::memory_order_acquire);
    d.route_resolved = array_text(route_resolved_);
    d.key = key_.load(std::memory_order_acquire);
    d.pad_id = array_text(pad_id_);
    d.clip_loaded = clip_present_.load(std::memory_order_acquire);
    d.clip_key = clip_key_.load(std::memory_order_acquire);
    d.current_gain = current_output_gain_;
    d.muted_reason = array_text(muted_reason_);
    return d;
}

} // namespace lt
