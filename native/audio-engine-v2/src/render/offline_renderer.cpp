#include <lt_engine/render/offline_renderer.h>
#include <lt_engine/render/track_eq.h>
#include <lt_engine/render/fade_curve.h>
#include <lt_engine/core/denormals.h>

#include <lt_engine/core/fs_path.h>
#include <lt_engine/pitch/bungee_pitch_voice.h>
#include <lt_engine/pitch/rubberband_clip_voice.h>
#include <lt_engine/pitch/voice_priming.h>
#include <lt_engine/render/mix_math.h>
#include <lt_engine/render/pitch_resolution.h>
#include <lt_engine/render/region_envelope.h>
#include <lt_engine/session/session.h>
#include <lt_engine/session/session_adapter.h>
#include <lt_engine/sources/audio_decoder.h>
#include <lt_engine/sources/resampler.h>
#include <lt_engine/sources/source_manager.h>

#include "session/track_eq_json.h"

#include <nlohmann/json.hpp>

#if defined(__ANDROID__)
#include <android/log.h>
#else
#include <lt_engine/debug/logging.h>
#endif

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <memory>
#include <unordered_map>
#include <unordered_set>

namespace lt {

namespace {

using json = nlohmann::json;

// Output frames per render step. Any size gives the same audio for the Direct
// and Varispeed paths (both are closed-form in the timeline frame); it only
// sets how often the per-block decisions (path, region master gain, mono
// detection) are re-evaluated, which the realtime mixer does per callback.
constexpr int kBlockFrames = 1024;
// Bungee input headroom: a warp ratio of up to 4 feeds 4x the output block.
// Same sizing as TrackRenderer::prepare.
constexpr int kMaxInFrames = kBlockFrames * 4;
// Longest range accepted. The mix bus lives in RAM (2 floats per frame), so
// this bounds memory at ~2.6 GB even at 96 kHz. A song is minutes long; three
// hours is a whole concert and far past anything the UI can ask for.
constexpr double kMaxRenderSeconds = 3.0 * 60.0 * 60.0;

const char* const kCancelled = "cancelled";

std::pair<float, float> pan_render_bus(float left, float right, float pan) {
    pan = clamp_pan(pan);
    const float to_left = std::max(0.0f, -pan);
    const float to_right = std::max(0.0f, pan);
    return {left * (1.0f - to_left * 0.5f - to_right) + right * to_left * 0.5f,
            right * (1.0f - to_right * 0.5f - to_left) + left * to_right * 0.5f};
}

// Where the time goes, per track. On Android it lands in logcat under
// LTRender, the only place a phone's numbers can be read; elsewhere it goes to
// the engine's debug log.
void render_log(const char* fmt, ...) {
    va_list args;
    va_start(args, fmt);
#if defined(__ANDROID__)
    __android_log_vprint(ANDROID_LOG_INFO, "LTRender", fmt, args);
#else
    lt_debug_vlog(fmt, args);
#endif
    va_end(args);
}

double ms_since(std::chrono::steady_clock::time_point start) {
    return std::chrono::duration<double, std::milli>(
        std::chrono::steady_clock::now() - start).count();
}

// ── Source windows ─────────────────────────────────────────────────────────
//
// Only the part of a file a clip actually plays is decoded, at the render
// rate, into two planes (mono duplicated, extra channels dropped — the same
// two channels the realtime renderer reads). Decoding whole files would put a
// 27-stem song at ~3 GB of floats, which a phone cannot hold.
struct WindowedAudio {
    Frame origin = 0;           // absolute source frame of l[0]/r[0]
    Frame source_frames = 0;    // whole source length at the render rate
    std::vector<float> l;
    std::vector<float> r;

    Frame window_end() const noexcept {
        return origin + static_cast<Frame>(l.size());
    }

    // Fill `frames` frames from absolute source frame `start`. Anything outside
    // the decoded window — or outside the file — is silence, which is what the
    // realtime source returns past its end.
    int read(Frame start, int frames, float* out_l, float* out_r) const noexcept {
        for (int i = 0; i < frames; ++i) {
            const Frame f = start + i;
            if (f >= origin && f < window_end()) {
                const auto idx = static_cast<std::size_t>(f - origin);
                out_l[i] = l[idx];
                out_r[i] = r[idx];
            } else {
                out_l[i] = 0.0f;
                out_r[i] = 0.0f;
            }
        }
        return frames;
    }
};

// Decode [window_start, window_end) of `path`, in render-rate frames.
//
// First choice is the engine's own PCM cache of the source at this rate: the
// conversion playback already paid for. Reading it is a plain file read;
// decoding the original again is not — on Android an MP3 goes through
// MediaCodec at ~8x realtime (measured on a Galaxy Tab A7: 32-37 s per
// 4:45 track), which is what made a render take minutes. The cache is used
// back to the original. The cache is accepted by the same rule playback uses
// to reuse it (SourceManager::try_install_from_cache_file: right rate, some
// frames), plus "nobody in this process is writing it right now". A cache
// only ends up with frames once its write is finalised, so a file that is
// still growing reads as empty and is skipped either way.
//
// Otherwise, when the file already runs at the render rate the decoder seeks
// straight to the window, and if not it streams from frame 0 through the same
// stateful resampler that fills the realtime PCM cache and keeps only the
// window: a resampler started mid-file never lines up with one started at
// frame 0 (measured), and the export must line up with what the cache plays.
//
// `on_progress` gets the fraction of the window decoded; false cancels.
Result<WindowedAudio> decode_window(const Id& source_id,
                                    const std::string& path,
                                    int sample_rate,
                                    Frame window_start,
                                    Frame window_end,
                                    const std::function<bool(double)>& on_progress) {
    const auto decode_started = std::chrono::steady_clock::now();
    std::unique_ptr<AudioDecoder> decoder;
    const char* origin_label = "original";
    const std::string cached = pcm_cache_file_for(source_id, path, sample_rate);
    if (!pcm_cache_write_in_progress(cached)) {
        if (auto cache_decoder = make_decoder(cached);
            cache_decoder && cache_decoder->open(cached).is_ok()) {
            const AudioFileInfo cache_info = cache_decoder->info();
            if (cache_info.original_sample_rate == sample_rate
                && cache_info.channel_count > 0
                && cache_info.duration_frames > 0) {
                decoder = std::move(cache_decoder);
                origin_label = "engine PCM cache";
            } else {
                cache_decoder->close();
            }
        }
    }
    if (!decoder) {
        decoder = make_decoder(path);
        if (!decoder)
            return Result<WindowedAudio>::err("no decoder for " + path);
        auto opened = decoder->open(path);
        if (opened.is_err())
            return Result<WindowedAudio>::err(opened.error());
    }

    const AudioFileInfo info = decoder->info();
    const int channels = std::max(1, info.channel_count);
    const int original_rate = info.original_sample_rate > 0 ? info.original_sample_rate
                                                            : sample_rate;
    const bool same_rate = original_rate == sample_rate;

    WindowedAudio audio;
    audio.source_frames = same_rate
        ? info.duration_frames
        : static_cast<Frame>(std::llround(static_cast<double>(info.duration_frames)
                                          * sample_rate / original_rate));
    window_start = std::clamp<Frame>(window_start, 0, std::max<Frame>(0, audio.source_frames));
    window_end = std::clamp<Frame>(window_end, window_start,
                                   std::max<Frame>(window_start, audio.source_frames));
    audio.origin = window_start;
    const auto window_frames = static_cast<std::size_t>(window_end - window_start);
    audio.l.assign(window_frames, 0.0f);
    audio.r.assign(window_frames, 0.0f);
    if (window_frames == 0)
        return Result<WindowedAudio>::ok(std::move(audio));

    constexpr int kChunk = 16384;
    std::vector<float> interleaved(static_cast<std::size_t>(kChunk) * channels);

    // Store interleaved frames that start at absolute render-rate frame `at`.
    auto store = [&](const float* frames, Frame count, Frame at) {
        for (Frame i = 0; i < count; ++i) {
            const Frame f = at + i;
            if (f < window_start || f >= window_end) continue;
            const auto idx = static_cast<std::size_t>(f - window_start);
            const float* frame = frames + static_cast<std::size_t>(i) * channels;
            audio.l[idx] = frame[0];
            audio.r[idx] = channels >= 2 ? frame[1] : frame[0];
        }
    };

    if (same_rate) {
        if (window_start > 0) {
            auto sought = decoder->seek(window_start);
            if (sought.is_err())
                return Result<WindowedAudio>::err(sought.error());
        }
        Frame at = window_start;
        while (at < window_end) {
            const int want = static_cast<int>(std::min<Frame>(kChunk, window_end - at));
            const int got = decoder->read_frames(interleaved.data(), want);
            if (got <= 0) break;
            store(interleaved.data(), got, at);
            at += got;
            if (on_progress && !on_progress(static_cast<double>(at - window_start)
                                            / static_cast<double>(window_frames)))
                return Result<WindowedAudio>::err(kCancelled);
        }
    } else {
        auto resampler = make_streaming_resampler(channels, original_rate, sample_rate);
        std::vector<float> resampled;
        Frame produced = 0;
        bool eof = false;
        while (!eof && produced < window_end) {
            const int got = decoder->read_frames(interleaved.data(), kChunk);
            eof = got <= 0;
            resampled.clear();
            const Frame out = resampler->process_chunk(interleaved.data(),
                                                       std::max(0, got), eof, resampled);
            if (out > 0) {
                store(resampled.data(), out, produced);
                produced += out;
            }
            if (on_progress && !on_progress(std::min(1.0, static_cast<double>(produced)
                                                     / static_cast<double>(window_end))))
                return Result<WindowedAudio>::err(kCancelled);
        }
    }
    decoder->close();
    render_log("decode %s from %s (%s): %d Hz (%s), window %.1f s at %.1f s, %.0f ms\n",
               path.c_str(), origin_label, cached.c_str(), original_rate,
               same_rate ? "direct seek" : "resampled from 0",
               static_cast<double>(window_frames) / sample_rate,
               static_cast<double>(window_start) / sample_rate, ms_since(decode_started));
    return Result<WindowedAudio>::ok(std::move(audio));
}

// ── Per-clip render state ──────────────────────────────────────────────────

struct ClipRuntime {
    const Clip*   clip = nullptr;
    WindowedAudio audio;
    bool          readable = false;
    // Stretched path only. Built lazily on the first block the clip plays
    // through Bungee, primed exactly like BungeeVoiceManager's
    // build_voice_for_spec.
    std::unique_ptr<BungeePitchVoice> voice;
    // Same role when the request asks for Rubber Band R3 instead.
    std::unique_ptr<RubberBandClipVoice> r3;
};

struct Scratch {
    std::vector<float> clip_l, clip_r;   // one clip's block (TrackRenderer::scratch_)
    std::vector<float> in_l, in_r;       // Bungee / varispeed input
    std::vector<float> bus_l, bus_r;     // the track bus for this block

