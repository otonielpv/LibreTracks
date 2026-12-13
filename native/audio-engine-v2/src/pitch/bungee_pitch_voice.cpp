#include <lt_engine/pitch/bungee_pitch_voice.h>
#include <lt_engine/diagnostics/rt_guard.h>
#include <atomic>
#include <cstdint>

#ifndef LT_ENGINE_HAVE_BUNGEE
#  define LT_ENGINE_HAVE_BUNGEE 0
#endif
#ifndef LT_ENGINE_HAVE_RUBBERBAND
#  define LT_ENGINE_HAVE_RUBBERBAND 0
#endif

#if LT_ENGINE_HAVE_BUNGEE
#  include <cmath>
#  include <span>
#  include <vector>
#  include <bungee/Bungee.h>
#  include <bungee/Stream.h>
#endif
#if LT_ENGINE_HAVE_BUNGEE && LT_ENGINE_HAVE_RUBBERBAND
#  include <rubberband/RubberBandStretcher.h>
#endif

#include <algorithm>
#include <vector>

namespace lt {

// Voces destruidas dentro del callback. Ver la nota en el cabecero: destruir
// una voz libera los buffers de Bungee, o sea toma el lock del allocator, y
// hacerlo en el hilo de audio es un stall. En producción esto no se instrumenta
// (identificar el hilo de audio requiere la marca del paso 02, que sólo existe
// en el build de tests) y el destructor queda exactamente como estaba.
namespace {
std::atomic<std::uint64_t> g_destroyed_on_audio_thread{0};
}

std::uint64_t BungeePitchVoice::destroyed_on_audio_thread_count() noexcept {
    return g_destroyed_on_audio_thread.load(std::memory_order_relaxed);
}
void BungeePitchVoice::reset_destroyed_on_audio_thread_count() noexcept {
    g_destroyed_on_audio_thread.store(0, std::memory_order_relaxed);
}

namespace {
// Se llama desde los dos destructores (el real y el stub).
inline void note_voice_destruction() noexcept {
#if LT_ENGINE_RT_GUARD
    if (lt::rt::in_realtime_section())
        g_destroyed_on_audio_thread.fetch_add(1, std::memory_order_relaxed);
#endif
}
}

#if LT_ENGINE_HAVE_BUNGEE

struct BungeePitchVoice::Impl {
    using Edition = Bungee::Basic;
    using Stretcher = Bungee::Stretcher<Edition>;
    using Stream = Bungee::Stream<Edition>;

    int sample_rate = 0;
    int channel_count = 0;
    int max_in_frames = 0;
    bool ready = false;

    // How far into the source this voice has been fed, in absolute source
    // frames. Purely a contiguity pointer: the next feed starts here so the
    // stream Bungee sees has no seam. It says nothing about where playback is
    // — the renderer derives that from the timeline every block.
    long long fed_through = 0;
    // fed_through minus the source frame the voice was emitting when it was
    // anchored: the constant head start Bungee needs over its own output.
    long long feed_lead = 0;

    // Clip placement this voice was last built/retimed for. Compared by the
    // manager so an unchanged clip's voice is never hard-retimed (see header).
    long long mapped_timeline_start = 0;
    long long mapped_source_start = 0;
    double    mapped_time_ratio = 1.0;

    std::unique_ptr<Stretcher> stretcher;
    std::unique_ptr<Stream> stream;

    PitchBackend backend = PitchBackend::Bungee;
#if LT_ENGINE_HAVE_RUBBERBAND
    // ── Rubber Band R3 backend ──────────────────────────────────────────
    // Same accounting as Bungee's Stream, so voice_priming works unchanged:
    //   rb_in_total  input frames fed, zero padding included
    //   rb_out_pos   input-frame position of the next frame RETRIEVED from the
    //                stretcher (before our FIFO). Each retrieved batch advances
    //                it by (frames * input-per-output of the call that fed it).
    //   latency      rb_in_total - rb_out_pos, 0 until the first output
    std::unique_ptr<RubberBand::RubberBandStretcher> rb;
    long long rb_in_total = 0;
    double    rb_out_pos = 0.0;
    double    rb_in_per_out = 1.0;   // input frames per output frame, last drain
    std::size_t rb_skip = 0;
    bool      rb_got_output = false;
    static constexpr int kRbBacklogOutputFrames = 2048;
    // Span the per-voice hop phase is spread over: wider than R3's longest hop.
    static constexpr double kRbPhaseSpanFrames = 1024.0;
    int  rb_options = 0;
    bool rb_started = false;

