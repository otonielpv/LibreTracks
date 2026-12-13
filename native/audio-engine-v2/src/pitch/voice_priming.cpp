#include <lt_engine/pitch/voice_priming.h>

#include <lt_engine/pitch/bungee_pitch_voice.h>
#include <lt_engine/sources/source_manager.h>

#include <algorithm>
#include <cmath>
#include <vector>

namespace lt::voice_priming {

namespace {

// Safety cap on the warm loop, in case Bungee never reports convergence with
// some ratio. Never reached in practice: latency settles after roughly 2048
// input frames at any hop setting, and is_warm() breaks the loop there.
constexpr int kMaxWarmFramesAt48k = 28800;  // 600 ms at 48 kHz

// Planar scratch for one priming pass. Allocating here is fine — this is
// control-thread work by construction.
struct Planes {
    std::vector<float> in_l, in_r, out_l, out_r;
    std::vector<const float*> in_ptrs;
    std::vector<float*> out_ptrs;

    Planes(int channel_count, int frames)
        : in_l(static_cast<std::size_t>(frames), 0.0f),
          in_r(static_cast<std::size_t>(frames), 0.0f),
          out_l(static_cast<std::size_t>(frames), 0.0f),
          out_r(static_cast<std::size_t>(frames), 0.0f),
          in_ptrs(static_cast<std::size_t>(channel_count), nullptr),
          out_ptrs(static_cast<std::size_t>(channel_count), nullptr) {
        in_ptrs[0]  = in_l.data();
        out_ptrs[0] = out_l.data();
        if (channel_count >= 2) {
            in_ptrs[1]  = in_r.data();
            out_ptrs[1] = out_r.data();
        }
    }
};

// Output frames to request for `input_frames` at `ratio`. This IS how the
// ratio is set: Bungee derives its speed from the proportion between the two
// counts, so there is no separate parameter that could disagree with them.
int output_for(int input_frames, double ratio, int max_in_frames) {
    const double safe = ratio > 0.0 ? ratio : 1.0;
    const int wanted = static_cast<int>(
        std::llround(static_cast<double>(input_frames) / safe));
    return std::max(1, std::min(wanted, max_in_frames));
}

// Largest input chunk whose output (input / ratio) still fits in
// max_in_frames. output_for() clamps the OUTPUT to max_in_frames, and a clamped
// call silently runs at a different ratio: when warp slows the song down
// (ratio < 1) a full max_in_frames chunk asked for 1.0 instead of the real
// ratio. Bungee shrugged it off; Rubber Band builds its stretcher from the
// first call's ratio, and its start delay was then off by ~250-600 frames, so
// every jump in a slowed-down song landed early.
int input_chunk_cap(int max_in_frames, double ratio) {
    const double safe = ratio > 0.0 ? ratio : 1.0;
    if (safe >= 1.0) return max_in_frames;
    return std::max(1, static_cast<int>(std::floor(static_cast<double>(max_in_frames) * safe)));
}

} // namespace

void warm(BungeePitchVoice& voice,
          int sample_rate,
          int channel_count,
          int max_in_frames,
          double time_ratio,
          double pitch_scale) {
    if (!voice.is_ready()) return;
    const int budget = std::max(0, static_cast<int>(
        static_cast<long long>(kMaxWarmFramesAt48k) * sample_rate / 48000));
    if (budget <= 0 || max_in_frames <= 0) return;
    if (voice.backlog_output_frames() > 0) {
        // Rubber Band: no zero warm-up. align_on_source feeds it real music
        // from before the target instead (preroll_frames), which fills its
        // analysis window with the right context: a cold start on the target
        // blurred and shifted the first transient.
        voice.start_backend(pitch_scale, time_ratio);
        return;
    }

    Planes planes(channel_count, max_in_frames);

    int fed = 0;
    const int chunk_cap = input_chunk_cap(max_in_frames, time_ratio);
    while (fed < budget) {
        const int chunk = std::min(chunk_cap, budget - fed);
        (void)voice.render_block(planes.in_ptrs.data(), chunk,
                                 planes.out_ptrs.data(),
                                 output_for(chunk, time_ratio, max_in_frames),
                                 pitch_scale);
        fed += chunk;
        if (voice.is_warm())
            break;
    }
}

Alignment align_on_source(BungeePitchVoice& voice,
                          const DecodedSource& source,
                          Frame target_source_frame,
                          int channel_count,
                          int max_in_frames,
                          double pitch_scale,
                          double time_ratio) {
    const SourceSpanReader read = [&source](Frame start, int frames, float* const* into) {
        float* planes[2] = {into[0], into[1]};
        const int got = source.read(start, frames, planes,
                                    std::min(2, source.channel_count()));
        if (got > 0 && source.channel_count() == 1)
            std::copy_n(into[0], got, into[1]);
        return got;
    };
    return align_on_source(voice, source.duration_frames(), read,
                           target_source_frame, channel_count, max_in_frames,
                           pitch_scale, time_ratio);
}

Alignment align_on_source(BungeePitchVoice& voice,
                          Frame source_end,
                          const SourceSpanReader& read,
                          Frame target_source_frame,
                          int channel_count,
                          int max_in_frames,
                          double pitch_scale,
                          double time_ratio) {
    const Alignment nothing_to_do{target_source_frame, target_source_frame};
    if (!voice.is_ready() || max_in_frames <= 0) return nothing_to_do;
    const bool rubberband = voice.backlog_output_frames() > 0;
    // Rubber Band needs no latency flush: start_backend positioned it so the
    // first real frame fed is the first one it emits after its start delay,
    // and the trim below cuts the queue to the target exactly.
    const int latency_frames = rubberband ? 0 : static_cast<int>(voice.latency_frames());
    if (!rubberband && latency_frames <= 0) return nothing_to_do;  // not warm yet

    Planes planes(channel_count, max_in_frames);

    const Frame src_end = source_end;
    // Rubber Band starts from the music BEFORE the target (see preroll_frames)
    // and the trim below cuts it away; anything before the file start reads
    // as silence.
    const int preroll = rubberband ? voice.preroll_frames() : 0;
    Frame read_cursor = target_source_frame - preroll;

    // Read `frames` of source at read_cursor into the input planes, zero-padding
    // anything before the start or past the end, and advance the cursor. The
    // feed must stay contiguous: Bungee splices whatever it is handed into one
    // stream and cannot tell that a frame was skipped or repeated.
    auto read_source = [&](int frames) {
        std::fill_n(planes.in_l.begin(), frames, 0.0f);
        std::fill_n(planes.in_r.begin(), frames, 0.0f);
        const int dst_offset = read_cursor < 0
            ? static_cast<int>(std::min<Frame>(frames, -read_cursor))
            : 0;
        const Frame read_start = std::max<Frame>(0, read_cursor);
        const int available = (dst_offset >= frames || read_start >= src_end)
            ? 0
            : static_cast<int>(std::min<long long>(
                frames - dst_offset,
                static_cast<long long>(src_end - read_start)));
        if (available > 0) {
            float* into[2] = {planes.in_l.data() + dst_offset,
                              planes.in_r.data() + dst_offset};
            (void)read(read_start, available, into);
        }
        read_cursor += frames;
    };

    // Captured before any real audio so the readings below convert back into
    // source frames: every frame fed from here is one source frame, read
    // contiguously.
    const long long input_pos_before_real = voice.input_position();
    const Frame real_audio_read_start = target_source_frame;

    // Push `latency_frames` of real source through and discard the output. That
    // output is the flush of the warm silence, so it belongs to positions
    // BEFORE the target; discarding it is what leaves the voice emitting the
    // target next.
    //
    // One loop for every ratio. There used to be two, chosen on
    // |ratio - 1| > 1e-6, which disagreed with the engine's own definition of
    // warp (warp_enabled && warp_source_bpm > 0). Any ratio close enough to 1
    // satisfied one and not the other, and the tests sat in exactly that gap.
    if (rubberband) voice.clear_queued_output();   // warm leftovers are not ours
    const int chunk_cap = input_chunk_cap(max_in_frames, time_ratio);
    int fed = 0;
    while (fed < latency_frames) {
        const int chunk = std::min(chunk_cap, latency_frames - fed);
        read_source(chunk);
        if (rubberband) {
            // Feed without popping: the queue must still hold the frames
            // around the target for the trim below to cut exactly there.
            voice.feed_ahead(planes.in_ptrs.data(), chunk,
                             output_for(chunk, time_ratio, max_in_frames), pitch_scale);
        } else {
            (void)voice.render_block(planes.in_ptrs.data(), chunk,
                                     planes.out_ptrs.data(),
                                     output_for(chunk, time_ratio, max_in_frames),
                                     pitch_scale);
        }
        fed += chunk;
    }
    if (rubberband) {
        // R3 emits whole hops, so the flush ends up to a hop away from the
        // target on either side. The renderer needs the next frame to be
        // EXACTLY the target (it maps timeline to source from there, and a
        // 10 ms slip phases the stems against each other), so keep feeding
        // the real audio until the queue reaches it, then drop the frames
        // that precede it.
        const double target_position =
            static_cast<double>(input_pos_before_real) + static_cast<double>(preroll);
        for (int guard = 0; guard < 64; ++guard) {
            if (voice.trim_output_to(target_position)) break;
            if (voice.output_position() > target_position + 2.0) break;   // overshot
            const int chunk = std::max(1, std::min(chunk_cap, 512));
            read_source(chunk);
            voice.feed_ahead(planes.in_ptrs.data(), chunk,
                             output_for(chunk, time_ratio, max_in_frames), pitch_scale);
        }
    } else {
        voice.clear_queued_output();
    }

    // Ask Bungee where it is instead of predicting it. outputPosition() is the
    // input-frame position of the next sample it will emit.
    const double consumed_before_output =
        voice.output_position() - static_cast<double>(input_pos_before_real)
        - static_cast<double>(preroll);
    const Frame anchor = real_audio_read_start
        + static_cast<Frame>(std::llround(consumed_before_output));

    // Rubber Band only: build the standing backlog of output. It is made of
    // REAL audio from the target onward (everything before it was just
    // discarded), so the queue starts exactly at the anchor and the renderer's
    // constant feed lead simply includes it.
    int backlog_left = voice.backlog_output_frames();
    while (backlog_left > 0) {
        // Both counts must respect max_in_frames AND keep the ratio: clamping
        // only the input would feed R3 a different ratio than the one it runs
        // at (2048 in for 2048 out at 1.15), and the backlog would hold the
        // wrong span of source.
        const double safe = time_ratio > 0.0 ? time_ratio : 1.0;
        const int out_cap = std::max(1, static_cast<int>(
            static_cast<double>(max_in_frames) / std::max(1.0, safe)));
        const int chunk_out = std::min({max_in_frames, backlog_left, out_cap});
        const int chunk_in = std::max(1, std::min(max_in_frames,
            static_cast<int>(std::llround(static_cast<double>(chunk_out) * safe))));
        read_source(chunk_in);
        voice.feed_ahead(planes.in_ptrs.data(), chunk_in, chunk_out, pitch_scale);
        backlog_left -= chunk_out;
    }

    // No output priming. It used to fill the FIFO so the first realtime block
    // needed no synthesis, sized against latency_frames — which can exceed the
    // FIFO capacity, and push_fifo drops the overflow silently after the read
    // cursor has already passed it, tearing the contiguity this function exists
    // to establish. The pipeline is aligned now; the first block synthesises
    // like every other one.
    return Alignment{anchor, read_cursor};
}

} // namespace lt::voice_priming