    Scratch()
        : clip_l(kBlockFrames), clip_r(kBlockFrames),
          in_l(kMaxInFrames), in_r(kMaxInFrames),
          bus_l(kBlockFrames), bus_r(kBlockFrames) {}
};

// Source-frame span a clip may read while it plays [overlap_start,
// overlap_end), padded for Bungee's pipeline lead and the priming pass.
struct SourceWindow {
    Frame start = 0;
    Frame end = 0;
};

SourceWindow clip_source_window(const Track& track,
                                           const Clip& clip,
                                           const Song& song,
                                           Frame overlap_start,
                                           Frame overlap_end,
                                           int sample_rate) {
    double k_min = 1.0;
    double k_max = 1.0;
    for (const Frame probe : {overlap_start, std::max(overlap_start, overlap_end - 1)}) {
        const auto d = resolve_pitch_render_decision(track, clip, song, probe);
        double k = 1.0;
        if (d.path == ClipPathKind::Varispeed) k = d.pitch_scale;
        else if (d.path == ClipPathKind::Stretched) k = d.warp_time_ratio;
        if (!(k > 0.0) || !std::isfinite(k)) k = 1.0;
        k_min = std::min(k_min, k);
        k_max = std::max(k_max, k);
    }
    const double off0 = static_cast<double>(overlap_start - clip.timeline_start_frame);
    const double off1 = static_cast<double>(overlap_end - clip.timeline_start_frame);
    // One second each side covers the Bungee lead (~5-10k frames) with room.
    const Frame margin = static_cast<Frame>(sample_rate) + 16384;
    double lo = off0 * k_min;
    double hi = off1 * k_max;
    // Automatización de tempo: el mapa da los extremos exactos.
    if (warp_map_region_at(song, overlap_start) || warp_map_region_at(song, overlap_end - 1)) {
        const double m0 = clip_source_offset_frames(song, clip, overlap_start, 1.0);
        const double m1 = clip_source_offset_frames(song, clip, overlap_end, 1.0);
        lo = std::min(lo, std::min(m0, m1));
        hi = std::max(hi, std::max(m0, m1));
    }
    const Frame a = clip.source_start_frame + static_cast<Frame>(std::floor(lo)) - margin;
    const Frame b = clip.source_start_frame + static_cast<Frame>(std::ceil(hi)) + margin;
    return {a, b};
}

// Mirror of TrackRenderer::prepare_clip_block.
struct ClipBlock {
    int   block_offset = 0;
    Frame source_frame = 0;
    int   frames_to_read = 0;
};

bool prepare_clip_block(const Clip& clip, Frame timeline_frame, int block_frames,
                        ClipBlock& out) noexcept {
    const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
    if (timeline_frame >= clip_end) return false;
    if (timeline_frame + block_frames <= clip.timeline_start_frame) return false;

    int block_offset = 0;
    Frame source_frame = clip.source_start_frame;
    if (timeline_frame < clip.timeline_start_frame) {
        block_offset = static_cast<int>(clip.timeline_start_frame - timeline_frame);
    } else {
        source_frame = clip.source_start_frame + (timeline_frame - clip.timeline_start_frame);
    }
    int frames_to_read = block_frames - block_offset;
    frames_to_read = std::min(frames_to_read,
                              static_cast<int>(clip_end - (timeline_frame + block_offset)));
    if (frames_to_read <= 0) return false;
    out.block_offset = block_offset;
    out.source_frame = source_frame;
    out.frames_to_read = frames_to_read;
    return true;
}

// Mirror of TrackRenderer::render_path_varispeed.
void render_varispeed(const ClipRuntime& cr, const ClipBlock& cb, double pitch_scale,
                      Scratch& s) noexcept {
    const Clip& clip = *cr.clip;
    const long long timeline_offset_in_clip =
        static_cast<long long>(cb.source_frame - clip.source_start_frame);
    const double source_start = static_cast<double>(clip.source_start_frame)
        + static_cast<double>(timeline_offset_in_clip) * pitch_scale;
    const int frames_needed = static_cast<int>(std::ceil(
        static_cast<double>(cb.frames_to_read) * pitch_scale)) + 1;
    if (frames_needed <= 0 || frames_needed > kMaxInFrames) {
        std::fill_n(s.clip_l.begin(), cb.frames_to_read, 0.0f);
        std::fill_n(s.clip_r.begin(), cb.frames_to_read, 0.0f);
        return;
    }
    const Frame read_start_floor = static_cast<Frame>(std::floor(source_start));
    // The window reader returns silence before frame 0 and past the end, which
    // is what the realtime path's explicit zero-padding produces.
    cr.audio.read(read_start_floor, frames_needed, s.in_l.data(), s.in_r.data());
    const double cursor0 = source_start - static_cast<double>(read_start_floor);
    for (int i = 0; i < cb.frames_to_read; ++i) {
        const double pos = cursor0 + static_cast<double>(i) * pitch_scale;
        const int idx0 = static_cast<int>(std::floor(pos));
        if (idx0 < 0 || idx0 + 1 >= frames_needed) {
            s.clip_l[static_cast<std::size_t>(i)] = 0.0f;
            s.clip_r[static_cast<std::size_t>(i)] = 0.0f;
            continue;
        }
        const float frac = static_cast<float>(pos - static_cast<double>(idx0));
        const auto i0 = static_cast<std::size_t>(idx0);
        s.clip_l[static_cast<std::size_t>(i)] = s.in_l[i0] + (s.in_l[i0 + 1] - s.in_l[i0]) * frac;
        s.clip_r[static_cast<std::size_t>(i)] = s.in_r[i0] + (s.in_r[i0 + 1] - s.in_r[i0]) * frac;
    }
}

// Build and prime a Bungee voice so its next output is `source_frame`.
// Mirror of build_voice_for_spec in bungee_voice_manager.cpp.
Result<void> build_voice(ClipRuntime& cr, Frame source_frame, double pitch_scale,
                         double time_ratio, int sample_rate) {
    auto voice = std::make_unique<BungeePitchVoice>();
    // Bungee by name: a render must not depend on the live playback backend.
    if (!voice->configure(sample_rate, 2, kMaxInFrames, PitchBackend::Bungee))
        return Result<void>::err(
            "time-stretch (Bungee) is not available in this build, so a song with "
            "warp cannot be rendered");
    voice_priming::warm(*voice, sample_rate, 2, kMaxInFrames, time_ratio, pitch_scale);
    const WindowedAudio& audio = cr.audio;
    const voice_priming::SourceSpanReader read =
        [&audio](Frame start, int frames, float* const* into) {
            return audio.read(start, frames, into[0], into[1]);
        };
    const auto aligned = voice_priming::align_on_source(
        *voice, audio.source_frames, read, source_frame, 2, kMaxInFrames,
        pitch_scale, time_ratio);
    voice->set_feed_anchor(static_cast<long long>(aligned.anchor),
                           static_cast<long long>(aligned.fed_through));
    voice->arm_fade_in(0);
    cr.voice = std::move(voice);
    return Result<void>::ok();
}

// Mirror of TrackRenderer::render_path_stretched (minus its diagnostics).
Result<void> render_stretched(ClipRuntime& cr, const ClipBlock& cb,
                              Semitones effective_semitones, double warp_time_ratio,
                              int sample_rate, Scratch& s, const Song& song,
                              bool use_rubberband) {
    const Clip& clip = *cr.clip;
    const double safe_ratio = warp_time_ratio > 0.0 ? warp_time_ratio : 1.0;
    const double pitch_scale = std::pow(2.0, static_cast<double>(effective_semitones) / 12.0);
    const long long clip_source_start = static_cast<long long>(clip.source_start_frame);
    const long long timeline_offset = static_cast<long long>(cb.source_frame) - clip_source_start;

    // Misma regla que el directo: con automatización, el mapa de la región.
    const Frame view_start = clip.timeline_start_frame + static_cast<Frame>(timeline_offset);
    if (use_rubberband) {
        const WindowedAudio& audio = cr.audio;
        const RubberBandClipVoice::SourceReader read =
            [&audio](Frame start, int frames, float* const* into) {
                audio.read(start, frames, into[0], into[1]);
            };
        if (!cr.r3) {
            const Frame first_source_frame = static_cast<Frame>(
                clip_source_start
                + std::llround(clip_source_offset_frames(song, clip, view_start, safe_ratio)));
            auto voice = std::make_unique<RubberBandClipVoice>();
            if (!voice->start(sample_rate, pitch_scale, safe_ratio, first_source_frame, read))
                return Result<void>::err(
                    "Rubber Band is not available in this build, so the prepared "
                    "pitch cannot be rendered with the high-quality engine");
            cr.r3 = std::move(voice);
        }
        const Frame through = static_cast<Frame>(
            clip_source_start
            + std::llround(clip_source_offset_frames(
                song, clip, view_start + cb.frames_to_read, safe_ratio)));
        cr.r3->render(read, through, cb.frames_to_read, pitch_scale,
                      s.clip_l.data(), s.clip_r.data());
        return Result<void>::ok();
    }
    if (!cr.voice) {
        const Frame first_source_frame = static_cast<Frame>(
            clip_source_start
            + std::llround(clip_source_offset_frames(song, clip, view_start, safe_ratio)));
        auto built = build_voice(cr, first_source_frame, pitch_scale, safe_ratio, sample_rate);
        if (built.is_err())
            return built;
    }
    BungeePitchVoice& bv = *cr.voice;

    const long long required_fed_through =
        clip_source_start
        + std::llround(clip_source_offset_frames(
            song, clip, view_start + cb.frames_to_read, safe_ratio))
        + bv.feed_lead_frames();
    long long feed_wanted = required_fed_through - bv.fed_through();
    if (feed_wanted < 0 || feed_wanted > kMaxInFrames) {
        bv.reanchor_feed(required_fed_through);
        feed_wanted = 0;
    }
    const int feed_frames = static_cast<int>(feed_wanted);
    if (feed_frames > 0)
        cr.audio.read(static_cast<Frame>(bv.fed_through()), feed_frames,
                      s.in_l.data(), s.in_r.data());

    const float* in_ptrs[2] = {s.in_l.data(), s.in_r.data()};
    float* out_ptrs[2] = {s.clip_l.data(), s.clip_r.data()};
    const int produced = bv.render_block(in_ptrs, feed_frames, out_ptrs,
                                         cb.frames_to_read, pitch_scale);
    bv.advance_fed_through(feed_frames);
    if (produced < cb.frames_to_read) {
        std::fill(s.clip_l.begin() + std::max(0, produced),
                  s.clip_l.begin() + cb.frames_to_read, 0.0f);
        std::fill(s.clip_r.begin() + std::max(0, produced),
                  s.clip_r.begin() + cb.frames_to_read, 0.0f);
    }
    return Result<void>::ok();
}

// Mirror of TrackRenderer::finalise_clip_block. The mixer passes a unity track
// gain to the renderer and applies the track's own gain downstream, so only
// the clip gain belongs here.
void finalise_clip_block(const Clip& clip, const ClipBlock& cb, Scratch& s) noexcept {
    const int read = cb.frames_to_read;
    const Frame played = cb.source_frame - clip.source_start_frame;
    if (clip.fade_in_frames > 0) {
        for (int f = 0; f < read; ++f) {
            const Frame pos = played + f;
            if (pos < clip.fade_in_frames) {
                const float g = render::fade_curve_gain(
                    static_cast<float>(pos) / clip.fade_in_frames,
                    clip.fade_in_curve_x, clip.fade_in_curve_y);
                s.clip_l[static_cast<std::size_t>(f)] *= g;
                s.clip_r[static_cast<std::size_t>(f)] *= g;
            }
        }
    }
    if (clip.fade_out_frames > 0) {
        for (int f = 0; f < read; ++f) {
            const Frame pos = played + f;
            const Frame from_end = clip.length_frames - pos;
            if (from_end < clip.fade_out_frames && from_end >= 0) {
                const float g = render::fade_curve_gain(
                    static_cast<float>(from_end) / clip.fade_out_frames,
                    clip.fade_out_curve_x, clip.fade_out_curve_y);
                s.clip_l[static_cast<std::size_t>(f)] *= g;
                s.clip_r[static_cast<std::size_t>(f)] *= g;
            }
        }
    }
    float* dst_l = s.bus_l.data() + cb.block_offset;
    float* dst_r = s.bus_r.data() + cb.block_offset;
    for (int f = 0; f < read; ++f) {
        dst_l[f] += s.clip_l[static_cast<std::size_t>(f)] * clip.gain;
        dst_r[f] += s.clip_r[static_cast<std::size_t>(f)] * clip.gain;
    }
}

// Folder-chained gain and pan, as Mixer::effective_controls_from_session reads
// them from the session. Mute and solo are not consulted (see the header).
std::pair<float, float> effective_gain_pan(const Song& song, const Track& track) noexcept {
    constexpr int kMaxFolderDepth = 8;   // Mixer::kMaxFolderDepth
    float gain = 1.0f;
    float pan = 0.0f;
    const Track* current = &track;
    int depth = 0;
    while (current && depth < kMaxFolderDepth) {
        gain *= current->gain;
        pan = clamp_pan(pan + current->pan);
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
    return {gain, pan};
}

const Source* find_source(const Session& session, const Id& id) {
    for (const auto& source : session.sources)
        if (source.id == id) return &source;
    return nullptr;
}

// ── Automation ─────────────────────────────────────────────────────────────

// Piecewise-linear envelope value at `t` (Rust's render_automation writes the
// keys with the same reading: the last key at or before `t`, interpolated
// toward the next; two keys at one instant are a step).
float linear_at(const std::vector<OfflineKey>& keys, double t, float fallback) noexcept {
    if (keys.empty()) return fallback;
    if (t < keys.front().seconds) return keys.front().value;
    std::size_t lo = 0;
    std::size_t hi = keys.size();
    while (hi - lo > 1) {               // last index with seconds <= t
        const std::size_t mid = (lo + hi) / 2;
        if (keys[mid].seconds <= t) lo = mid;
        else hi = mid;
    }
    const OfflineKey& key = keys[lo];
    if (lo + 1 >= keys.size()) return key.value;
    const OfflineKey& next = keys[lo + 1];
    if (!(next.seconds > key.seconds)) return key.value;
    const double f = std::clamp((t - key.seconds) / (next.seconds - key.seconds), 0.0, 1.0);
    return key.value + (next.value - key.value) * static_cast<float>(f);
}

bool step_at(const std::vector<OfflineKey>& keys, double t) noexcept {
    bool value = false;
    for (const auto& key : keys) {
        if (key.seconds > t) break;
        value = key.value > 0.5f;
    }
    return value;
}

struct AutomationIndex {
    const OfflineAutomation* automation = nullptr;
    std::unordered_map<Id, const OfflineTrackAutomation*> by_track;
    bool solo_automated = false;

    const OfflineTrackAutomation* find(const Id& id) const noexcept {
        const auto it = by_track.find(id);
        return it == by_track.end() ? nullptr : it->second;
    }
};

// A track's gain and pan at output second `t` under the automation: the
// folder chain as effective_gain_pan walks it, with each track's own keys in
// place of its session values, then mute and solo (only for keyed tracks, see
// the header) and the master fade.
std::pair<float, float> automated_gain_pan(const Song& song, const Track& track, double t,
                                           const AutomationIndex& ai,
                                           bool apply_mixer) noexcept {
    constexpr int kMaxFolderDepth = 8;   // Mixer::kMaxFolderDepth
    float gain = 1.0f;
    float pan = 0.0f;
    bool muted = false;
    bool eligible = false;
    const Track* current = &track;
    int depth = 0;
    while (current && depth < kMaxFolderDepth) {
        const OfflineTrackAutomation* keys = ai.find(current->id);
        if (apply_mixer) {
            gain *= keys ? linear_at(keys->gain, t, current->gain) : current->gain;
            pan = clamp_pan(pan + (keys ? linear_at(keys->pan, t, current->pan) : current->pan));
        }
        if (keys && step_at(keys->mute, t)) muted = true;
        if (keys && step_at(keys->solo, t)) eligible = true;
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
    if (ai.solo_automated && !eligible) {
        for (const auto& other : song.tracks) {
            const OfflineTrackAutomation* keys = ai.find(other.id);
            if (keys && step_at(keys->solo, t)) {
                gain = 0.0f;
                break;
            }
        }
    }
    if (muted) gain = 0.0f;
    gain *= linear_at(ai.automation->master_gain, t, 1.0f);
    return {gain, pan};
}

// A stretch of timeline frames and where it lands in the output.
struct FrameSegment {
    Frame start = 0;
    Frame end = 0;
    Frame out = 0;
};

struct RenderContext {
    const OfflineRenderRequest& request;
    const Session& session;
    Frame range_start = 0;   // union of the segments: what the clips decode
    Frame range_end = 0;
    // Progress bookkeeping: one unit per track (or cue layer) per output.
    double units_done = 0.0;
    double units_total = 1.0;
    const OfflineRenderProgress& progress;
    OfflineRenderReport& report;
    std::vector<FrameSegment> segments;
    Frame total_out = 0;
    const AutomationIndex* automation = nullptr;   // null = constant controls

    double out_seconds(Frame out_frame) const noexcept {
        return static_cast<double>(out_frame) / static_cast<double>(request.sample_rate);
    }

    bool report_progress(double unit_fraction) const {
        if (!progress) return true;
        const double fraction = (units_done + unit_fraction) / std::max(1.0, units_total);
        return progress(std::clamp(fraction, 0.0, 1.0));
    }
};

// Render one track across the range and add it to the output bus.
Result<void> render_track(RenderContext& ctx, const Song& song, const Track& track,
                          float* acc_l, float* acc_r) {
    const int sample_rate = ctx.request.sample_rate;
    const bool apply_mixer = ctx.request.apply_mixer;

    const auto decode_started = std::chrono::steady_clock::now();
    std::size_t clip_count = 0;
    for (const auto& clip : track.clips)
        if (clip.timeline_start_frame < ctx.range_end
            && clip.timeline_start_frame + clip.length_frames > ctx.range_start)
            ++clip_count;
    std::vector<ClipRuntime> clips;
    for (const auto& clip : track.clips) {
        const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
        const Frame overlap_start = std::max(ctx.range_start, clip.timeline_start_frame);
        const Frame overlap_end = std::min(ctx.range_end, clip_end);
        if (overlap_end <= overlap_start) continue;

        ClipRuntime cr;
        cr.clip = &clip;
        const Source* source = find_source(ctx.session, clip.source_id);
        const std::string path = source && !source->file_path.empty() ? source->file_path
                                                                        : clip.source_id;
        const SourceWindow window = clip_source_window(track, clip, song, overlap_start,
                                                       overlap_end, sample_rate);
        // Decoding is the first half of this track's share of the bar, split
        // evenly between its clips; mixing is the second half.
        const std::size_t clip_index = clips.size();
        const auto on_decode = [&](double fraction) {
            return ctx.report_progress(0.5 * (static_cast<double>(clip_index) + fraction)
                                       / static_cast<double>(std::max<std::size_t>(1, clip_count)));
        };
        auto decoded = decode_window(clip.source_id, path, sample_rate, window.start,
                                     window.end, on_decode);
        if (decoded.is_err() && decoded.error() == kCancelled)
            return Result<void>::err(kCancelled);
        if (decoded.is_ok()) {
            cr.audio = decoded.take();
            cr.readable = true;
        } else {
            ++ctx.report.missing_clips;
            if (std::find(ctx.report.missing_files.begin(), ctx.report.missing_files.end(),
                          path) == ctx.report.missing_files.end())
                ctx.report.missing_files.push_back(path);
        }
        clips.push_back(std::move(cr));
    }

    const double decode_ms = ms_since(decode_started);
    const auto dsp_started = std::chrono::steady_clock::now();
    int path_blocks[3] = {0, 0, 0};

    std::pair<float, float> controls{1.0f, 0.0f};
    if (apply_mixer)
        controls = effective_gain_pan(song, track);
    const auto [track_gain, track_pan] = controls;

    // EQ de la pista (plan track-eq, D7): el MISMO render/track_eq.h que el
    // mezclador en vivo, en el mismo punto (antes del modo de canal, la
    // ganancia y el paneo). Arranca ya en sus parámetros: un render no empieza
    // con un fundido. Es parte de la mezcla, así que sigue a apply_mixer: el
    // análisis de una pista oye la fuente, no el EQ.
    //
    // Cambios de EQ de cues y escenas (plan track-eq-2, E4): `set_target` con
    // la duración de la rampa en el frame de salida exacto, partiendo el
    // bloque si cae dentro. Con cambios, el EQ existe aunque arranque apagado.
    const OfflineTrackAutomation* track_keys =
        (apply_mixer && ctx.automation) ? ctx.automation->find(track.id) : nullptr;
    const std::vector<OfflineEqChange>* eq_changes =
        (track_keys && !track_keys->eq.empty()) ? &track_keys->eq : nullptr;
    std::size_t next_eq_change = 0;
    std::unique_ptr<TrackEq> eq;
    if (apply_mixer && (track.eq || eq_changes)) {
        eq = std::make_unique<TrackEq>();
        eq->prepare(static_cast<double>(sample_rate));
        eq->set_target(track.eq ? *track.eq : TrackEqParams{});
        eq->snap_to_target();
        if (eq->is_transparent() && !eq_changes)
            eq.reset();
    }
    const auto eq_change_frame = [&](const OfflineEqChange& change) {
        return static_cast<Frame>(std::llround(change.seconds * static_cast<double>(sample_rate)));
    };
    // Procesa [0, n) del bus aplicando cada cambio en su frame de salida.
    const auto process_eq = [&](float* l, float* r, Frame block_out, int n) {
        int done = 0;
        while (eq_changes && next_eq_change < eq_changes->size()) {
            const OfflineEqChange& change = (*eq_changes)[next_eq_change];
            const Frame at = eq_change_frame(change);
            if (at >= block_out + n)
                break;
            const int split = static_cast<int>(std::clamp<Frame>(at - block_out, 0, n));
            if (split > done)
                eq->process(l + done, r + done, static_cast<std::size_t>(split - done));
            done = std::max(done, split);
            eq->set_target(change.eq ? *change.eq : TrackEqParams{},
                           smoothing_frames_for(change.smoothing_seconds * 1000.0,
                                                static_cast<double>(sample_rate)));
            ++next_eq_change;
        }
        if (n > done)
            eq->process(l + done, r + done, static_cast<std::size_t>(n - done));
    };

    Scratch s;
    const Frame total = ctx.total_out;
    int block_index = 0;
    Frame previous_end = -1;
    for (const FrameSegment& segment : ctx.segments) {
    if (previous_end >= 0 && segment.start != previous_end) {
        // A jump: Bungee voices are primed for where they were; rebuild them
        // at the landing, as the realtime voice manager does after a seek.
        for (auto& cr : clips) { cr.voice.reset(); cr.r3.reset(); }
    }
    previous_end = segment.end;
    for (Frame timeline_frame = segment.start; timeline_frame < segment.end;
         timeline_frame += kBlockFrames, ++block_index) {
        const int n = static_cast<int>(std::min<Frame>(kBlockFrames, segment.end - timeline_frame));
        const Frame out_frame = segment.out + (timeline_frame - segment.start);
        std::fill_n(s.bus_l.begin(), n, 0.0f);
        std::fill_n(s.bus_r.begin(), n, 0.0f);

        bool any = false;
        for (auto& cr : clips) {
            if (!cr.readable) continue;
            ClipBlock cb;
            if (!prepare_clip_block(*cr.clip, timeline_frame, n, cb)) continue;
            const auto d = resolve_pitch_render_decision(track, *cr.clip, song, timeline_frame);
            ++path_blocks[static_cast<int>(d.path)];
            switch (d.path) {
                case ClipPathKind::Direct:
                    cr.audio.read(cb.source_frame, cb.frames_to_read,
                                  s.clip_l.data(), s.clip_r.data());
                    break;
                case ClipPathKind::Varispeed:
                    render_varispeed(cr, cb, d.pitch_scale, s);
                    break;
                case ClipPathKind::Stretched: {
                    auto stretched = render_stretched(cr, cb, d.effective_semitones,
                                                      d.warp_time_ratio, sample_rate, s, song,
                                                      ctx.request.pitch_engine == OfflinePitchEngine::RubberBand);
                    if (stretched.is_err())
                        return stretched;
                    break;
                }
            }
            finalise_clip_block(*cr.clip, cb, s);
            any = true;
        }

        // Con EQ, un bloque sin clips sigue pasando por el filtro (su cola),
        // como en directo, donde la pista renderiza silencio y el EQ lo procesa.
        if (any || eq) {
            // Same guard as the live mixer's phase A: a NaN/Inf block from the
            // DSP is silenced for this track instead of poisoning the render.
            sanitize_non_finite(s.bus_l.data(), n);
            sanitize_non_finite(s.bus_r.data(), n);
            // Mixer phase B for one track, without the per-block ramps (the
            // controls do not move during a render). A mono source is already
            // on both sides (decode_window duplicates it); a stereo one is kept
            // as it is even when one side is silent, as playback does.
            // Modo de canal (channel_mode.h), una vez por bloque sobre el bus
            // de la pista, que es scratch. SIEMPRE, tambien sin apply_mixer:
            // es una propiedad de la fuente, no de la mezcla. El analisis de
            // una pista en Solo derecho tiene que oir solo el derecho, y la
            // bajada a channels=1 de write_wav llega despues (Left a mono = L,
            // no (L+R)/2). Ganancia, paneo y envolvente siguen tras apply_mixer.
            if (eq)
                process_eq(s.bus_l.data(), s.bus_r.data(), out_frame, n);
            place_track_source_block(track.channel_mode, s.bus_l.data(), s.bus_r.data(), n);
            float left_gain = pan_left_gain(track_pan);
            float right_gain = pan_right_gain(track_pan);
            float* out_l = acc_l + out_frame;
            float* out_r = acc_r + out_frame;
            // Automated controls are read every kAutomationChunk frames and
            // interpolated in between (gain and the two pan gains), so a step
            // becomes a short declick ramp, like the live mixer's control ramps.
            constexpr int kAutomationChunk = 64;
            float chunk_gain0 = 1.0f, chunk_gain1 = 1.0f;
            float chunk_l0 = left_gain, chunk_l1 = left_gain;
            float chunk_r0 = right_gain, chunk_r1 = right_gain;
            int chunk_len = kAutomationChunk;
            const auto controls_at = [&](Frame out) {
                return automated_gain_pan(song, track, ctx.out_seconds(out), *ctx.automation,
                                          apply_mixer);
            };
            // Song master gain and fades, per sample: the same envelope the
            // mixer applies (region_envelope.h), so a render sounds like playback.
            std::array<float, kRegionEnvelopeChunk> envelope{};
            for (int f = 0; f < n; ++f) {
                if (f % kRegionEnvelopeChunk == 0) {
                    fill_region_envelope(ctx.session, timeline_frame + f,
                                         std::min(kRegionEnvelopeChunk, n - f),
                                         envelope.data());
                }
                float gain = apply_mixer
                    ? track_gain * envelope[static_cast<std::size_t>(f % kRegionEnvelopeChunk)]
                    : 1.0f;
                if (ctx.automation) {
                    if (f % kAutomationChunk == 0) {
                        chunk_len = std::min(kAutomationChunk, n - f);
                        const auto [g0, p0] = controls_at(out_frame + f);
                        const auto [g1, p1] = controls_at(out_frame + f + chunk_len);
                        chunk_gain0 = g0;
                        chunk_gain1 = g1;
                        chunk_l0 = pan_left_gain(p0);
                        chunk_l1 = pan_left_gain(p1);
                        chunk_r0 = pan_right_gain(p0);
                        chunk_r1 = pan_right_gain(p1);
                    }
                    const float k = static_cast<float>(f % kAutomationChunk)
                        / static_cast<float>(chunk_len);
                    const float region = apply_mixer
                        ? envelope[static_cast<std::size_t>(f % kRegionEnvelopeChunk)]
                        : 1.0f;
                    gain = (chunk_gain0 + (chunk_gain1 - chunk_gain0) * k) * region;
                    left_gain = chunk_l0 + (chunk_l1 - chunk_l0) * k;
                    right_gain = chunk_r0 + (chunk_r1 - chunk_r0) * k;
                }
                const float src_l = s.bus_l[static_cast<std::size_t>(f)];
                const float src_r = s.bus_r[static_cast<std::size_t>(f)];
                const float mixed_l = src_l * gain * left_gain;
                const float mixed_r = src_r * gain * right_gain;
                const auto [left, right] = pan_render_bus(mixed_l, mixed_r, ctx.request.tracks_pan);
                out_l[f] += left;
                out_r[f] += right;
            }
        }

        if ((block_index & 15) == 0) {
            const double done = static_cast<double>(out_frame + n)
                / static_cast<double>(std::max<Frame>(1, total));
            if (!ctx.report_progress(0.5 + 0.5 * done))
                return Result<void>::err(kCancelled);
        }
    }
    }
    render_log("track '%s': %zu clip(s), decode %.0f ms, dsp %.0f ms "
               "(blocks direct=%d varispeed=%d stretched=%d) for %.1f s\n",
               track.name.c_str(), clips.size(), decode_ms, ms_since(dsp_started),
               path_blocks[0], path_blocks[1], path_blocks[2],
               static_cast<double>(total) / sample_rate);
    return Result<void>::ok();
}

// Metronome / voice guide: the same renderers the mixer runs after the tracks,
// forced to the master route (a render has no monitor bus).
//
// `before_block(out_frame)` applies the automation changes due at that output
// frame and returns how many frames may run before the next one, so a change
// lands on its exact frame (a click switched off on a beat keeps that beat).
template <typename BeforeBlock, typename RenderBlock>
Result<void> render_cue_layer(RenderContext& ctx, BeforeBlock&& before_block,
                              RenderBlock&& render_block,
                              float* acc_l, float* acc_r, float pan) {
    const Frame total = ctx.total_out;
    int block_index = 0;
    std::array<float, kBlockFrames> left{};
    std::array<float, kBlockFrames> right{};
    pan = clamp_pan(pan);
    for (const FrameSegment& segment : ctx.segments) {
        for (Frame timeline_frame = segment.start; timeline_frame < segment.end; ++block_index) {
            const Frame offset = segment.out + (timeline_frame - segment.start);
            const Frame allowed = std::max<Frame>(1, before_block(offset));
            const int n = static_cast<int>(std::min<Frame>(
                std::min<Frame>(kBlockFrames, allowed), segment.end - timeline_frame));
            std::fill_n(left.begin(), n, 0.0f);
            std::fill_n(right.begin(), n, 0.0f);
            float* planes[2] = {left.data(), right.data()};
            render_block(planes, n, timeline_frame);
            for (int frame = 0; frame < n; ++frame) {
                const auto [out_left, out_right] = pan_render_bus(left[frame], right[frame], pan);
                acc_l[offset + frame] += out_left;
                acc_r[offset + frame] += out_right;
            }
            timeline_frame += n;
            if ((block_index & 63) == 0) {
                const double done = static_cast<double>(offset + n)
                    / static_cast<double>(std::max<Frame>(1, total));
                if (!ctx.report_progress(done))
                    return Result<void>::err(kCancelled);
            }
        }
    }
    return Result<void>::ok();
}

// Applies a list of timed changes as the output reaches them: `apply(change)`
// runs for every change at or before the frame, and the return value is the
// number of frames until the next one.
template <typename Change, typename Apply>
struct ChangeCursor {
    const std::vector<Change>& changes;
    int sample_rate;
    Apply apply;
    std::size_t next = 0;

    Frame operator()(Frame out_frame) {
        while (next < changes.size() && frame_of(changes[next]) <= out_frame)
            apply(changes[next++]);
        return next < changes.size() ? frame_of(changes[next]) - out_frame
                                     : static_cast<Frame>(kBlockFrames);
    }

    Frame frame_of(const Change& change) const noexcept {
        return static_cast<Frame>(std::llround(change.seconds * sample_rate));
    }
};

template <typename Change, typename Apply>
ChangeCursor<Change, Apply> make_change_cursor(const std::vector<Change>& changes,
                                               int sample_rate, Apply apply) {
    return ChangeCursor<Change, Apply>{changes, sample_rate, std::move(apply), 0};
}

// No changes: the layer runs in whole blocks.
inline Frame no_changes(Frame) noexcept {
    return static_cast<Frame>(kBlockFrames);
}

// ── WAV writing ────────────────────────────────────────────────────────────

std::FILE* open_for_write(const std::string& path) {
#if defined(_WIN32)
    return _wfopen(to_wide(path).c_str(), L"wb");
#else
    return std::fopen(path.c_str(), "wb");
#endif
}

void remove_file(const std::string& path) {
#if defined(_WIN32)
    _wremove(to_wide(path).c_str());
#else
    std::remove(path.c_str());
#endif
}

void put_u16(std::vector<unsigned char>& b, std::uint16_t v) {
    b.push_back(static_cast<unsigned char>(v & 0xff));
    b.push_back(static_cast<unsigned char>((v >> 8) & 0xff));
}

void put_u32(std::vector<unsigned char>& b, std::uint32_t v) {
    for (int i = 0; i < 4; ++i)
        b.push_back(static_cast<unsigned char>((v >> (8 * i)) & 0xff));
}

void put_tag(std::vector<unsigned char>& b, const char* tag) {
    b.insert(b.end(), tag, tag + 4);
}

// TPDF dither source: xorshift, deterministic so a render is reproducible.
struct Dither {
    std::uint32_t state = 0x9E3779B9u;
    float next() noexcept {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        return static_cast<float>(state) / 4294967296.0f;
    }
    float tpdf_lsb() noexcept { return next() - next(); }
};

Result<void> write_wav(const std::string& path, const std::vector<float>& l,
                       const std::vector<float>& r, int channels, int sample_rate,
                       OfflineSampleFormat format, bool dither) {
    const int bytes_per_sample = format == OfflineSampleFormat::Pcm16 ? 2
        : format == OfflineSampleFormat::Pcm24 ? 3 : 4;
    const bool is_float = format == OfflineSampleFormat::Float32;
    const std::uint64_t frames = l.size();
    const std::uint64_t data_bytes = frames * static_cast<std::uint64_t>(channels)
        * static_cast<std::uint64_t>(bytes_per_sample);
    if (data_bytes > 0xFFFFFFFFull - 64)
        return Result<void>::err("the rendered file would exceed the 4 GB WAV limit");

    std::vector<unsigned char> header;
    const std::uint32_t fmt_size = is_float ? 18 : 16;
    const std::uint32_t fact_bytes = is_float ? 12 : 0;
    put_tag(header, "RIFF");
    put_u32(header, static_cast<std::uint32_t>(4 + (8 + fmt_size) + fact_bytes + 8 + data_bytes));
    put_tag(header, "WAVE");
    put_tag(header, "fmt ");
    put_u32(header, fmt_size);
    put_u16(header, is_float ? 3 : 1);
    put_u16(header, static_cast<std::uint16_t>(channels));
    put_u32(header, static_cast<std::uint32_t>(sample_rate));
    put_u32(header, static_cast<std::uint32_t>(sample_rate * channels * bytes_per_sample));
    put_u16(header, static_cast<std::uint16_t>(channels * bytes_per_sample));
    put_u16(header, static_cast<std::uint16_t>(bytes_per_sample * 8));
    if (is_float) {
        put_u16(header, 0);   // cbSize
        put_tag(header, "fact");
        put_u32(header, 4);
        put_u32(header, static_cast<std::uint32_t>(frames));
    }
    put_tag(header, "data");
    put_u32(header, static_cast<std::uint32_t>(data_bytes));

    std::FILE* file = open_for_write(path);
    if (!file)
        return Result<void>::err("cannot create " + path);
    bool ok = std::fwrite(header.data(), 1, header.size(), file) == header.size();

    Dither rng;
    constexpr std::size_t kChunkFrames = 8192;
    std::vector<unsigned char> buffer;
    buffer.reserve(kChunkFrames * static_cast<std::size_t>(channels * bytes_per_sample));
    for (std::size_t start = 0; ok && start < frames; start += kChunkFrames) {
        const std::size_t end = std::min<std::size_t>(frames, start + kChunkFrames);
        buffer.clear();
        for (std::size_t i = start; i < end; ++i) {
            for (int ch = 0; ch < channels; ++ch) {
                const float x = channels == 1 ? 0.5f * (l[i] + r[i]) : (ch == 0 ? l[i] : r[i]);
                if (is_float) {
                    std::uint32_t bits;
                    std::memcpy(&bits, &x, 4);
                    put_u32(buffer, bits);
                } else if (bytes_per_sample == 2) {
                    float v = x * 32767.0f;
                    if (dither) v += rng.tpdf_lsb();
                    const auto q = static_cast<std::int32_t>(
                        std::lround(std::clamp(v, -32768.0f, 32767.0f)));
                    put_u16(buffer, static_cast<std::uint16_t>(static_cast<std::int16_t>(q)));
                } else {
                    const double v = std::clamp(static_cast<double>(x) * 8388607.0,
                                                -8388608.0, 8388607.0);
                    const auto q = static_cast<std::int32_t>(std::llround(v));
                    const auto u = static_cast<std::uint32_t>(q);
                    buffer.push_back(static_cast<unsigned char>(u & 0xff));
                    buffer.push_back(static_cast<unsigned char>((u >> 8) & 0xff));
                    buffer.push_back(static_cast<unsigned char>((u >> 16) & 0xff));
                }
            }
        }
        ok = std::fwrite(buffer.data(), 1, buffer.size(), file) == buffer.size();
    }
    ok = (std::fclose(file) == 0) && ok;
    if (!ok) {
        remove_file(path);
        return Result<void>::err("could not write " + path + " (disk full?)");
    }
    return Result<void>::ok();
}

// ── Track lookup ───────────────────────────────────────────────────────────

struct TrackRef {
    const Song*  song = nullptr;
    const Track* track = nullptr;
};

// Expand a folder into the audio tracks under it, so asking for "Guitars"
// renders every guitar. Keeps first-seen order and drops duplicates.
void collect_audio_tracks(const Session& session, const Id& id,
                          std::vector<TrackRef>& out, std::unordered_set<Id>& seen) {
    for (const auto& song : session.songs) {
        for (const auto& track : song.tracks) {
            if (track.id != id) continue;
            if (track.kind == TrackKind::Folder) {
                for (const auto& child : song.tracks)
                    if (child.parent_track_id == track.id)
                        collect_audio_tracks(session, child.id, out, seen);
            } else if (seen.insert(track.id).second) {
                out.push_back({&song, &track});
            }
            return;
        }
    }
}

// ── EQ de carpetas (plan track-eq-2, E9) ───────────────────────────────────
//
// Como en directo: las hijas que heredan la salida suman (ya con su ganancia y
// su paneo) en un búfer de la carpeta; el búfer se ecualiza con el MISMO
// render/track_eq.h y se suma a su carpeta padre (si también tiene EQ) o a la
// salida. Solo en una mezcla (varias pistas) o en el stem de la propia
// carpeta (o de una de sus carpetas padre): el stem de una hija suelta no
// lleva el EQ de su carpeta.

const Track* find_in_song(const Song& song, const Id& id) {
    for (const auto& track : song.tracks)
        if (track.id == id) return &track;
    return nullptr;
}

bool inherits_route(const Track& track) {
    std::string route = track.audio_to;
    std::transform(route.begin(), route.end(), route.begin(),
                   [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    route.erase(0, route.find_first_not_of(" \t"));
    route.erase(route.find_last_not_of(" \t") + 1);
    return route.empty() || route == "inherit";
}

// Salida efectiva de una pista: la suya o la heredada de sus carpetas.
// `true` si es el máster (lo que ecualiza el EQ de máster de la canción).
bool route_is_master(const Song& song, const Track& track) {
    const Track* current = &track;
    for (int depth = 0; current && depth < 8; ++depth) {
        std::string route = current->audio_to;
        std::transform(route.begin(), route.end(), route.begin(),
                       [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
        route.erase(0, route.find_first_not_of(" \t"));
        route.erase(route.find_last_not_of(" \t") + 1);
        if (!route.empty() && route != "inherit")
            return route == "master";
        if (current->parent_track_id.empty())
            break;
        current = find_in_song(song, current->parent_track_id);
        if (current && current->kind != TrackKind::Folder)
            break;
    }
    return true;
}

// EQ de máster de cada canción (plan track-eq-2, E10) sobre la mezcla de las
// pistas que salen por el máster, tras su ganancia y sus fundidos (que el
// render ya aplica por pista: es lo mismo que aplicarlos a la suma). Cambia de
// objetivo en los límites de canción con el suavizado del motor, como en
// directo.
void apply_song_master_eq(const Session& session, const std::vector<FrameSegment>& segments,
                          int sample_rate, float* acc_l, float* acc_r) {
    TrackEq eq;
    eq.prepare(static_cast<double>(sample_rate));
    bool first = true;
    for (const FrameSegment& segment : segments) {
        for (Frame timeline = segment.start; timeline < segment.end; timeline += kBlockFrames) {
            const Frame n = std::min<Frame>(kBlockFrames, segment.end - timeline);
            const Region* region = region_at_frame(session, timeline);
            const TrackEqParams params =
                region && region->master_eq ? *region->master_eq : TrackEqParams{};
            eq.set_target(params);
            if (first) {
                eq.snap_to_target();
                first = false;
            }
            const Frame out = segment.out + (timeline - segment.start);
            eq.process(acc_l + out, acc_r + out, static_cast<std::size_t>(n));
        }
    }
}

struct FolderEqBus {
    const Song* song = nullptr;
    const Track* folder = nullptr;
    int depth = 0;
    std::vector<float> left, right;
    bool used = false;
};

class FolderEqPlan {
public:
    FolderEqPlan(const OfflineRenderRequest& request, const OfflineRenderOutput& output, Frame total)
        : request_(request), output_(output), total_(total) {}

    // Dónde suma `track`: el búfer de la carpeta con EQ más cercana, o null
    // (directo a la salida).
    FolderEqBus* destination(const Song& song, const Track& track) {
        const Track* current = &track;
        for (int depth = 0; depth < 8; ++depth) {
            if (!inherits_route(*current) || current->parent_track_id.empty())
                return nullptr;
            const Track* parent = find_in_song(song, current->parent_track_id);
            if (!parent || parent->kind != TrackKind::Folder)
                return nullptr;
            if (applies(song, *parent))
                return bus_for(song, *parent);
            current = parent;
        }
        return nullptr;
    }

    // Ecualiza cada carpeta que recibió algo, de la más profunda a la más
    // externa, y la suma donde toca.
    void finish(float* acc_l, float* acc_r, float* bypass_l = nullptr, float* bypass_r = nullptr) {
        std::vector<FolderEqBus*> order;
        for (auto& bus : buses_) order.push_back(bus.get());
        std::stable_sort(order.begin(), order.end(),
                         [](const FolderEqBus* a, const FolderEqBus* b) { return a->depth > b->depth; });
        for (FolderEqBus* bus : order) {
            if (!bus->used) continue;
            TrackEq eq;
            eq.prepare(static_cast<double>(request_.sample_rate));
            eq.set_target(*bus->folder->eq);
            eq.snap_to_target();
            for (Frame at = 0; at < total_; at += kBlockFrames) {
                const std::size_t n = static_cast<std::size_t>(std::min<Frame>(kBlockFrames, total_ - at));
                eq.process(bus->left.data() + at, bus->right.data() + at, n);
            }
            FolderEqBus* up = destination(*bus->song, *bus->folder);
            // Sin carpeta padre con EQ: al máster o, con EQ de máster en la
            // sesión y otra salida, al búfer que se salta ese EQ.
            const bool bypass = !up && bypass_l && !route_is_master(*bus->song, *bus->folder);
            float* out_l = up ? up->left.data() : (bypass ? bypass_l : acc_l);
            float* out_r = up ? up->right.data() : (bypass ? bypass_r : acc_r);
            if (up) up->used = true;
            for (Frame f = 0; f < total_; ++f) {
                out_l[f] += bus->left[static_cast<std::size_t>(f)];
                out_r[f] += bus->right[static_cast<std::size_t>(f)];
            }
        }
    }

private:
    bool applies(const Song& song, const Track& folder) const {
        if (!request_.apply_mixer || !folder.eq) return false;
        TrackEq probe;
        probe.prepare(static_cast<double>(request_.sample_rate));
        probe.set_target(*folder.eq);
        probe.snap_to_target();
        if (probe.is_transparent()) return false;
        if (output_.track_ids.size() >= 2) return true;
        // Stem de la carpeta o de una carpeta que la contiene.
        const Track* current = &folder;
        for (int depth = 0; current && depth < 8; ++depth) {
            for (const auto& id : output_.track_ids)
                if (id == current->id) return true;
            current = current->parent_track_id.empty() ? nullptr
                                                       : find_in_song(song, current->parent_track_id);
        }
        return false;
    }

    FolderEqBus* bus_for(const Song& song, const Track& folder) {
        for (auto& bus : buses_)
            if (bus->folder == &folder) return bus.get();
        auto bus = std::make_unique<FolderEqBus>();
        bus->song = &song;
        bus->folder = &folder;
        for (const Track* current = &folder; current && !current->parent_track_id.empty()
             && bus->depth < 8; ++bus->depth)
            current = find_in_song(song, current->parent_track_id);
        bus->left.assign(static_cast<std::size_t>(total_), 0.0f);
        bus->right.assign(static_cast<std::size_t>(total_), 0.0f);
        buses_.push_back(std::move(bus));
        return buses_.back().get();
    }

    const OfflineRenderRequest& request_;
    const OfflineRenderOutput& output_;
    Frame total_ = 0;
    std::vector<std::unique_ptr<FolderEqBus>> buses_;
};

} // namespace

Result<OfflineRenderReport> render_offline(const OfflineRenderRequest& request,
                                           const OfflineRenderProgress& progress) {
    // The same floating-point mode as the live callback, so an export sounds
    // (and diffs) like playback.
    lt::ScopedNoDenormals no_denormals;
    using R = Result<OfflineRenderReport>;
    if (request.sample_rate < 8000 || request.sample_rate > 384000)
        return R::err("unsupported sample rate");
    if (request.channels != 1 && request.channels != 2)
        return R::err("channels must be 1 or 2");
    if (!(request.end_seconds > request.start_seconds) || request.start_seconds < 0.0)
        return R::err("empty render range");
    if (request.end_seconds - request.start_seconds > kMaxRenderSeconds)
        return R::err("render range is too long");
    if (request.outputs.empty())
        return R::err("nothing to render");

    auto parsed = session_from_project_json(request.project_json, request.sample_rate);
    if (parsed.is_err())
        return R::err(parsed.error());
    const Session session = parsed.take();

    OfflineRenderReport report;
    const auto to_frame = [&](double seconds) {
        return static_cast<Frame>(std::llround(seconds * request.sample_rate));
    };
    // What the render plays: the range, or the automation's segments in order.
    std::vector<FrameSegment> segments;
    const OfflineAutomation& automation = request.automation;
    if (automation.active) {
        Frame out = 0;
        for (const auto& segment : automation.segments) {
            const Frame start = std::max<Frame>(0, to_frame(segment.start_seconds));
            const Frame end = to_frame(segment.end_seconds);
            if (end <= start) continue;
            segments.push_back({start, end, out});
            out += end - start;
        }
        if (segments.empty())
            return R::err("empty render range");
    } else {
        segments.push_back({to_frame(request.start_seconds), to_frame(request.end_seconds), 0});
    }
    Frame range_start = segments.front().start;
    Frame range_end = segments.front().end;
    Frame total = 0;
    for (const auto& segment : segments) {
        range_start = std::min(range_start, segment.start);
        range_end = std::max(range_end, segment.end);
        total += segment.end - segment.start;
    }
    if (total <= 0)
        return R::err("empty render range");
    if (static_cast<double>(total) / request.sample_rate > kMaxRenderSeconds)
        return R::err("render range is too long");

    AutomationIndex automation_index;
    if (automation.active) {
        automation_index.automation = &automation;
        for (const auto& track : automation.tracks) {
            automation_index.by_track[track.track_id] = &track;
            if (!track.solo.empty()) automation_index.solo_automated = true;
        }
    }

    // Resolve every output's tracks up front so a bad id fails before any work.
    std::vector<std::vector<TrackRef>> output_tracks;
    double units_total = 0.0;
    bool wants_guide = false;
    for (const auto& output : request.outputs) {
        if (output.path.empty() && !request.measure_loudness)
            return R::err("output path missing");
        std::vector<TrackRef> refs;
        std::unordered_set<Id> seen;
        for (const auto& id : output.track_ids)
            collect_audio_tracks(session, id, refs, seen);
        const bool pad = output.include_pad && automation.active && !automation.pad.empty();
        if (refs.empty() && !output.include_metronome && !output.include_voice_guide && !pad)
            return R::err("an output has no tracks to render");
        units_total += static_cast<double>(refs.size())
            + (output.include_metronome ? 1.0 : 0.0)
            + (output.include_voice_guide ? 1.0 : 0.0)
            + (pad ? 1.0 : 0.0)
            + 0.25;   // finalise + write
        wants_guide = wants_guide || output.include_voice_guide;
        output_tracks.push_back(std::move(refs));
    }

    // Voice banks by language: a cue may switch the guide's language.
    std::unordered_map<std::string, std::shared_ptr<VoiceGuideClipBank>> guide_banks;
    const auto guide_bank_for = [&](const std::string& lang) {
        auto it = guide_banks.find(lang);
        if (it == guide_banks.end()) {
            std::shared_ptr<VoiceGuideClipBank> bank;
            if (!request.voice_guide_dir.empty())
                bank = load_voice_guide_bank(request.voice_guide_dir, lang, request.sample_rate,
                                             request.voice_guide_custom_cues);
            it = guide_banks.emplace(lang, std::move(bank)).first;
        }
        return it->second;
    };
    if (wants_guide)
        guide_bank_for(request.voice_guide_lang);

    RenderContext run{request, session, range_start, range_end, 0.0,
                      units_total, progress, report, segments, total,
                      automation.active ? &automation_index : nullptr};

    std::vector<std::string> written;
    auto fail = [&](const std::string& error) {
        for (const auto& path : written) remove_file(path);
        return R::err(error);
    };

    for (std::size_t oi = 0; oi < request.outputs.size(); ++oi) {
        const auto& output = request.outputs[oi];
        std::vector<float> acc_l(static_cast<std::size_t>(total), 0.0f);
        std::vector<float> acc_r(static_cast<std::size_t>(total), 0.0f);

        // EQ de máster (E10): solo si alguna canción lo tiene; si no, todo
        // va a la mezcla como siempre (bit-idéntico).
        bool any_master_eq = false;
        if (request.apply_mixer)
            for (const auto& song : session.songs)
                for (const auto& region : song.regions)
                    any_master_eq = any_master_eq || region.master_eq.has_value();
        std::vector<float> bypass_l;
        std::vector<float> bypass_r;
        if (any_master_eq) {
            bypass_l.assign(static_cast<std::size_t>(total), 0.0f);
            bypass_r.assign(static_cast<std::size_t>(total), 0.0f);
        }

        FolderEqPlan folders(request, output, total);
        for (const auto& ref : output_tracks[oi]) {
            FolderEqBus* folder = folders.destination(*ref.song, *ref.track);
            if (folder) folder->used = true;
            const bool bypass = !folder && any_master_eq && !route_is_master(*ref.song, *ref.track);
            float* dest_l = folder ? folder->left.data() : (bypass ? bypass_l.data() : acc_l.data());
            float* dest_r = folder ? folder->right.data() : (bypass ? bypass_r.data() : acc_r.data());
            auto rendered = render_track(run, *ref.song, *ref.track, dest_l, dest_r);
            if (rendered.is_err())
                return fail(rendered.error());
            run.units_done += 1.0;
        }
        folders.finish(acc_l.data(), acc_r.data(),
                       any_master_eq ? bypass_l.data() : nullptr,
                       any_master_eq ? bypass_r.data() : nullptr);
        if (any_master_eq) {
            apply_song_master_eq(session, segments, request.sample_rate, acc_l.data(), acc_r.data());
            for (std::size_t f = 0; f < acc_l.size(); ++f) {
                acc_l[f] += bypass_l[f];
                acc_r[f] += bypass_r[f];
            }
        }

        const double sr = static_cast<double>(request.sample_rate);

        if (output.include_metronome) {
            MetronomeRenderer metronome;
            MetronomeConfig config = request.metronome;
            config.enabled = true;
            config.output_route = "master";
            metronome.set_config(config);
            // The cues' changes, keeping the dialog's volume and the master route.
            auto changes = make_change_cursor(automation.metronome, request.sample_rate,
                [&](const OfflineMetronomeChange& change) {
                    MetronomeConfig next = change.config;
                    next.output_route = "master";
                    metronome.set_config(next);
                });
            auto done = render_cue_layer(run,
                [&](Frame out) { return automation.active ? changes(out) : no_changes(out); },
                [&](float** planes, int n, Frame frame) {
                    metronome.render(planes, 2, n, sr, frame, &session);
                }, acc_l.data(), acc_r.data(), request.metronome_pan);
            if (done.is_err())
                return fail(done.error());
            run.units_done += 1.0;
        }

        if (output.include_voice_guide) {
            VoiceGuideRenderer guide;
            VoiceGuideConfig config = request.voice_guide;
            config.enabled = true;
            config.output_route = "master";
            guide.set_config(config);
            guide.set_clip_bank(guide_bank_for(request.voice_guide_lang));
            std::string lang = request.voice_guide_lang;
            auto changes = make_change_cursor(automation.voice_guide, request.sample_rate,
                [&](const OfflineVoiceGuideChange& change) {
                    VoiceGuideConfig next = change.config;
                    next.volume = request.voice_guide.volume;
                    next.output_route = "master";
                    guide.set_config(next);
                    if (!change.lang.empty() && change.lang != lang) {
                        lang = change.lang;
                        guide.set_clip_bank(guide_bank_for(lang));
                    }
                });
            auto done = render_cue_layer(run,
                [&](Frame out) { return automation.active ? changes(out) : no_changes(out); },
                [&](float** planes, int n, Frame frame) {
                    guide.render(planes, 2, n, sr, frame, &session);
                }, acc_l.data(), acc_r.data(), request.voice_guide_pan);
            if (done.is_err())
                return fail(done.error());
            run.units_done += 1.0;
        }

        if (output.include_pad && automation.active && !automation.pad.empty()) {
            // The pad runs on its own clock (it ignores the transport), so it
            // just follows the output and its changes; jumps do not touch it.
            PadRenderer pad;
            std::string loaded_id;
            int loaded_key = -1;
            auto changes = make_change_cursor(automation.pad, request.sample_rate,
                [&](const OfflinePadChange& change) {
                    PadConfig next = change.config;
                    next.output_route = "master";
                    next.stop_with_transport = false;
                    pad.set_config(next);
                    if (next.enabled && !next.pad_id.empty()
                        && (next.pad_id != loaded_id || next.key != loaded_key)) {
                        loaded_id = next.pad_id;
                        loaded_key = next.key;
                        auto clip = load_pad_clip(automation.pads_dir, next.pad_id, next.key,
                                                  request.sample_rate);
                        if (clip && !clip->empty()) {
                            pad.set_clip(std::move(clip));
                        } else {
                            const std::string missing = automation.pads_dir + "/" + next.pad_id;
                            if (std::find(report.missing_files.begin(), report.missing_files.end(),
                                          missing) == report.missing_files.end())
                                report.missing_files.push_back(missing);
                        }
                    }
                });
            auto done = render_cue_layer(run,
                [&](Frame out) { return changes(out); },
                [&](float** planes, int n, Frame) { pad.render(planes, 2, n, sr); },
                acc_l.data(), acc_r.data(), request.tracks_pan);
            if (done.is_err())
                return fail(done.error());
            run.units_done += 1.0;
        }

        float peak = 0.0f;
        for (std::size_t i = 0; i < acc_l.size(); ++i)
            peak = std::max(peak, std::max(std::abs(acc_l[i]), std::abs(acc_r[i])));
        if (request.channels == 1) {
            peak = 0.0f;
            for (std::size_t i = 0; i < acc_l.size(); ++i)
                peak = std::max(peak, std::abs(0.5f * (acc_l[i] + acc_r[i])));
        }

        if (request.measure_loudness) {
            // Before any limiter: the level the mix arrives at, which is what
            // the song master scales.
            LoudnessMeter meter(request.sample_rate);
            meter.process(acc_l.data(), acc_r.data(), acc_l.size());
            OfflineRenderedFile measured{output.path, total, peak};
            measured.measured = true;
            measured.loudness = meter.finish();
            report.files.push_back(measured);
            run.units_done += 0.25;
            if (!run.report_progress(0.0))
                return fail(kCancelled);
            continue;
        }

        if (request.normalize && peak > 1.0e-9f) {
            const float target = static_cast<float>(std::pow(10.0, request.normalize_peak_db / 20.0));
            const float g = target / peak;
            for (std::size_t i = 0; i < acc_l.size(); ++i) {
                acc_l[i] *= g;
                acc_r[i] *= g;
            }
        } else if (!request.normalize) {
            // What the device gets in playback: the master limiter is
            // transparent below 0.98, so it only touches a mix that would clip.
            for (std::size_t i = 0; i < acc_l.size(); ++i) {
                acc_l[i] = soft_limit_output(acc_l[i]);
                acc_r[i] = soft_limit_output(acc_r[i]);
            }
        }

        if (!run.report_progress(0.0))
            return fail(kCancelled);
        auto wrote = write_wav(output.path, acc_l, acc_r, request.channels,
                               request.sample_rate, request.format,
                               request.dither && request.format == OfflineSampleFormat::Pcm16);
        if (wrote.is_err())
            return fail(wrote.error());
        written.push_back(output.path);
        report.files.push_back({output.path, total, peak});
        run.units_done += 0.25;
        if (!run.report_progress(0.0))
            return fail(kCancelled);
    }

    return R::ok(std::move(report));
}

// ── JSON boundary ──────────────────────────────────────────────────────────

Result<OfflineRenderRequest> offline_render_request_from_json(const std::string& text) {
    using R = Result<OfflineRenderRequest>;
    try {
        const json j = json::parse(text);
        OfflineRenderRequest req;
        req.project_json = j.at("project_json").get<std::string>();
        req.sample_rate = j.value("sample_rate", 48000);
        req.start_seconds = j.at("start_seconds").get<double>();
        req.end_seconds = j.at("end_seconds").get<double>();
        const std::string format = j.value("format", std::string("pcm24"));
        if (format == "pcm16") req.format = OfflineSampleFormat::Pcm16;
        else if (format == "pcm24") req.format = OfflineSampleFormat::Pcm24;
        else if (format == "float32") req.format = OfflineSampleFormat::Float32;
        else return R::err("unknown format " + format);
        req.channels = j.value("channels", 2);
        req.normalize = j.value("normalize", false);
        req.normalize_peak_db = j.value("normalize_peak_db", -0.3);
        req.apply_mixer = j.value("apply_mixer", true);
        req.dither = j.value("dither", true);
        req.measure_loudness = j.value("measure_loudness", false);
        req.pitch_engine = j.value("pitch_engine", std::string("bungee")) == "rubberband"
            ? OfflinePitchEngine::RubberBand : OfflinePitchEngine::Bungee;
        if (j.contains("pans") && j["pans"].is_object()) {
            const auto& pans = j["pans"];
            req.tracks_pan = pans.value("tracks", 0.0f);
            req.metronome_pan = pans.value("metronome", 0.0f);
            req.voice_guide_pan = pans.value("voice_guide", 0.0f);
        }
        for (const auto& jo : j.at("outputs")) {
            OfflineRenderOutput out;
            out.path = jo.value("path", std::string());
            out.track_ids = jo.value("track_ids", std::vector<std::string>{});
            out.include_metronome = jo.value("include_metronome", false);
            out.include_voice_guide = jo.value("include_voice_guide", false);
            out.include_pad = jo.value("include_pad", false);
            req.outputs.push_back(std::move(out));
        }
        const auto metronome_from = [](const json& m) {
            MetronomeConfig config;
            config.volume = m.value("volume", 0.75f);
            config.accent_enabled = m.value("accent_enabled", true);
            config.accent_preset = m.value("accent_preset", 0);
            config.beat_preset = m.value("beat_preset", 0);
            config.accent_pitch = m.value("accent_pitch", 0.0f);
            config.beat_pitch = m.value("beat_pitch", 0.0f);
            config.subdivision = m.value("subdivision", 1);
            config.subdivision_preset = m.value("subdivision_preset", 0);
            config.subdivision_pitch = m.value("subdivision_pitch", 0.0f);
            config.subdivision_gain = m.value("subdivision_gain", 0.5f);
            return config;
        };
        if (j.contains("metronome") && j["metronome"].is_object())
            req.metronome = metronome_from(j["metronome"]);
        if (j.contains("voice_guide") && j["voice_guide"].is_object()) {
            const auto& v = j["voice_guide"];
            req.voice_guide.volume = v.value("volume", 1.0f);
            req.voice_guide.lead_bars = v.value("lead_bars", 1);
            req.voice_guide.count_in_enabled = v.value("count_in_enabled", true);
            req.voice_guide.count_style = voice_guide_count_style_from_int(v.value("count_style", 0));
            req.voice_guide_dir = v.value("voices_dir", std::string());
            req.voice_guide_lang = v.value("lang", std::string());
            if (auto cues = v.find("custom_cues"); cues != v.end() && cues->is_array()) {
                for (const auto& item : *cues) {
                    CustomCueSource cue;
                    cue.name = item.value("name", std::string());
                    cue.path = item.value("path", std::string());
                    if (!cue.name.empty() && !cue.path.empty())
                        req.voice_guide_custom_cues.push_back(std::move(cue));
                }
            }
        }
        if (j.contains("automation") && j["automation"].is_object()) {
            const auto& a = j["automation"];
            OfflineAutomation& automation = req.automation;
            automation.active = true;
            const auto keys_from = [](const json& parent, const char* name) {
                std::vector<OfflineKey> keys;
                if (parent.contains(name) && parent[name].is_array())
                    for (const auto& k : parent[name])
                        keys.push_back({k.at("seconds").get<double>(), k.at("value").get<float>()});
                return keys;
            };
            for (const auto& js : a.at("segments"))
                automation.segments.push_back({js.at("start_seconds").get<double>(),
                                               js.at("end_seconds").get<double>()});
            if (a.contains("tracks"))
                for (const auto& jt : a["tracks"]) {
                    OfflineTrackAutomation track;
                    track.track_id = jt.at("track_id").get<std::string>();
                    track.gain = keys_from(jt, "gain");
                    track.pan = keys_from(jt, "pan");
                    track.mute = keys_from(jt, "mute");
                    track.solo = keys_from(jt, "solo");
                    if (jt.contains("eq") && jt["eq"].is_array()) {
                        for (const auto& je : jt["eq"]) {
                            OfflineEqChange change;
                            change.seconds = je.value("seconds", 0.0);
                            if (je.contains("eq"))
                                change.eq = parse_track_eq_json(je["eq"]);
                            change.smoothing_seconds = std::max(0.0, je.value("smoothing_seconds", 0.0));
                            track.eq.push_back(std::move(change));
                        }
                        std::stable_sort(track.eq.begin(), track.eq.end(),
                                         [](const OfflineEqChange& a, const OfflineEqChange& b) {
                                             return a.seconds < b.seconds;
                                         });
                    }
                    automation.tracks.push_back(std::move(track));
                }
            automation.master_gain = keys_from(a, "master_gain");
            if (a.contains("metronome"))
                for (const auto& jm : a["metronome"]) {
                    OfflineMetronomeChange change;
                    change.seconds = jm.at("seconds").get<double>();
                    change.config = metronome_from(jm.at("config"));
                    change.config.enabled = jm.value("enabled", true);
                    automation.metronome.push_back(std::move(change));
                }
            if (a.contains("voice_guide"))
                for (const auto& jv : a["voice_guide"]) {
                    OfflineVoiceGuideChange change;
                    change.seconds = jv.at("seconds").get<double>();
                    change.config.enabled = jv.value("enabled", true);
                    change.config.lead_bars = jv.value("lead_bars", 1);
                    change.config.count_in_enabled = jv.value("count_in_enabled", true);
                    change.config.count_style =
                        voice_guide_count_style_from_int(jv.value("count_style", 0));
                    change.lang = jv.value("lang", std::string());
                    automation.voice_guide.push_back(std::move(change));
                }
            if (a.contains("pad"))
                for (const auto& jp : a["pad"]) {
                    OfflinePadChange change;
                    change.seconds = jp.at("seconds").get<double>();
                    change.config.enabled = jp.value("enabled", false);
                    change.config.pad_id = jp.value("pad_id", std::string());
                    change.config.key = jp.value("key", 0);
                    change.config.volume = jp.value("volume", 1.0f);
                    change.config.fade_in_seconds = jp.value("fade_in_seconds", 0.0f);
                    change.config.fade_out_seconds = jp.value("fade_out_seconds", 0.0f);
                    automation.pad.push_back(std::move(change));
                }
            automation.pads_dir = a.value("pads_dir", std::string());
        }
        return R::ok(std::move(req));
    } catch (const std::exception& e) {
        return R::err(std::string("invalid render request: ") + e.what());
    }
}

std::string offline_render_result_to_json(const Result<OfflineRenderReport>& result) {
    json out;
    out["ok"] = result.is_ok();
    if (result.is_err()) {
        out["error"] = result.error();
        out["cancelled"] = result.error() == kCancelled;
        return out.dump();
    }
    const auto& report = result.unwrap();
    json files = json::array();
    for (const auto& f : report.files) {
        json file{{"path", f.path}, {"frames", f.frames}, {"peak", f.peak}};
        if (f.measured) {
            file["loudness"] = {
                {"has_signal", f.loudness.has_signal},
                {"integrated_lufs", f.loudness.integrated_lufs},
                {"loud_lufs", f.loudness.loud_lufs},
                {"loudness_range_lu", f.loudness.loudness_range_lu},
                {"sample_peak", f.loudness.sample_peak},
            };
        }
        files.push_back(std::move(file));
    }
    out["files"] = files;
    out["missing_clips"] = report.missing_clips;
    out["missing_files"] = report.missing_files;
    return out.dump();
}

} // namespace lt