    // (Re)build the stretcher for the pitch and ratio it will actually run at.
    // R3's delay depends on both, and the pad / start delay it reports are
    // only exact for the values it was constructed with, so the first real
    // call rebuilds it (priming runs on the control thread, where allocating
    // is fine) instead of trusting values calibrated at 1.0 / 1.0.
    void rb_start(double pitch, double time_ratio) {
        using RB = RubberBand::RubberBandStretcher;
        rb = std::make_unique<RB>(
            static_cast<std::size_t>(sample_rate),
            static_cast<std::size_t>(channel_count), rb_options,
            time_ratio > 0.0 ? time_ratio : 1.0, pitch > 0.0 ? pitch : 1.0);
        rb->setMaxProcessSize(static_cast<std::size_t>(max_in_frames));
        clear_fifo();
        rb_in_total = 0;
        rb_out_pos = 0.0;
        rb_got_output = false;
        std::size_t pad = rb->getPreferredStartPad();
        std::vector<std::vector<float>> zeros(
            static_cast<std::size_t>(channel_count),
            std::vector<float>(static_cast<std::size_t>(max_in_frames), 0.0f));
        std::vector<const float*> zero_ptrs(static_cast<std::size_t>(channel_count));
        for (int c = 0; c < channel_count; ++c)
            zero_ptrs[static_cast<std::size_t>(c)] = zeros[static_cast<std::size_t>(c)].data();
        while (pad > 0) {
            const std::size_t n = std::min<std::size_t>(
                pad, static_cast<std::size_t>(max_in_frames));
            rb->process(zero_ptrs.data(), n, false);
            rb_in_total += static_cast<long long>(n);
            pad -= n;
        }
        rb_out_pos = static_cast<double>(rb_in_total);
        rb_skip = rb->getStartDelay();
        // Stagger the hop phase between voices. R3 does its work in whole hops,
        // so voices that all started on the same frame hop on the same audio
        // block: with small device buffers every Nth block carries the whole
        // song's synthesis (p99 3-5x the average) and that is what drops out.
        // Extra zero input shifts where this voice's hop boundaries fall. It
        // sits AFTER the position origin above, so it only shows up as extra
        // latency, which the position accounting already measures.
        static std::atomic<unsigned> voice_serial{0};
        const unsigned serial = voice_serial.fetch_add(1, std::memory_order_relaxed);
        // Golden-ratio spacing: any run of consecutive voices spreads evenly.
        const double golden = 0.6180339887498949;
        double frac = static_cast<double>(serial) * golden;
        frac -= std::floor(frac);
        std::size_t phase = static_cast<std::size_t>(frac * kRbPhaseSpanFrames);
        while (phase > 0) {
            const std::size_t n = std::min<std::size_t>(
                phase, static_cast<std::size_t>(max_in_frames));
            rb->process(zero_ptrs.data(), n, false);
            rb_in_total += static_cast<long long>(n);
            phase -= n;
        }
        rb_drain(1.0);
        rb_started = true;
    }

    double rb_latency() const noexcept {
        return rb_got_output ? static_cast<double>(rb_in_total) - rb_out_pos : 0.0;
    }

