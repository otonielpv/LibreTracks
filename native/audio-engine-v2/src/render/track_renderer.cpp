#include <lt_engine/render/track_renderer.h>
#include <lt_engine/render/fade_curve.h>
#include <lt_engine/render/pitch_resolution.h>
#include <lt_engine/render/crossfade.h>
#include <lt_engine/render/region_envelope.h>
#include <lt_engine/pitch/bungee_voice_manager.h>
#include <lt_engine/debug/logging.h>
#include <algorithm>
#include <chrono>
#include <cstring>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cctype>
#include <string>

namespace lt {

namespace {

bool jump_debug_enabled_for_track_renderer() {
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

void track_jump_debug_log(const char* fmt, ...) {
    if (!jump_debug_enabled_for_track_renderer()) return;
    va_list args;
    va_start(args, fmt);
    lt_debug_vlog(fmt, args);
    va_end(args);
}

} // namespace

std::atomic<std::uint64_t> TrackRenderer::prepare_count_{0};
std::atomic<std::uint64_t> TrackRenderer::scratch_resize_count_{0};
std::atomic<std::uint64_t> TrackRenderer::scratch_resize_in_audio_thread_count_{0};
std::atomic<std::uint64_t> TrackRenderer::block_too_large_count_{0};
std::atomic<int> TrackRenderer::max_scratch_capacity_frames_{0};
std::atomic<std::uint64_t> TrackRenderer::pitch_missing_stream_silence_count_{0};
std::atomic<std::uint64_t> TrackRenderer::path_direct_count_{0};
std::atomic<std::uint64_t> TrackRenderer::path_varispeed_count_{0};
std::atomic<std::uint64_t> TrackRenderer::path_stretched_count_{0};
std::atomic<std::uint64_t> TrackRenderer::stretched_feed_gap_frames_{0};
std::atomic<std::uint64_t> TrackRenderer::stretched_feed_gap_events_{0};
std::atomic<std::uint64_t> TrackRenderer::stretched_source_frames_fed_{0};
std::atomic<std::uint64_t> TrackRenderer::stretched_output_frames_made_{0};
std::atomic<std::uint64_t> TrackRenderer::crossfade_skipped_clip_count_{0};

void TrackRenderer::prepare(int max_block_frames) noexcept {
    if (max_block_frames <= 0)
        return;
    try {
        if (static_cast<int>(scratch_l_.size()) < max_block_frames) {
            scratch_l_.resize(static_cast<std::size_t>(max_block_frames), 0.0f);
            scratch_resize_count_.fetch_add(1, std::memory_order_relaxed);
        }
        if (static_cast<int>(scratch_r_.size()) < max_block_frames) {
            scratch_r_.resize(static_cast<std::size_t>(max_block_frames), 0.0f);
            scratch_resize_count_.fetch_add(1, std::memory_order_relaxed);
        }
        // Input scratch for Bungee. Sized 4x the output block so the warp
        // path can feed `ceil(block * ratio)` input frames per call (ratios
        // clamped upstream to [0.25, 4.0]). The pitch-only path only reads
        // `block_frames` so the headroom is harmless there.
        const int max_in = max_block_frames * 4;
        if (static_cast<int>(bungee_in_l_.size()) < max_in)
            bungee_in_l_.resize(static_cast<std::size_t>(max_in), 0.0f);
        if (static_cast<int>(bungee_in_r_.size()) < max_in)
            bungee_in_r_.resize(static_cast<std::size_t>(max_in), 0.0f);
        scratch_capacity_frames_ = std::min(static_cast<int>(scratch_l_.size()),
                                            static_cast<int>(scratch_r_.size()));
        scratch_[0] = scratch_l_.data();
        scratch_[1] = scratch_r_.data();
        prepare_count_.fetch_add(1, std::memory_order_relaxed);
        int observed = max_scratch_capacity_frames_.load(std::memory_order_relaxed);
        while (scratch_capacity_frames_ > observed
               && !max_scratch_capacity_frames_.compare_exchange_weak(
                   observed, scratch_capacity_frames_, std::memory_order_relaxed)) {}
    } catch (...) {
        scratch_capacity_frames_ = 0;
        scratch_[0] = nullptr;
        scratch_[1] = nullptr;
    }
}

TrackRendererDiagnostics TrackRenderer::diagnostics() noexcept {
    return TrackRendererDiagnostics{
        prepare_count_.load(std::memory_order_relaxed),
        scratch_resize_count_.load(std::memory_order_relaxed),
        scratch_resize_in_audio_thread_count_.load(std::memory_order_relaxed),
        block_too_large_count_.load(std::memory_order_relaxed),
        max_scratch_capacity_frames_.load(std::memory_order_relaxed),
        pitch_missing_stream_silence_count_.load(std::memory_order_relaxed),
        path_direct_count_.load(std::memory_order_relaxed),
        path_varispeed_count_.load(std::memory_order_relaxed),
        path_stretched_count_.load(std::memory_order_relaxed),
        stretched_feed_gap_frames_.load(std::memory_order_relaxed),
        stretched_feed_gap_events_.load(std::memory_order_relaxed),
        stretched_source_frames_fed_.load(std::memory_order_relaxed),
        stretched_output_frames_made_.load(std::memory_order_relaxed),
        crossfade_skipped_clip_count_.load(std::memory_order_relaxed)};
}

void TrackRenderer::reset_diagnostics() noexcept {
    crossfade_skipped_clip_count_.store(0, std::memory_order_relaxed);
    prepare_count_.store(0, std::memory_order_relaxed);
    scratch_resize_count_.store(0, std::memory_order_relaxed);
    scratch_resize_in_audio_thread_count_.store(0, std::memory_order_relaxed);
    block_too_large_count_.store(0, std::memory_order_relaxed);
    max_scratch_capacity_frames_.store(0, std::memory_order_relaxed);
    pitch_missing_stream_silence_count_.store(0, std::memory_order_relaxed);
    path_direct_count_.store(0, std::memory_order_relaxed);
    path_varispeed_count_.store(0, std::memory_order_relaxed);
    path_stretched_count_.store(0, std::memory_order_relaxed);
    stretched_feed_gap_frames_.store(0, std::memory_order_relaxed);
    stretched_feed_gap_events_.store(0, std::memory_order_relaxed);
    stretched_source_frames_fed_.store(0, std::memory_order_relaxed);
    stretched_output_frames_made_.store(0, std::memory_order_relaxed);
}

bool TrackRenderer::ensure_scratch_capacity(int frames) noexcept {
    if (frames < 0)
        return false;
    if (scratch_capacity_frames_ >= frames && scratch_[0] && scratch_[1])
        return true;
    if (scratch_capacity_frames_ > 0) {
        block_too_large_count_.fetch_add(1, std::memory_order_relaxed);
        return false;
    }
    scratch_resize_in_audio_thread_count_.fetch_add(1, std::memory_order_relaxed);
    prepare(frames);
    return scratch_capacity_frames_ >= frames && scratch_[0] && scratch_[1];
}

// ────────────────────────────────────────────────────────────────────────────
// Public entry — iterate clips, resolve their per-block decision, dispatch.
// ────────────────────────────────────────────────────────────────────────────

void TrackRenderer::render(const Track&         track,
                            Frame                timeline_frame,
                            int                  block_frames,
                            float**              out,
                            int                  num_out_channels,
                            const SourceManager& sources,
                            BungeeVoiceManager*  bungee_voices,
                            int                  engine_sample_rate,
                            Semitones            effective_semitones,
                            const Song*          active_song,
                            bool                 track_is_silent,
                            float                track_gain_override,
                            bool                 crossfade_short,
                            Frame                crossfade_short_frames,
                            bool                 crossfade_solo_in) noexcept {
    // When the caller supplies a gain override it also owns mute handling (the
    // mixer applies mute via its own gain ramp and still wants the renderer to
    // run so the source cursor / Bungee voice stay aligned). Only honour the
    // track's own mute flag on the legacy no-override path.
    const bool has_override = !std::isnan(track_gain_override);
    if (!has_override && track.mute) return;
    (void)engine_sample_rate;

    // Use the override when supplied (mixer passes 1.0f to avoid copying the
    // whole Track just to neutralize gain); otherwise the track's own gain.
    const float track_gain = has_override ? track_gain_override : track.gain;

    for (const auto& clip : track.clips) {
        // Per-clip path decision. When the caller doesn't supply the song
        // (legacy code path) we fall back to the bare effective_semitones
        // value — identical to the pre-warp engine, but now mapped through
        // the Varispeed path when pitch is non-zero and warp is absent.
        ClipPathKind path = ClipPathKind::Direct;
        Semitones    clip_semitones = effective_semitones;
        double       clip_warp_ratio = 1.0;
        double       clip_pitch_scale = 1.0;
        if (active_song) {
            const auto decision = resolve_pitch_render_decision(
                track, clip, *active_song, timeline_frame);
            path             = decision.path;
            clip_semitones   = decision.effective_semitones;
            clip_warp_ratio  = decision.warp_time_ratio;
            clip_pitch_scale = decision.pitch_scale;
        } else if (clip_semitones != 0) {
            // Legacy callers (tests, direct invocations) pass a non-null bvm
            // and no song context; keep them on the Bungee path so their
            // bvm setup is exercised. The Phase-4 Varispeed routing requires
            // the song to decide pitch_scale vs warp, and runtime always
            // plumbs the song through, so this branch only ever fires for
            // legacy test paths.
            path = ClipPathKind::Stretched;
        }

        // Plan crossfade (paso 05, D14): en modo reducido la saliente, ya en
        // silencio, ni se decodifica ni se mezcla. Sin crossfade esto no se
        // evalúa (`crossfade_short` falso).
        if ((crossfade_short || crossfade_solo_in) && active_song) {
            CrossfadeWindow window;
            if (crossfade_window_in_range(*active_song, timeline_frame,
                                          timeline_frame + 1, window)) {
                const Region* owner = region_of_clip(*active_song, clip, timeline_frame);
                if (owner && crossfade_out_is_silent(window, *owner, timeline_frame,
                                                     crossfade_short, crossfade_short_frames,
                                                     crossfade_solo_in)) {
                    crossfade_skipped_clip_count_.fetch_add(1, std::memory_order_relaxed);
                    continue;
                }
            }
        }

        ClipBlock cb;
        if (!prepare_clip_block(clip, timeline_frame, block_frames,
                                 track_gain, sources, cb)) {
            continue;
        }
        cb.timeline_frame = timeline_frame + cb.block_offset;
        cb.song = active_song;
        cb.crossfade_short = crossfade_short;
        cb.crossfade_short_frames = crossfade_short_frames;
        cb.crossfade_solo_in = crossfade_solo_in;

        int written = 0;
        switch (path) {
            case ClipPathKind::Direct:
                path_direct_count_.fetch_add(1, std::memory_order_relaxed);
                written = render_path_direct(cb);
                break;
            case ClipPathKind::Varispeed:
                path_varispeed_count_.fetch_add(1, std::memory_order_relaxed);
                written = render_path_varispeed(cb, clip_pitch_scale);
                track_jump_debug_log(
                    "[LT_JUMP_DEBUG][track-renderer] varispeed track=%s clip=%s timeline=%lld runtime_start=%lld runtime_len=%lld source_frame=%lld frames=%d pitch_scale=%.6f written=%d\n",
                    track.id.c_str(),
                    clip.id.c_str(),
                    static_cast<long long>(timeline_frame),
                    static_cast<long long>(clip.timeline_start_frame),
                    static_cast<long long>(clip.length_frames),
                    static_cast<long long>(cb.source_frame),
                    cb.frames_to_read,
                    clip_pitch_scale,
                    written);
                break;
            case ClipPathKind::Stretched:
                path_stretched_count_.fetch_add(1, std::memory_order_relaxed);
                written = render_path_stretched(cb, bungee_voices,
                                                clip_semitones,
                                                clip_warp_ratio,
                                                track.id,
                                                track_is_silent,
                                                active_song);
                break;
        }

        if (written > 0)
            finalise_clip_block(cb, written, out, num_out_channels);
    }
}

// ────────────────────────────────────────────────────────────────────────────
// Helpers
// ────────────────────────────────────────────────────────────────────────────

bool TrackRenderer::prepare_clip_block(const Clip&          clip,
                                        Frame                timeline_frame,
                                        int                  block_frames,
                                        float                track_gain,
                                        const SourceManager& sources,
                                        ClipBlock&           out_block) noexcept {
    const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
    if (timeline_frame >= clip_end) return false;
    if (timeline_frame + block_frames <= clip.timeline_start_frame) return false;

    const DecodedSource* src = sources.get(clip.source_id);
    if (!src || !src->is_loaded()) return false;

    int block_offset = 0;
    Frame source_frame = clip.source_start_frame;
    if (timeline_frame < clip.timeline_start_frame) {
        block_offset = static_cast<int>(clip.timeline_start_frame - timeline_frame);
    } else {
        source_frame = clip.source_start_frame
            + (timeline_frame - clip.timeline_start_frame);
    }

    int frames_to_read = block_frames - block_offset;
    frames_to_read = std::min(frames_to_read,
        static_cast<int>(clip_end - (timeline_frame + block_offset)));
    if (frames_to_read <= 0) return false;
    if (!ensure_scratch_capacity(frames_to_read)) return false;

    out_block.clip          = &clip;
    out_block.src           = src;
    out_block.clip_end      = clip_end;
    out_block.block_offset  = block_offset;
    out_block.source_frame  = source_frame;
    out_block.frames_to_read = frames_to_read;
    out_block.effective_gain = track_gain * clip.gain;
    return true;
}

// ────────────────────────────────────────────────────────────────────────────
// Path: Direct — read source as-is, no DSP.
// ────────────────────────────────────────────────────────────────────────────

int TrackRenderer::render_path_direct(const ClipBlock& cb) noexcept {
    // Una fuente MONO suena por los dos lados (el paneo la mueve despues); una
    // ESTEREO se lee tal cual, aunque un lado venga en silencio. La decision es
    // por clip y por el numero de canales de la fuente, como en Varispeed y
    // Stretched: el mezclador ya no adivina "fuente de un lado" por silencio.
    float* read_into[2] = { scratch_l_.data(), scratch_r_.data() };
    const bool mono_source = cb.src->channel_count() == 1;
    const int copied = cb.src->read(cb.source_frame, cb.frames_to_read,
                                     read_into, mono_source ? 1 : 2);
    if (copied <= 0) return 0;
    if (mono_source)
        std::copy_n(scratch_l_.begin(), copied, scratch_r_.begin());
    if (copied < cb.frames_to_read) {
        std::fill(scratch_l_.begin() + copied,
                  scratch_l_.begin() + cb.frames_to_read, 0.0f);
        std::fill(scratch_r_.begin() + copied,
                  scratch_r_.begin() + cb.frames_to_read, 0.0f);
    }
    return cb.frames_to_read;
}

// ────────────────────────────────────────────────────────────────────────────
// Path: Varispeed — linear-interpolated resample. Used when pitch != 0 and
// warp is off. Reads ~ceil(N * pitch_scale) source frames and interpolates
// them down/up to N output frames. The clip's runtime length_frames is
// expected to already be shrunk/expanded by the front-end's timeline
// mapping, so `frames_to_read` reflects the audible length; we just need to
// stream source samples `pitch_scale`× as fast as the timeline.
// ────────────────────────────────────────────────────────────────────────────

int TrackRenderer::render_path_varispeed(const ClipBlock& cb,
                                          double           pitch_scale) noexcept {
    if (!(pitch_scale > 0.0) || !std::isfinite(pitch_scale)) return 0;
    if (cb.frames_to_read <= 0) return 0;

    // Source position of the FIRST output frame in this block. The runtime
    // timeline_start_frame and source_start_frame already encode the clip's
    // boundary; the per-block offset (timeline_frame - timeline_start_frame)
    // is measured in audible frames, so we scale it by pitch_scale to get
    // the matching source frame.
    const long long timeline_offset_in_clip =
        static_cast<long long>(cb.source_frame - cb.clip->source_start_frame);
    const double source_start = static_cast<double>(cb.clip->source_start_frame)
        + static_cast<double>(timeline_offset_in_clip) * pitch_scale;

    // We need ceil(N * scale) + 1 source samples to interpolate N output
    // samples. +1 for the right-hand neighbour of the last fractional index.
    const int input_capacity = std::min(
        static_cast<int>(bungee_in_l_.size()),
        static_cast<int>(bungee_in_r_.size()));
    const int frames_needed = static_cast<int>(std::ceil(
        static_cast<double>(cb.frames_to_read) * pitch_scale)) + 1;
    if (frames_needed > input_capacity || frames_needed <= 0) return 0;

    // Clamp source read to the source's available range; fill any tail with
    // zeros so the interpolation reads valid memory.
    const Frame src_end = cb.src->duration_frames();
    const Frame read_start_floor = static_cast<Frame>(std::floor(source_start));
    const Frame read_start = std::max<Frame>(0, read_start_floor);
    const int leading_zeros = static_cast<int>(read_start - read_start_floor);
    const int after_leading = frames_needed - leading_zeros;
    const int available = (after_leading <= 0 || read_start >= src_end)
        ? 0
        : static_cast<int>(std::min<long long>(
            after_leading, static_cast<long long>(src_end - read_start)));

    if (leading_zeros > 0) {
        std::fill(bungee_in_l_.begin(),
                  bungee_in_l_.begin() + leading_zeros, 0.0f);
        std::fill(bungee_in_r_.begin(),
                  bungee_in_r_.begin() + leading_zeros, 0.0f);
    }

    int got = 0;
    if (available > 0) {
        float* read_into[2] = {
            bungee_in_l_.data() + leading_zeros,
            bungee_in_r_.data() + leading_zeros };
        got = cb.src->read(read_start, available, read_into,
                           std::min(2, cb.src->channel_count()));
        if (got > 0 && cb.src->channel_count() == 1) {
            std::copy_n(bungee_in_l_.begin() + leading_zeros, got,
                        bungee_in_r_.begin() + leading_zeros);
        }
    }
    const int tail_start = leading_zeros + std::max(0, got);
    if (tail_start < frames_needed) {
        std::fill(bungee_in_l_.begin() + tail_start,
                  bungee_in_l_.begin() + frames_needed, 0.0f);
        std::fill(bungee_in_r_.begin() + tail_start,
                  bungee_in_r_.begin() + frames_needed, 0.0f);
    }

    // Fractional cursor inside the input buffer for output sample 0.
    const double cursor0 = source_start - static_cast<double>(read_start_floor);
    for (int i = 0; i < cb.frames_to_read; ++i) {
        const double pos = cursor0 + static_cast<double>(i) * pitch_scale;
        const int idx0 = static_cast<int>(std::floor(pos));
        if (idx0 < 0 || idx0 + 1 >= frames_needed) {
            scratch_l_[static_cast<std::size_t>(i)] = 0.0f;
            scratch_r_[static_cast<std::size_t>(i)] = 0.0f;
            continue;
        }
        const float frac = static_cast<float>(pos - static_cast<double>(idx0));
        const float l0 = bungee_in_l_[static_cast<std::size_t>(idx0)];
        const float l1 = bungee_in_l_[static_cast<std::size_t>(idx0 + 1)];
        const float r0 = bungee_in_r_[static_cast<std::size_t>(idx0)];
        const float r1 = bungee_in_r_[static_cast<std::size_t>(idx0 + 1)];
        scratch_l_[static_cast<std::size_t>(i)] = l0 + (l1 - l0) * frac;
        scratch_r_[static_cast<std::size_t>(i)] = r0 + (r1 - r0) * frac;
    }
    return cb.frames_to_read;
}

// ────────────────────────────────────────────────────────────────────────────
// Path: Stretched — Bungee with pitch_scale and time_ratio in a single voice.
// Replaces the old separate Pitch / Warp / Cascade paths; Bungee::Stream
// handles pitch + warp simultaneously in the same grain pipeline.
// ────────────────────────────────────────────────────────────────────────────

int TrackRenderer::render_path_stretched(const ClipBlock&     cb,
                                          BungeeVoiceManager*  bungee_voices,
                                          Semitones            effective_semitones,
                                          double               warp_time_ratio,
                                          const Id&            track_id,
                                          bool                 track_is_silent,
                                          const Song*          song) noexcept {
    auto bv = bungee_voices ? bungee_voices->voice_for_shared(cb.clip->id)
                            : nullptr;
    if (!bv) {
        pitch_missing_stream_silence_count_.fetch_add(1, std::memory_order_relaxed);
        return 0;
    }

    const int bungee_in_capacity = std::min(
        static_cast<int>(bungee_in_l_.size()),
        static_cast<int>(bungee_in_r_.size()));
    const double safe_ratio = warp_time_ratio > 0.0 ? warp_time_ratio : 1.0;

    // ── Where the timeline says this clip must have been fed to ──────────
    //
    // Under warp, one timeline frame is `ratio` source frames, so the source
    // position of any timeline frame is a closed-form function of it. Deriving
    // it fresh every block is what stops this path accumulating error: a
    // dropped block, a late rebuild or a rounding remainder is corrected on the
    // very next block instead of surviving as a permanent offset.
    //
    // This mirrors what every other path here already does — prepare_clip_block
    // computes the same mapping for Direct and Varispeed. Warp was the only
    // renderer path integrating a cursor instead, and every timing bug it has
    // ever had traces to that.
    //
    // `feed_lead` is the constant head start Bungee needs over the audio it is
    // emitting, captured once when the voice was anchored. Deliberately not
    // latency_frames(): that reading shifts when the ratio changes (measured:
    // 255 frames going from 1.0 to 0.8333), and folding a moving number into a
    // read address tears the source feed exactly when the user least expects
    // it — at the moment they toggle warp.
    const long long clip_source_start =
        static_cast<long long>(cb.clip->source_start_frame);
    const long long timeline_offset =
        static_cast<long long>(cb.source_frame) - clip_source_start;
    // Con automatización de tempo el ritmo cambia por el camino: la fuente
    // consumida sale del mapa de la región (clip_source_offset_frames), sigue
    // siendo una función cerrada del fotograma de la línea de tiempo.
    const Frame block_end_view =
        cb.clip->timeline_start_frame + static_cast<Frame>(timeline_offset) + cb.frames_to_read;
    const double source_offset = song
        ? clip_source_offset_frames(*song, *cb.clip, block_end_view, safe_ratio)
        : static_cast<double>(timeline_offset + cb.frames_to_read) * safe_ratio;
    const long long required_fed_through =
        clip_source_start
        + std::llround(source_offset)
        + bv->feed_lead_frames();

    long long feed_wanted = required_fed_through - bv->fed_through();
    if (feed_wanted < 0 || feed_wanted > bungee_in_capacity) {
        // The voice is not where the timeline expects, by more than one block's
        // worth. It was just built, or the transport moved without it hearing.
        // Re-anchor instead of feeding a wrong span: one stale block is
        // recoverable and self-corrects next block, a silently wrong feed is
        // neither.
        bv->reanchor_feed(required_fed_through);
        feed_wanted = 0;
    }
    const int feed_frames = static_cast<int>(feed_wanted);

    // Silent-track gate: hold the feed position against the timeline so the
    // un-mute lands in the right place, but skip the grain synthesis.
    if (track_is_silent) {
        bv->advance_fed_through(feed_frames);
        std::fill(scratch_l_.begin(),
                  scratch_l_.begin() + cb.frames_to_read, 0.0f);
        std::fill(scratch_r_.begin(),
                  scratch_r_.begin() + cb.frames_to_read, 0.0f);
        return cb.frames_to_read;
    }

    const int queued = bv->queued_output_frames();
    const double pitch_scale = std::pow(2.0,
        static_cast<double>(effective_semitones) / 12.0);
    // Read from exactly where the last feed stopped. Contiguity is not an
    // optimisation here: Bungee splices whatever it is handed into one stream.
    const Frame read_from = static_cast<Frame>(bv->fed_through());
    const Frame src_end = cb.src->duration_frames();

    if (feed_frames > 0) {
        std::fill(bungee_in_l_.begin(), bungee_in_l_.begin() + feed_frames, 0.0f);
        std::fill(bungee_in_r_.begin(), bungee_in_r_.begin() + feed_frames, 0.0f);
    }
    const int dst_offset = read_from < 0
        ? static_cast<int>(std::min<Frame>(feed_frames, -read_from))
        : 0;
    const Frame read_start = std::max<Frame>(0, read_from);
    const int available = (dst_offset >= feed_frames || read_start >= src_end)
        ? 0
        : static_cast<int>(std::min<long long>(
            feed_frames - dst_offset,
            static_cast<long long>(src_end - read_start)));
    float* read_into[2] = {
        bungee_in_l_.data() + dst_offset,
        bungee_in_r_.data() + dst_offset };
    int got = 0;
    if (available > 0) {
        got = cb.src->read(read_start, available, read_into,
                            std::min(2, cb.src->channel_count()));
        if (got > 0 && cb.src->channel_count() == 1) {
            std::copy_n(bungee_in_l_.begin() + dst_offset, got,
                        bungee_in_r_.begin() + dst_offset);
        }
    }
    if (dst_offset + got < feed_frames) {
        std::fill(bungee_in_l_.begin() + std::max(0, dst_offset + got),
                  bungee_in_l_.begin() + feed_frames, 0.0f);
        std::fill(bungee_in_r_.begin() + std::max(0, dst_offset + got),
                  bungee_in_r_.begin() + feed_frames, 0.0f);
    }
    // ── Warp timing invariants (see TrackRendererDiagnostics) ────────────
    // Record what span of the source this block actually handed the stretcher,
    // so a test — or a production diagnostic — can prove the feed is contiguous
    // and advancing at the requested ratio. Only meaningful when we fed
    // something; a FIFO-drain block feeds nothing and must not count as a gap.
    if (feed_frames > 0) {
        if (last_stretched_feed_end_ >= 0 && last_stretched_clip_ == cb.clip) {
            const long long gap =
                static_cast<long long>(read_from) - last_stretched_feed_end_;
            if (gap != 0) {
                stretched_feed_gap_frames_.fetch_add(
                    static_cast<std::uint64_t>(std::llabs(gap)),
                    std::memory_order_relaxed);
                stretched_feed_gap_events_.fetch_add(1, std::memory_order_relaxed);
            }
        }
        last_stretched_feed_end_ = static_cast<long long>(read_from) + feed_frames;
        last_stretched_clip_ = cb.clip;
        stretched_source_frames_fed_.fetch_add(
            static_cast<std::uint64_t>(feed_frames), std::memory_order_relaxed);
    }
    stretched_output_frames_made_.fetch_add(
        static_cast<std::uint64_t>(cb.frames_to_read), std::memory_order_relaxed);

    const float* in_ptrs[2] = { bungee_in_l_.data(), bungee_in_r_.data() };
    const auto dsp_t0 = std::chrono::steady_clock::now();
    const int produced = bv->render_block(
        in_ptrs, feed_frames, scratch_, cb.frames_to_read, pitch_scale);
    const auto dsp_us = std::chrono::duration_cast<std::chrono::microseconds>(
        std::chrono::steady_clock::now() - dsp_t0).count();
    // Everything we fed was consumed, so the contiguity pointer moves by
    // exactly that much and the next block picks up where this one stopped.
    bv->advance_fed_through(feed_frames);
    const int queued_after = bv->queued_output_frames();

    if (queued > 0 || cb.frames_to_read < feed_frames || safe_ratio != 1.0) {
        track_jump_debug_log(
            "[LT_JUMP_DEBUG][track-renderer] stretched track=%s clip=%s frames=%d queued_before=%d feed=%d produced=%d queued_after=%d read_from=%lld required_fed=%lld lead=%lld pitch=%.6f ratio=%.6f dsp_us=%lld\n",
            track_id.c_str(), cb.clip->id.c_str(),
            cb.frames_to_read, queued, feed_frames, produced, queued_after,
            static_cast<long long>(read_from), required_fed_through,
            bv->feed_lead_frames(),
            pitch_scale, safe_ratio,
            static_cast<long long>(dsp_us));
    }

    // Bungee may return fewer frames than requested during its warm-up
    // window; pad the tail with zeros so the mix bus stays aligned.
    if (produced < cb.frames_to_read) {
        std::fill(scratch_l_.begin() + std::max(0, produced),
                  scratch_l_.begin() + cb.frames_to_read, 0.0f);
        std::fill(scratch_r_.begin() + std::max(0, produced),
                  scratch_r_.begin() + cb.frames_to_read, 0.0f);
    }
    return cb.frames_to_read;
}

// ────────────────────────────────────────────────────────────────────────────
// Apply fades + accumulate into the mix bus.
// ────────────────────────────────────────────────────────────────────────────

void TrackRenderer::finalise_clip_block(const ClipBlock& cb,
                                          int               frames_written,
                                          float**           out,
                                          int               num_out_channels) noexcept {
    const Clip& clip = *cb.clip;
    const int read = frames_written;

    if (clip.fade_in_frames > 0) {
        Frame played = cb.source_frame - clip.source_start_frame;
        for (int f = 0; f < read; ++f) {
            Frame pos = played + f;
            if (pos < clip.fade_in_frames) {
                const float g = render::fade_curve_gain(
                    static_cast<float>(pos) / clip.fade_in_frames,
                    clip.fade_in_curve_x, clip.fade_in_curve_y);
                scratch_l_[static_cast<std::size_t>(f)] *= g;
                scratch_r_[static_cast<std::size_t>(f)] *= g;
            }
        }
    }
    if (clip.fade_out_frames > 0) {
        Frame played = cb.source_frame - clip.source_start_frame;
        for (int f = 0; f < read; ++f) {
            Frame pos = played + f;
            Frame from_end = clip.length_frames - pos;
            if (from_end < clip.fade_out_frames && from_end >= 0) {
                const float g = render::fade_curve_gain(
                    static_cast<float>(from_end) / clip.fade_out_frames,
                    clip.fade_out_curve_x, clip.fade_out_curve_y);
                scratch_l_[static_cast<std::size_t>(f)] *= g;
                scratch_r_[static_cast<std::size_t>(f)] *= g;
            }
        }
    }

    float* dst_l = out[0] + cb.block_offset;
    float* dst_r = (num_out_channels >= 2) ? out[1] + cb.block_offset : nullptr;

    // Plan crossfade (paso 05): si el bloque toca una ventana, la ganancia del
    // clip se multiplica por la de su DUEÑO (curva × máster × fundidos de su
    // canción). El bus no repite el máster dentro de la ventana
    // (fill_region_envelope devuelve 1). Fuera de ventanas: la rama de siempre.
    CrossfadeWindow window;
    if (cb.song && crossfade_window_in_range(*cb.song, cb.timeline_frame,
                                             cb.timeline_frame + read, window)) {
        const Region* owner = region_of_clip(*cb.song, clip, cb.timeline_frame);
        if (owner) {
            // Fuera de la ventana el clip suena con su ganancia de siempre (el bus
            // aplica el máster); dentro, rampa lineal por tramos de 32
            // fotogramas entre valores exactos de (curva × máster × fundidos).
            // La curva es lenta (N >= 0,5 s) y el error de interpolar es < 1e-8;
            // los tramos se parten donde acaba la curva para no extrapolar.
            constexpr Frame kStep = 32;
            const Frame t0 = cb.timeline_frame;
            const int f_lo = static_cast<int>(std::max<Frame>(0, window.start - t0));
            const int f_hi = static_cast<int>(std::min<Frame>(
                read, std::min(window.end(), window.out->end_frame) - t0));
            Frame curve_end = window.end();
            if (cb.crossfade_short && owner == window.out)
                curve_end = std::min(curve_end, window.start + std::min(
                    cb.crossfade_short_frames, window.length));
            auto gain_at = [&](Frame at) {
                return cb.effective_gain * crossfade_owner_gain(
                    window, *owner, at, region_gain_at_frame(*owner, at),
                    cb.crossfade_short, cb.crossfade_short_frames, cb.crossfade_solo_in);
            };
            auto plain = [&](int from, int to) {
                for (int f = from; f < to; ++f) {
                    dst_l[f] += scratch_l_[static_cast<std::size_t>(f)] * cb.effective_gain;
                    if (dst_r)
                        dst_r[f] += scratch_r_[static_cast<std::size_t>(f)] * cb.effective_gain;
                }
            };
            plain(0, std::min(f_lo, read));
            if (f_lo < f_hi) {
                float g_prev = gain_at(t0 + f_lo);
                for (int f = f_lo; f < f_hi;) {
                    Frame n = std::min<Frame>(kStep, f_hi - f);
                    const Frame at = t0 + f;
                    if (at < curve_end) n = std::min(n, curve_end - at);
                    const float g_next = gain_at(at + n);
                    const float dg = (g_next - g_prev) / static_cast<float>(n);
                    for (int i = 0; i < static_cast<int>(n); ++i) {
                        const float g = g_prev + dg * static_cast<float>(i);
                        dst_l[f + i] += scratch_l_[static_cast<std::size_t>(f + i)] * g;
                        if (dst_r)
                            dst_r[f + i] += scratch_r_[static_cast<std::size_t>(f + i)] * g;
                    }
                    g_prev = g_next;
                    f += static_cast<int>(n);
                }
            }
            plain(std::max(f_hi, f_lo), read);
            return;
        }
    }
    for (int f = 0; f < read; ++f) {
        dst_l[f] += scratch_l_[static_cast<std::size_t>(f)] * cb.effective_gain;
        if (dst_r)
            dst_r[f] += scratch_r_[static_cast<std::size_t>(f)] * cb.effective_gain;
    }
}

} // namespace lt
