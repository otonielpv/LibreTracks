#include <lt_engine/pitch/rubberband_clip_voice.h>

#include <algorithm>
#include <cmath>
#include <vector>

#if LT_ENGINE_HAVE_RUBBERBAND
#include <rubberband/RubberBandStretcher.h>
#endif

namespace lt {

#if LT_ENGINE_HAVE_RUBBERBAND

namespace {
constexpr int kChunk = 512;           // frames per process() call
constexpr int kMaxPrimeChunks = 256;  // bound on the pre-roll loop
}

struct RubberBandClipVoice::Impl {
    std::unique_ptr<RubberBand::RubberBandStretcher> rb;
    // Output not yet handed out, per channel, oldest first.
    std::vector<float> fifo_l, fifo_r;
    std::size_t fifo_read = 0;
    std::size_t to_skip = 0;     // start delay still to discard
    Frame fed_through = 0;       // source frame input has been fed up to
    Frame lead = 0;              // fed_through - source frame of next output
    Frame anchor = 0;            // source frame of the first output sample
    std::vector<float> in_l, in_r, out_l, out_r;

    std::size_t queued() const { return fifo_l.size() - fifo_read; }

    void drain() {
        for (;;) {
            const int avail = rb->available();
            if (avail <= 0) break;
            const std::size_t take = std::min<std::size_t>(static_cast<std::size_t>(avail), out_l.size());
            float* o[2] = {out_l.data(), out_r.data()};
            const std::size_t got = rb->retrieve(o, take);
            if (got == 0) break;
            std::size_t from = 0;
            if (to_skip > 0) {
                from = std::min(to_skip, got);
                to_skip -= from;
            }
            fifo_l.insert(fifo_l.end(), out_l.begin() + from, out_l.begin() + got);
            fifo_r.insert(fifo_r.end(), out_r.begin() + from, out_r.begin() + got);
        }
    }

    void feed(const RubberBandClipVoice::SourceReader& read, int frames) {
        float* i[2] = {in_l.data(), in_r.data()};
        read(fed_through, frames, i);
        const float* ci[2] = {in_l.data(), in_r.data()};
        rb->process(ci, static_cast<std::size_t>(frames), false);
        fed_through += frames;
        drain();
    }