    // Feed `in_frames` for `out_frames` of output, then move whatever the
    // stretcher has ready into the FIFO.
    void rb_process(const float* const* input, int in_frames, int out_frames,
                    double pitch) {
        rb->setPitchScale(pitch > 0.0 ? pitch : 1.0);
        if (in_frames > 0 && out_frames > 0)
            rb->setTimeRatio(static_cast<double>(out_frames) / static_cast<double>(in_frames));
        rb->process(input, static_cast<std::size_t>(in_frames), false);
        rb_in_total += in_frames;
        rb_drain(out_frames > 0 ? static_cast<double>(in_frames) / out_frames : 1.0);
    }

    void rb_drain(double in_per_out) {
        for (;;) {
            const int avail = rb->available();
            if (avail <= 0) break;
            const std::size_t take = std::min<std::size_t>(
                static_cast<std::size_t>(avail), static_cast<std::size_t>(max_in_frames));
            const std::size_t got = rb->retrieve(process_ptrs.data(), take);
            if (got == 0) break;
            std::size_t from = 0;
            if (rb_skip > 0) {
                from = std::min(rb_skip, got);
                rb_skip -= from;
                if (from > 0 && from < got) {
                    for (int c = 0; c < channel_count; ++c) {
                        auto& plane = process_planes[static_cast<std::size_t>(c)];
                        std::copy(plane.begin() + static_cast<std::ptrdiff_t>(from),
                                  plane.begin() + static_cast<std::ptrdiff_t>(got), plane.begin());
                    }
                }
            }
            const std::size_t kept = got - from;
            if (kept > 0) {
                push_fifo(static_cast<int>(kept));
                rb_out_pos += static_cast<double>(kept) * in_per_out;
                rb_in_per_out = in_per_out;
                rb_got_output = true;
            }
        }
    }
#endif

    int fade_total_frames = 0;
    int fade_frames_done = 0;

    // Latency-convergence tracking for is_warm(). Bungee's latency climbs in
    // steps as the analysis pipeline fills, then holds. Two consecutive
    // readings at the same value mean it has settled.
    double last_latency = -1.0;
    int    latency_stable_blocks = 0;
    bool   warm = false;

    void observe_latency(double latency) noexcept {
        // latency() is only meaningful once a grain has been synthesised;
        // before that Stream::outputPosition() has no chunk to interpolate.
        if (!(latency > 0.0)) {
            last_latency = -1.0;
            latency_stable_blocks = 0;
            return;
        }
        if (last_latency >= 0.0 && std::abs(latency - last_latency) < 0.5)
            ++latency_stable_blocks;
        else
            latency_stable_blocks = 0;
        last_latency = latency;
        if (latency_stable_blocks >= 2)
            warm = true;
    }

    int fifo_capacity_frames = 0;
    int fifo_read = 0;
    int fifo_size = 0;
    std::vector<std::vector<float>> process_planes;
    std::vector<float*> process_ptrs;
    std::vector<std::vector<float>> fifo_planes;

    void clear_fifo() noexcept {
        fifo_read = 0;
        fifo_size = 0;
    }

    int fifo_write_index() const noexcept {
        return fifo_capacity_frames > 0
            ? (fifo_read + fifo_size) % fifo_capacity_frames
            : 0;
    }

    void push_fifo(int frames) noexcept {
        if (frames <= 0 || fifo_capacity_frames <= 0) return;
        const int writable = std::min(frames, fifo_capacity_frames - fifo_size);
        int written = 0;
        while (written < writable) {
            const int dst = (fifo_write_index() + written) % fifo_capacity_frames;
            const int n = std::min(writable - written, fifo_capacity_frames - dst);
            for (int c = 0; c < channel_count; ++c) {
                std::copy_n(process_planes[static_cast<std::size_t>(c)].data() + written,
                            n,
                            fifo_planes[static_cast<std::size_t>(c)].data() + dst);
            }
            written += n;
        }
        fifo_size += writable;
    }

    int pop_fifo(float* const* output, int output_offset, int frames) noexcept {
        if (!output || frames <= 0 || fifo_size <= 0 || fifo_capacity_frames <= 0)
            return 0;
        const int readable = std::min(frames, fifo_size);
        int read = 0;
        while (read < readable) {
            const int src = (fifo_read + read) % fifo_capacity_frames;
            const int n = std::min(readable - read, fifo_capacity_frames - src);
            for (int c = 0; c < channel_count; ++c) {
                if (output[c]) {
                    std::copy_n(fifo_planes[static_cast<std::size_t>(c)].data() + src,
                                n,
                                output[c] + output_offset + read);
                }
            }
            read += n;
        }
        fifo_read = (fifo_read + readable) % fifo_capacity_frames;
        fifo_size -= readable;
        if (fifo_size == 0)
            fifo_read = 0;
        return readable;
    }

    void apply_fade(float* const* output, int offset, int frames) noexcept {
        if (!output || frames <= 0 || fade_frames_done >= fade_total_frames)
            return;
        const int n = std::min(frames, fade_total_frames - fade_frames_done);
        const double inv_total = 1.0 / static_cast<double>(fade_total_frames);
        for (int i = 0; i < n; ++i) {
            const double t = static_cast<double>(fade_frames_done + i) * inv_total;
            const double s = std::sin(t * 1.5707963267948966);
            const float gain = static_cast<float>(s * s);
            for (int c = 0; c < channel_count; ++c) {
                if (output[c]) output[c][offset + i] *= gain;
            }
        }
        fade_frames_done += n;
    }
};

BungeePitchVoice::BungeePitchVoice()
    : impl_(std::make_unique<Impl>()) {}

BungeePitchVoice::~BungeePitchVoice() { note_voice_destruction(); }
BungeePitchVoice::BungeePitchVoice(BungeePitchVoice&&) noexcept = default;
BungeePitchVoice& BungeePitchVoice::operator=(BungeePitchVoice&&) noexcept = default;

bool BungeePitchVoice::configure(int sample_rate,
                                 int channel_count,
                                 int max_input_frames_per_block) {
    return configure(sample_rate, channel_count, max_input_frames_per_block,
                     pitch_backend::current());
}

bool BungeePitchVoice::configure(int sample_rate,
                                 int channel_count,
                                 int max_input_frames_per_block,
                                 PitchBackend backend) {
    if (!impl_) return false;
#if !LT_ENGINE_HAVE_RUBBERBAND
    if (backend != PitchBackend::Bungee) backend = PitchBackend::Bungee;
#endif
    impl_->backend = backend;
    if (sample_rate <= 0 || channel_count <= 0 || max_input_frames_per_block <= 0)
        return false;

    impl_->sample_rate = sample_rate;
    impl_->channel_count = channel_count;
    impl_->max_in_frames = max_input_frames_per_block;
    impl_->ready = false;

    try {
        Bungee::SampleRates rates{sample_rate, sample_rate};
        // log2SynthesisHopAdjust = 0: Bungee's default granularity, its best
        // quality. Structural latency, Bungee 2.4.24 Basic at 44.1 kHz:
        //
        //   hop =  0   9728 frames   220.6 ms   <- shipped
        //   hop = -1   4864 frames   110.3 ms
        //
        // -1 shipped until 2026-11-17. It was dropped because the latency is no
        // longer what the user hears: voices are warmed and prefed on the
        // control thread (voice_priming::align_on_source), so a jump or seek
        // starts aligned either way. Measured at 48 kHz with 12 voices at -2 st
        // (bench_bungee_voice_cost and an A/B render): audio-thread CPU 11.9%
        // vs 11.6% of the block, priming 39 ms vs 26 ms, and hop 0 won the
        // listening test. +1 has p95 spikes at twice the cost, so it is out.
        // -2 was rejected earlier on quality.
        if (backend == PitchBackend::Bungee) {
            impl_->stretcher = std::make_unique<Impl::Stretcher>(
                rates, channel_count, 0);
            impl_->stream = std::make_unique<Impl::Stream>(
                *impl_->stretcher, max_input_frames_per_block, channel_count);
        }

        impl_->fifo_capacity_frames = std::max(max_input_frames_per_block * 4,
                                               max_input_frames_per_block + 1);
        // R3 keeps a standing backlog and, while priming, holds a whole
        // latency of output until the trim: a FIFO sized to the block (as for
        // Bungee) overflows and push_fifo drops frames silently, which tears
        // the position accounting. 16384 frames covers latency + backlog with
        // room for any device block.
        if (backend != PitchBackend::Bungee)
            impl_->fifo_capacity_frames = std::max(impl_->fifo_capacity_frames, 16384);
        impl_->process_planes.assign(
            static_cast<std::size_t>(channel_count),
            std::vector<float>(static_cast<std::size_t>(max_input_frames_per_block), 0.0f));
        impl_->process_ptrs.assign(static_cast<std::size_t>(channel_count), nullptr);
        impl_->fifo_planes.assign(
            static_cast<std::size_t>(channel_count),
            std::vector<float>(static_cast<std::size_t>(impl_->fifo_capacity_frames), 0.0f));
        for (int c = 0; c < channel_count; ++c) {
            impl_->process_ptrs[static_cast<std::size_t>(c)] =
                impl_->process_planes[static_cast<std::size_t>(c)].data();
        }
        impl_->clear_fifo();
        impl_->fade_total_frames = std::max(1, (sample_rate * 5) / 1000);
        impl_->fade_frames_done = 0;
#if LT_ENGINE_HAVE_RUBBERBAND
        if (backend != PitchBackend::Bungee) {
            using RB = RubberBand::RubberBandStretcher;
            // R3 in real-time mode. "Fast" trades low-frequency resolution
            // and some pitch-shift fidelity for ~2.5x less CPU; "Quality" is
            // the library's default profile. Threading off: the engine owns
            // its own render threads and R3's would fight them.
            int options = RB::OptionProcessRealTime | RB::OptionEngineFiner |
                          RB::OptionThreadingNever | RB::OptionChannelsTogether;
            if (backend == PitchBackend::RubberBandFast)
                options |= RB::OptionPitchHighSpeed | RB::OptionWindowShort;
            impl_->rb_options = options;
            impl_->rb_started = false;
            impl_->rb_start(1.0, 1.0);
            impl_->rb_started = false;   // rebuilt on the first real call
        }
#endif
    } catch (...) {
        impl_->stretcher.reset();
        impl_->stream.reset();
#if LT_ENGINE_HAVE_RUBBERBAND
        impl_->rb.reset();
#endif
        return false;
    }
    impl_->ready = true;
    return true;
}

bool BungeePitchVoice::is_ready() const noexcept {
    return impl_ && impl_->ready;
}

const char* BungeePitchVoice::backend_name() const noexcept {
    if (!impl_) return "unavailable";
    switch (impl_->backend) {
        case PitchBackend::RubberBandFast: return "rubberband_fast";
        case PitchBackend::RubberBandQuality: return "rubberband_quality";
        default: return "bungee_basic";
    }
}

PitchBackend BungeePitchVoice::backend() const noexcept {
    return impl_ ? impl_->backend : PitchBackend::Bungee;
}

int BungeePitchVoice::backlog_output_frames() const noexcept {
#if LT_ENGINE_HAVE_RUBBERBAND
    if (impl_ && impl_->backend != PitchBackend::Bungee)
        return Impl::kRbBacklogOutputFrames;
#endif
    return 0;
}

void BungeePitchVoice::start_backend(double pitch_scale, double in_per_out) noexcept {
#if LT_ENGINE_HAVE_RUBBERBAND
    if (!impl_ || !impl_->rb || impl_->rb_started) return;
    const double safe = in_per_out > 0.0 ? in_per_out : 1.0;
    impl_->rb_in_per_out = safe;
    impl_->rb_start(pitch_scale, 1.0 / safe);
    impl_->warm = true;
#else
    (void)pitch_scale;
    (void)in_per_out;
#endif
}

int BungeePitchVoice::preroll_frames() const noexcept {
#if LT_ENGINE_HAVE_RUBBERBAND
    if (!impl_ || !impl_->rb || !impl_->rb_started) return 0;
    const double frames = 2.0 * static_cast<double>(impl_->rb_skip) * impl_->rb_in_per_out;
    return static_cast<int>(std::ceil(frames));
#else
    return 0;
#endif
}

void BungeePitchVoice::feed_ahead(const float* const* input, int input_frames,
                                  int output_frames, double pitch_scale) noexcept {
#if LT_ENGINE_HAVE_RUBBERBAND
    if (!impl_ || !impl_->ready || !impl_->rb || input_frames <= 0 || output_frames <= 0)
        return;
    impl_->rb_process(input, std::min(input_frames, impl_->max_in_frames),
                      output_frames, pitch_scale);
#else
    (void)input; (void)input_frames; (void)output_frames; (void)pitch_scale;
#endif
}

int BungeePitchVoice::render_block(const float* const* input,
                                   int input_frames,
                                   float* const* output,
                                   int output_frames,
                                   double pitch_scale) noexcept {
    if (!impl_ || !impl_->ready || input_frames < 0 || output_frames <= 0)
        return 0;
    if (!impl_->stream
#if LT_ENGINE_HAVE_RUBBERBAND
        && !impl_->rb
#endif
    ) return 0;
    if (!output) return 0;

    auto& I = *impl_;

#if LT_ENGINE_HAVE_RUBBERBAND
    if (I.rb) {
        // Rubber Band keeps a standing backlog in the FIFO, so unlike Bungee
        // the FIFO is never "empty enough" to skip the feed: the input handed
        // over is ALWAYS consumed (the caller already advanced its feed
        // position for it), and the block is served from the queue afterwards.
        const int in_frames = std::min(input_frames, I.max_in_frames);
        if (!I.rb_started && in_frames > 0)
            I.rb_start(pitch_scale, static_cast<double>(output_frames) / in_frames);
        if (in_frames > 0)
            I.rb_process(input, in_frames, output_frames, pitch_scale);
        // R3 needs no convergence wait: rb_start already ran the start pad at
        // the real pitch and ratio, so its delay is known the moment the first
        // output appears. Waiting for two equal latency readings, as Bungee
        // does, never happens with R3 (its latency moves in whole hops) and
        // burned the whole 600 ms warm budget: ~33 ms per voice for "fast",
        // ~82 ms for the default profile, on every jump and every play.
        if (I.rb_started && I.rb_got_output) I.warm = true;
        const int delivered_rb = I.pop_fifo(output, 0, output_frames);
        I.apply_fade(output, 0, delivered_rb);
        return delivered_rb;
    }
#endif

    // Anything already synthesised comes out first. A block served entirely
    // from here consumed no input, so the feed position must not move — and it
    // does not, because this function no longer owns a position at all.
    int delivered = I.pop_fifo(output, 0, output_frames);
    I.apply_fade(output, 0, delivered);
    if (delivered >= output_frames || input_frames <= 0)
        return delivered;

    // Bungee::Stream::process derives its speed from the two frame counts:
    //     speed = inputFrameCount / outputFrameCount
    // so handing over `input_frames` of source for `process_frames` of output
    // IS how the warp ratio is set. There is no separate ratio to keep in
    // agreement, which is the point: the caller sized the span from the
    // timeline, and that span is honoured exactly.
    //
    // Both sides are capped at max_in_frames — the output because
    // I.process_planes is sized to it, the input because that is the
    // maxInputFrameCount the Stream was constructed with.
    const int process_frames = std::min(output_frames - delivered, I.max_in_frames);
    const int input_to_consume = std::min(input_frames, I.max_in_frames);
    if (process_frames > 0) {
        const int produced = I.stream->process(
            input,
            I.process_ptrs.data(),
            input_to_consume,
            static_cast<double>(process_frames),
            pitch_scale);
        I.observe_latency(I.stream->latency());
        I.push_fifo(produced);
        const int popped = I.pop_fifo(output, delivered, output_frames - delivered);
        I.apply_fade(output, delivered, popped);
        delivered += popped;
    }

    return delivered;
}

int BungeePitchVoice::queued_output_frames() const noexcept {
    return impl_ ? impl_->fifo_size : 0;
}

long long BungeePitchVoice::input_position() const noexcept {
#if LT_ENGINE_HAVE_RUBBERBAND
    if (impl_ && impl_->rb) return impl_->rb_in_total;
#endif
    if (!impl_ || !impl_->stream) return 0;
    return static_cast<long long>(impl_->stream->inputPosition());
}

double BungeePitchVoice::output_position() const noexcept {
#if LT_ENGINE_HAVE_RUBBERBAND
    // R3: rb_out_pos counts what was RETRIEVED, part of which still waits in
    // the FIFO, so the next emitted frame is that far back.
    if (impl_ && impl_->rb)
        return impl_->rb_out_pos
             - static_cast<double>(impl_->fifo_size) * impl_->rb_in_per_out;
#endif
    if (!impl_ || !impl_->stream) return 0.0;
    return impl_->stream->outputPosition();
}

double BungeePitchVoice::latency_frames() const noexcept {
#if LT_ENGINE_HAVE_RUBBERBAND
    if (impl_ && impl_->rb) {
        // Before the first output (start_backend, no input yet) report what
        // the pipeline will hold: the start delay plus any hop-phase zeros.
        // The no-prefeed fallbacks skip this far into the source so the voice
        // does not run permanently late.
        if (!impl_->rb_got_output && impl_->rb_started)
            return static_cast<double>(impl_->rb_in_total) - impl_->rb_out_pos
                 + static_cast<double>(impl_->rb_skip) * impl_->rb_in_per_out;
        return impl_->rb_latency();
    }
#endif
    if (!impl_ || !impl_->stream) return 0.0;
    return impl_->stream->latency();
}

bool BungeePitchVoice::is_warm() const noexcept {
    return impl_ && impl_->warm;
}

void BungeePitchVoice::arm_fade_in(int fade_ms) noexcept {
    if (!impl_) return;
    const int sr = impl_->sample_rate;
    if (sr <= 0 || fade_ms <= 0) {
        impl_->fade_total_frames = 0;
        impl_->fade_frames_done = 0;
        return;
    }
    impl_->fade_total_frames = std::max(1, (sr * fade_ms) / 1000);
    impl_->fade_frames_done = 0;
}

void BungeePitchVoice::set_feed_anchor(long long anchor_source_frame,
                                       long long fed_through) noexcept {
    if (!impl_) return;
    impl_->fed_through = fed_through;
    impl_->feed_lead   = fed_through - anchor_source_frame;
}

long long BungeePitchVoice::fed_through() const noexcept {
    return impl_ ? impl_->fed_through : 0;
}

long long BungeePitchVoice::feed_lead_frames() const noexcept {
    return impl_ ? impl_->feed_lead : 0;
}

void BungeePitchVoice::advance_fed_through(long long frames) noexcept {
    if (impl_ && frames > 0) impl_->fed_through += frames;
}

void BungeePitchVoice::reanchor_feed(long long fed_through) noexcept {
    if (impl_) impl_->fed_through = fed_through;
}

void BungeePitchVoice::clear_queued_output() noexcept {
    if (impl_) impl_->clear_fifo();
}

bool BungeePitchVoice::trim_output_to(double position) noexcept {
#if LT_ENGINE_HAVE_RUBBERBAND
    if (!impl_ || !impl_->rb) return false;
    auto& I = *impl_;
    const double front = I.rb_out_pos - static_cast<double>(I.fifo_size) * I.rb_in_per_out;
    const double ahead = position - front;           // input frames to drop
    if (ahead < -2.0) return false;                  // already past the target
    const int drop = ahead <= 0.0 ? 0
        : static_cast<int>(std::llround(ahead / I.rb_in_per_out));
    if (drop > I.fifo_size) return false;            // the queue does not reach it yet
    if (drop > 0) {
        I.fifo_read = (I.fifo_read + drop) % I.fifo_capacity_frames;
        I.fifo_size -= drop;
        if (I.fifo_size == 0) I.fifo_read = 0;
    }
    return true;
#else
    (void)position;
    return false;
#endif
}

void BungeePitchVoice::set_clip_mapping(long long timeline_start_frame,
                                        long long source_start_frame,
                                        double time_ratio) noexcept {
    if (impl_) {
        impl_->mapped_timeline_start = timeline_start_frame;
        impl_->mapped_source_start = source_start_frame;
        impl_->mapped_time_ratio = time_ratio;
    }
}

long long BungeePitchVoice::mapped_timeline_start() const noexcept {
    return impl_ ? impl_->mapped_timeline_start : 0;
}

long long BungeePitchVoice::mapped_source_start() const noexcept {
    return impl_ ? impl_->mapped_source_start : 0;
}

double BungeePitchVoice::mapped_time_ratio() const noexcept {
    return impl_ ? impl_->mapped_time_ratio : 1.0;
}

#else

struct BungeePitchVoice::Impl {};

BungeePitchVoice::BungeePitchVoice() = default;
BungeePitchVoice::~BungeePitchVoice() { note_voice_destruction(); }
BungeePitchVoice::BungeePitchVoice(BungeePitchVoice&&) noexcept = default;
BungeePitchVoice& BungeePitchVoice::operator=(BungeePitchVoice&&) noexcept = default;

bool BungeePitchVoice::trim_output_to(double) noexcept { return false; }
bool BungeePitchVoice::configure(int, int, int) { return false; }
bool BungeePitchVoice::configure(int, int, int, PitchBackend) { return false; }
PitchBackend BungeePitchVoice::backend() const noexcept { return PitchBackend::Bungee; }
int BungeePitchVoice::backlog_output_frames() const noexcept { return 0; }
void BungeePitchVoice::start_backend(double, double) noexcept {}
int BungeePitchVoice::preroll_frames() const noexcept { return 0; }
void BungeePitchVoice::feed_ahead(const float* const*, int, int, double) noexcept {}
bool BungeePitchVoice::is_ready() const noexcept { return false; }
const char* BungeePitchVoice::backend_name() const noexcept { return "unavailable"; }

long long BungeePitchVoice::input_position() const noexcept { return 0; }
double BungeePitchVoice::output_position() const noexcept { return 0.0; }
double BungeePitchVoice::latency_frames() const noexcept { return 0.0; }
bool BungeePitchVoice::is_warm() const noexcept { return false; }
void BungeePitchVoice::arm_fade_in(int) noexcept {}
int BungeePitchVoice::queued_output_frames() const noexcept { return 0; }

int BungeePitchVoice::render_block(const float* const*,
                                   int,
                                   float* const* output,
                                   int output_frames,
                                   double) noexcept {
    if (output && output_frames > 0) {
        for (int ch = 0; ch < 2; ++ch) {
            if (output[ch])
                std::fill(output[ch], output[ch] + output_frames, 0.0f);
        }
    }
    return 0;
}

void BungeePitchVoice::set_feed_anchor(long long, long long) noexcept {}
long long BungeePitchVoice::fed_through() const noexcept { return 0; }
long long BungeePitchVoice::feed_lead_frames() const noexcept { return 0; }
void BungeePitchVoice::advance_fed_through(long long) noexcept {}
void BungeePitchVoice::reanchor_feed(long long) noexcept {}
void BungeePitchVoice::clear_queued_output() noexcept {}
void BungeePitchVoice::set_clip_mapping(long long, long long, double) noexcept {}
long long BungeePitchVoice::mapped_timeline_start() const noexcept { return 0; }
long long BungeePitchVoice::mapped_source_start() const noexcept { return 0; }
double BungeePitchVoice::mapped_time_ratio() const noexcept { return 1.0; }

#endif

} // namespace lt