    void compact() {
        if (fifo_read > 65536 && fifo_read * 2 > fifo_l.size()) {
            fifo_l.erase(fifo_l.begin(), fifo_l.begin() + static_cast<std::ptrdiff_t>(fifo_read));
            fifo_r.erase(fifo_r.begin(), fifo_r.begin() + static_cast<std::ptrdiff_t>(fifo_read));
            fifo_read = 0;
        }
    }
};

RubberBandClipVoice::RubberBandClipVoice() : impl_(std::make_unique<Impl>()) {}
RubberBandClipVoice::~RubberBandClipVoice() = default;
bool RubberBandClipVoice::available() noexcept { return true; }

bool RubberBandClipVoice::start(int sample_rate, double pitch_scale, double time_ratio,
                                Frame source_frame, const SourceReader& read) {
    using RB = RubberBand::RubberBandStretcher;
    Impl& d = *impl_;
    // Real-time mode (the offline mode needs the whole input up front and
    // cannot change ratio per block, which tempo automation needs). Default
    // R3 profile: quality over speed, since nobody is waiting on a callback.
    const int options = RB::OptionProcessRealTime | RB::OptionEngineFiner |
                        RB::OptionThreadingNever | RB::OptionChannelsTogether;
    d.rb = std::make_unique<RB>(static_cast<std::size_t>(sample_rate), 2, options,
                                time_ratio > 0.0 ? 1.0 / time_ratio : 1.0,  // RB: output/input
                                pitch_scale > 0.0 ? pitch_scale : 1.0);
    d.rb->setMaxProcessSize(static_cast<std::size_t>(kChunk));
    d.in_l.assign(kChunk, 0.0f);
    d.in_r.assign(kChunk, 0.0f);
    d.out_l.assign(kChunk * 8, 0.0f);
    d.out_r.assign(kChunk * 8, 0.0f);
    d.fifo_l.clear();
    d.fifo_r.clear();
    d.fifo_read = 0;
    d.anchor = source_frame;
    d.fed_through = source_frame;

    // Zero padding the library asks for, then discard its start delay: the
    // first sample we keep is the one that belongs at `source_frame`.
    std::size_t pad = d.rb->getPreferredStartPad();
    std::fill(d.in_l.begin(), d.in_l.end(), 0.0f);
    std::fill(d.in_r.begin(), d.in_r.end(), 0.0f);
    while (pad > 0) {
        const std::size_t n = std::min<std::size_t>(pad, kChunk);
        const float* z[2] = {d.in_l.data(), d.in_r.data()};
        d.rb->process(z, n, false);
        pad -= n;
    }
    d.to_skip = d.rb->getStartDelay();
    d.drain();
    // Pre-roll real audio until a full block is ready: after this, steady
    // state keeps `lead` source frames ahead of the output.
    for (int i = 0; i < kMaxPrimeChunks && d.queued() < 4096; ++i)
        d.feed(read, kChunk);
    d.lead = d.fed_through - d.anchor;
    return d.queued() > 0;
}

void RubberBandClipVoice::render(const SourceReader& read, Frame source_through, int out_frames,
                                 double pitch_scale, float* out_l, float* out_r) {
    Impl& d = *impl_;
    if (!d.rb) {
        std::fill_n(out_l, out_frames, 0.0f);
        std::fill_n(out_r, out_frames, 0.0f);
        return;
    }
    const Frame target = source_through + d.lead;
    const Frame to_feed = std::max<Frame>(0, target - d.fed_through);
    // The stretch is the ratio between what we hand in and what we ask out.
    if (to_feed > 0 && out_frames > 0)
        d.rb->setTimeRatio(static_cast<double>(out_frames) / static_cast<double>(to_feed));
    if (pitch_scale > 0.0) d.rb->setPitchScale(pitch_scale);
    Frame left = to_feed;
    while (left > 0) {
        const int n = static_cast<int>(std::min<Frame>(left, kChunk));
        d.feed(read, n);
        left -= n;
    }
    // Safety net: if the library is still short (ratio rounding), feed a
    // little more rather than emit a hole; the lead absorbs it next block.
    int guard = 0;
    while (static_cast<int>(d.queued()) < out_frames && guard++ < 8) d.feed(read, kChunk);

    const int have = static_cast<int>(std::min<std::size_t>(d.queued(), static_cast<std::size_t>(out_frames)));
    std::copy_n(d.fifo_l.begin() + static_cast<std::ptrdiff_t>(d.fifo_read), have, out_l);
    std::copy_n(d.fifo_r.begin() + static_cast<std::ptrdiff_t>(d.fifo_read), have, out_r);
    d.fifo_read += static_cast<std::size_t>(have);
    if (have < out_frames) {
        std::fill(out_l + have, out_l + out_frames, 0.0f);
        std::fill(out_r + have, out_r + out_frames, 0.0f);
    }
    d.compact();
}

#else  // !LT_ENGINE_HAVE_RUBBERBAND

struct RubberBandClipVoice::Impl {};
RubberBandClipVoice::RubberBandClipVoice() = default;
RubberBandClipVoice::~RubberBandClipVoice() = default;
bool RubberBandClipVoice::available() noexcept { return false; }
bool RubberBandClipVoice::start(int, double, double, Frame, const SourceReader&) { return false; }
void RubberBandClipVoice::render(const SourceReader&, Frame, int out_frames, double,
                                 float* out_l, float* out_r) {
    std::fill_n(out_l, out_frames, 0.0f);
    std::fill_n(out_r, out_frames, 0.0f);
}

#endif

} // namespace lt
