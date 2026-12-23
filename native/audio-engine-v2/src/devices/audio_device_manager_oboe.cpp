// ---------------------------------------------------------------------------
// AudioDeviceManager — Oboe (AAudio) backend for Android.
//
// Mirrors the JUCE backend's contract exactly (see audio_device_manager.cpp):
// open_device() opens AND starts the stream; the engine only ever calls
// open_device()/close_device(). Android has no user-facing device list — the
// OS routes the default output (speaker/headphones/BT) itself — so
// list_devices() reports a single virtual "system output" descriptor.
//
// The render layer expects PLANAR float channels; Oboe delivers an
// INTERLEAVED buffer. The adaptor renders into pre-allocated planar buffers
// (sized at construction — never on the audio thread) and interleaves into
// the stream buffer, chunking if the device ever asks for more frames than
// the planar capacity.
// ---------------------------------------------------------------------------

#include <lt_engine/devices/audio_device_manager.h>

#if LT_ENGINE_USE_OBOE

#include <oboe/Oboe.h>

#include <lt_engine/debug/logging.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <exception>
#include <memory>
#include <mutex>
#include <string>
#include <utility>
#include <vector>

namespace lt {

namespace {

constexpr int kOutputChannels = 2;

// Hard guard at the device boundary, NOT a limiter. The Mixer already runs
// soft_limit_output() (knee 0.98, ceiling 0.999) on the final sum, so nothing
// above ±1 should ever get here. There used to be a tanh soft clip here with
// its knee at -3 dBFS: Android-only, it squashed every peak of a hot
// multitrack and took the punch out of it. The crackle it was added for was
// really the int16 decode cache wrapping, fixed at the source in 820dcb42.
inline float clamp_unit(float sample) noexcept {
    return std::clamp(sample, -1.0f, 1.0f);
}

// Planar scratch capacity per channel. AAudio bursts are typically 96-1920
// frames; anything larger is handled by chunking the render loop.
constexpr int kMaxRenderChunkFrames = 8192;

constexpr const char* kDeviceName = "Salida de audio del sistema (AAudio)";
constexpr const char* kBackend    = "oboe";

} // namespace

// ---------------------------------------------------------------------------
// Callback adaptor — bridges AudioRenderCallback to oboe's data callback.
// Same diagnostics contract as JuceCallbackAdaptor: EMA of callback duration,
// read-and-reset gap/work maxima, error flag from the stream error callback.
// ---------------------------------------------------------------------------
class OboeCallbackAdaptor : public oboe::AudioStreamDataCallback,
                            public oboe::AudioStreamErrorCallback {
public:
    explicit OboeCallbackAdaptor(AudioRenderCallback* cb) : render_cb_(cb) {
        for (auto& channel : planar_)
            channel.assign(static_cast<size_t>(kMaxRenderChunkFrames), 0.f);
        channel_ptrs_[0] = planar_[0].data();
        channel_ptrs_[1] = planar_[1].data();
    }

    oboe::DataCallbackResult onAudioReady(oboe::AudioStream* stream,
                                          void*              audio_data,
                                          int32_t            num_frames) override {
        // ── Realtime rules: no alloc, no lock, no I/O ──────────────────
        auto t0 = std::chrono::steady_clock::now();

        if (last_callback_end_.time_since_epoch().count() != 0) {
            const double gap_ms =
                std::chrono::duration<double, std::milli>(t0 - last_callback_end_).count();
            double gmax = gap_max_ms_.load(std::memory_order_relaxed);
            while (gap_ms > gmax
                   && !gap_max_ms_.compare_exchange_weak(gmax, gap_ms, std::memory_order_relaxed)) {}
        }

        float*       out      = static_cast<float*>(audio_data);
        const int    channels = stream->getChannelCount();
        const double sr       = static_cast<double>(stream->getSampleRate());

        // Clear the interleaved output first so stale data never reaches the
        // hardware, whatever the render below does.
        std::fill(out, out + static_cast<size_t>(num_frames) * channels, 0.f);

        int offset = 0;
        while (offset < num_frames) {
            const int chunk =
                std::min<int>(num_frames - offset, kMaxRenderChunkFrames);
            std::fill(planar_[0].begin(), planar_[0].begin() + chunk, 0.f);
            std::fill(planar_[1].begin(), planar_[1].begin() + chunk, 0.f);
            if (render_cb_) {
                render_cb_->render(channel_ptrs_, kOutputChannels, chunk, sr);
            }
            for (int frame = 0; frame < chunk; ++frame) {
                const size_t base =
                    static_cast<size_t>(offset + frame) * channels;
                out[base] = clamp_unit(planar_[0][frame]);
                if (channels > 1)
                    out[base + 1] = clamp_unit(planar_[1][frame]);
            }
            offset += chunk;
        }

        auto t1 = std::chrono::steady_clock::now();
        last_callback_end_ = t1;
        const double dur_ms = std::chrono::duration<double, std::milli>(t1 - t0).count();
        double wmax = work_max_ms_.load(std::memory_order_relaxed);
        while (dur_ms > wmax
               && !work_max_ms_.compare_exchange_weak(wmax, dur_ms, std::memory_order_relaxed)) {}

        callback_count_.fetch_add(1, std::memory_order_relaxed);
        const double prev = callback_duration_ms_.load(std::memory_order_relaxed);
        callback_duration_ms_.store(0.9 * prev + 0.1 * dur_ms, std::memory_order_relaxed);
        // Never log from this thread (see the JUCE adaptor's note).
        return oboe::DataCallbackResult::Continue;
    }

    // Fired (on an Oboe-internal thread) after AAudio tore the stream down
    // underneath us. On Android that is not an exotic failure: it is what
    // EVERY route change looks like — plugging a USB audio interface, pulling
    // headphones, a Bluetooth device going away. AAudio never migrates an open
    // stream to the new endpoint; the app is expected to open a fresh one.
    //
    // We do NOT reopen from here. Oboe permits it, but open/close would then
    // race the control thread's own open_device()/close_device() and we would
    // need a second lock on the hot path to make that safe. Instead the flag
    // below surfaces through fallback_active(), and the Rust device watchdog
    // (AudioController::device_watchdog_tick, ~2×/s) re-sends the configured
    // device as CmdRecoverOutputDevice — the same, already-proven recovery
    // path desktop uses after a suspend kills the endpoint. With a "system
    // default" selection (the Android norm) that reopen lands on whatever
    // AAudio now considers default, i.e. the interface just plugged in.
    void onErrorAfterClose(oboe::AudioStream* /*stream*/, oboe::Result error) override {
        // An atomic code, not a std::string: device_info() reads it from
        // another thread while this one writes.
        last_error_.store(error, std::memory_order_relaxed);
        error_flag_.store(true, std::memory_order_release);
    }

    double take_gap_max_ms()  { return gap_max_ms_.exchange(0.0, std::memory_order_relaxed); }
    double take_work_max_ms() { return work_max_ms_.exchange(0.0, std::memory_order_relaxed); }

    bool        has_error()  const { return error_flag_.load(std::memory_order_acquire); }
    std::string last_error() const {
        return std::string("oboe stream closed: ")
             + oboe::convertToText(last_error_.load(std::memory_order_relaxed));
    }

private:
    AudioRenderCallback* render_cb_;
    std::vector<float>   planar_[kOutputChannels];
    float*               channel_ptrs_[kOutputChannels] = {nullptr, nullptr};
    std::atomic<double>  callback_duration_ms_{0.0};
    std::atomic<int>     callback_count_{0};
    std::atomic<bool>    error_flag_{false};
    std::atomic<oboe::Result> last_error_{oboe::Result::OK};
    std::chrono::steady_clock::time_point last_callback_end_{};
    std::atomic<double>  gap_max_ms_{0.0};
    std::atomic<double>  work_max_ms_{0.0};
};

// ---------------------------------------------------------------------------
// Closed streams stay alive for a while before being freed.
//
// When AAudio disconnects us, Oboe handles it on a detached thread that calls
// into the stream and then into the adaptor. That thread keeps a shared_ptr to
// the AAudio stream only: when Oboe wraps it in a FilterAudioStream (rate or
// format conversion), nothing keeps the wrapper alive, and close_device()
// could free it while the thread was still inside it (SIGSEGV under
// FilterAudioStream::onErrorAfterClose, Google Play, Dec 2026). Oboe offers no
// way to join that thread, so the pair is parked well past the milliseconds it
// needs. A closed stream holds no device and very little memory.
// ---------------------------------------------------------------------------
struct RetiredStream {
    // Declared first so it is destroyed last: the stream points at it.
    std::shared_ptr<OboeCallbackAdaptor>  adaptor;
    std::shared_ptr<oboe::AudioStream>    stream;
    std::chrono::steady_clock::time_point retired_at;
};

void retire_stream(std::shared_ptr<oboe::AudioStream> stream,
                   std::shared_ptr<OboeCallbackAdaptor> adaptor) {
    constexpr auto kKeepAlive = std::chrono::seconds(30);
    // Leaked on purpose: it must outlive the manager and static destructors.
    static auto* mutex = new std::mutex();
    static auto* retired = new std::vector<RetiredStream>();

    const auto now = std::chrono::steady_clock::now();
    std::lock_guard<std::mutex> lock(*mutex);
    retired->erase(std::remove_if(retired->begin(), retired->end(),
                                  [&](const RetiredStream& entry) {
                                      return now - entry.retired_at > kKeepAlive;
                                  }),
                   retired->end());
    retired->push_back({std::move(adaptor), std::move(stream), now});
}

// ---------------------------------------------------------------------------
// AudioDeviceManager::Impl
// ---------------------------------------------------------------------------
struct AudioDeviceManager::Impl {
    std::shared_ptr<oboe::AudioStream>   stream;
    std::shared_ptr<OboeCallbackAdaptor> adaptor;

    int         sample_rate = 0;
    int         buffer_size = 0;
    int         output_latency_samples = 0;
    std::string last_error;
    // The device_id the currently-open stream was requested with (empty =
    // system default). Reported back through device_info() so the control
    // layer can tell which endpoint is actually live.
    std::string open_device_id;
    // "An output stream is supposed to be running." Set by open_device (even
    // when the open then fails), cleared by close_device. fallback_active()
    // needs it to tell "we deliberately have no output" (shut down) apart from
    // "we should have one and don't" (open failed, or AAudio disconnected us) —
    // only the latter is worth a watchdog retry. Atomic because the watchdog
    // polls it through device_info() from a different thread than the control
    // thread that opens and closes.
    std::atomic<bool> want_stream{false};
};

AudioDeviceManager::AudioDeviceManager() : impl_(std::make_unique<Impl>()) {}

AudioDeviceManager::~AudioDeviceManager() {
    close_device();
}

std::vector<DeviceDescriptor> AudioDeviceManager::list_devices(bool /*force_rescan*/) const {
    // The native backend only knows the AAudio *default* route. The concrete
    // hardware endpoints (speaker / wired / USB interface / Bluetooth) are
    // enumerated on the Rust side via AudioManager.getDevices() and appended to
    // this list (see engine_v2_list_devices + android_audio_devices.rs).
    //
    // This one entry is the "system default": an EMPTY id, matching the
    // desktop contract where an empty device_id means "let the OS pick the
    // current default endpoint". The Settings UI renders the empty-id option as
    // "System default", so this must not carry a concrete id or there would be
    // no default entry to fall back to.
    DeviceDescriptor descriptor;
    descriptor.id = "";
    descriptor.name = kDeviceName;
    descriptor.backend = kBackend;
    descriptor.output_channel_count = kOutputChannels;
    descriptor.output_channel_names = {"Out 1", "Out 2"};
    descriptor.supported_sample_rates = {44100, 48000};
    descriptor.supported_buffer_sizes = {128, 256, 512, 1024};
    return {descriptor};
}

Result<void> AudioDeviceManager::open_device(const DeviceOpenRequest& request,
                                             AudioRenderCallback* callback) {
    close_device();
    // After close_device(), which clears it. Armed BEFORE the open can fail so
    // a failed open is retried by the watchdog instead of leaving the app
    // silent — the endpoint a route change is switching to is routinely not
    // ready for the first attempt.
    impl_->want_stream.store(true, std::memory_order_relaxed);

    impl_->adaptor = std::make_shared<OboeCallbackAdaptor>(callback);

    oboe::AudioStreamBuilder builder;

    // Route to an explicit endpoint when the caller named one. The device_id
    // is the Android AudioDeviceInfo.getId() integer (see the Rust JNI
    // enumeration in android_audio_devices.rs) rendered as a string. Empty (or
    // unparseable) means "system default": leave the id kUnspecified so AAudio
    // picks the current default route (speaker / headset / BT), exactly as
    // before this feature existed. AAudio honours setDeviceId; if the device
    // is gone by open time, openStream() fails and the caller falls back to
    // default — the same path a disappeared desktop device takes.
    int32_t requested_device_id = oboe::kUnspecified;
    if (!request.device_id.empty()) {
        try {
            requested_device_id = std::stoi(request.device_id);
        } catch (const std::exception&) {
            requested_device_id = oboe::kUnspecified;
        }
    }

    // PowerSaving (the deep-buffer output) is the default, and it is not about
    // battery. It is the only mode that asks AudioFlinger for
    // AUDIO_OUTPUT_FLAG_DEEP_BUFFER — the output music players land on, and
    // the one OEMs hang their post-processing on. Measured on the Oppo A5
    // (CPH1931) with dumpsys media.audio_flinger:
    //   - PerformanceMode::None → primary/FastMixer thread, 0 effect chains
    //     (int16 instead of Float made no difference: same thread);
    //   - PowerSaving → deep-buffer thread, with ColorOS's Dolby "DAP FULL"
    //     on session 0 — the same path Audio Evolution plays through.
    // Without it LibreTracks sounded "thin and narrow" next to any other
    // player: the bass and stereo width the user hears are that Dolby stage.
    // The system's sound settings now apply to us like to everyone else (Dolby
    // off in Ajustes → off here too). Cost: ~+30 ms track latency (212 → 241
    // ms measured), still well under Audio Evolution's ~420 ms, and the big
    // HAL period (1920 frames) is kinder to busy low-end CPUs.
    //
    // The user opts into LowLatency (Settings → "Baja latencia") when they
    // want the raw, effect-free path — e.g. a USB interface into a desk.
    const oboe::PerformanceMode performance_mode = request.low_latency
        ? oboe::PerformanceMode::LowLatency
        : oboe::PerformanceMode::PowerSaving;

    builder.setDirection(oboe::Direction::Output)
        ->setDeviceId(requested_device_id)
        ->setPerformanceMode(performance_mode)
        // Capacity must be requested BEFORE opening: the default came out as
        // just 2 bursts (~40 ms) on the Oppo A5 test device, so the buffer
        // enlargement below was silently clamped and playback underran
        // whenever the CPU breathed. ~170 ms of capacity costs 64 KB.
        ->setBufferCapacityInFrames(8192)
        ->setSharingMode(oboe::SharingMode::Shared)
        ->setFormat(oboe::AudioFormat::Float)
        ->setFormatConversionAllowed(true)
        ->setChannelCount(kOutputChannels)
        ->setUsage(oboe::Usage::Media)
        ->setContentType(oboe::ContentType::Music)
        ->setDataCallback(impl_->adaptor)
        ->setErrorCallback(impl_->adaptor);

    // Honor an explicit sample-rate request (the engine re-parses the session
    // to the actual rate afterwards either way); otherwise take the device's
    // native rate, which avoids the OS resampler entirely.
    if (request.sample_rate > 0) {
        builder.setSampleRate(request.sample_rate);
        builder.setSampleRateConversionQuality(
            oboe::SampleRateConversionQuality::Medium);
    }

    const oboe::Result open_result = builder.openStream(impl_->stream);
    if (open_result != oboe::Result::OK) {
        impl_->adaptor.reset();
        impl_->last_error =
            std::string("oboe openStream failed: ") + oboe::convertToText(open_result);
        return Result<void>::err(impl_->last_error);
    }

    // Buffer target over the burst size. In the safe default (deep buffer)
    // mode, generous headroom kills the underruns that tight buffers invite on
    // busy low-end devices ("petardeo" reported on an Oppo A5 at burst*2). When
    // the user opts into low latency, tighten to burst*2 so the mode actually
    // lowers latency instead of being clamped back up — they've accepted the
    // underrun risk. Oboe clamps to the stream's capacity either way.
    const int burst = impl_->stream->getFramesPerBurst();
    if (burst > 0)
        impl_->stream->setBufferSizeInFrames(burst * (request.low_latency ? 2 : 4));

    impl_->sample_rate = impl_->stream->getSampleRate();
    impl_->buffer_size = burst > 0
        ? burst
        : impl_->stream->getBufferSizeInFrames();

    // Prefer the live latency measurement (AAudio timestamps); fall back to
    // the buffer length before the stream has run long enough to measure.
    const auto latency_ms = impl_->stream->calculateLatencyMillis();
    if (latency_ms) {
        impl_->output_latency_samples = static_cast<int>(
            latency_ms.value() * impl_->sample_rate / 1000.0);
    } else {
        impl_->output_latency_samples = impl_->stream->getBufferSizeInFrames();
    }

    const oboe::Result start_result = impl_->stream->requestStart();
    if (start_result != oboe::Result::OK) {
        impl_->last_error =
            std::string("oboe requestStart failed: ") + oboe::convertToText(start_result);
        impl_->stream->close();
        retire_stream(std::exchange(impl_->stream, nullptr),
                      std::exchange(impl_->adaptor, nullptr));
        return Result<void>::err(impl_->last_error);
    }

    // Remember which endpoint we opened so device_info() reports it (empty =
    // system default). Cleared in close_device().
    impl_->open_device_id = request.device_id;

    // Log both the requested id and the id AAudio actually bound: on an
    // explicit selection they should match, and a mismatch (e.g. the endpoint
    // vanished and AAudio fell back to default) is exactly what we want visible
    // when validating device switching without the hardware in hand.
    if (lt_env_flag_enabled("LIBRETRACKS_AUDIO_DIAG")) {
        lt_debug_log("[LT_AUDIO_DIAG] oboe stream open sr=%d burst=%d buffer=%d "
                 "capacity=%d latency_samples=%d api=%s requested_device_id=%d "
                 "actual_device_id=%d low_latency=%d mode=%s\n",
                 impl_->sample_rate, burst,
                 impl_->stream->getBufferSizeInFrames(),
                 impl_->stream->getBufferCapacityInFrames(),
                 impl_->output_latency_samples,
                 impl_->stream->getAudioApi() == oboe::AudioApi::AAudio
                     ? "AAudio" : "OpenSLES",
                 requested_device_id,
                 impl_->stream->getDeviceId(),
                 request.low_latency ? 1 : 0,
                     impl_->stream->getPerformanceMode() == oboe::PerformanceMode::LowLatency
                         ? "LowLatency" : "PowerSaving");
    }
    return Result<void>::ok();
}

Result<void> AudioDeviceManager::close_device() {
    if (impl_->stream) {
        impl_->stream->stop();
        impl_->stream->close();
        // Not freed here: Oboe's error thread may still be inside it.
        retire_stream(std::exchange(impl_->stream, nullptr),
                      std::exchange(impl_->adaptor, nullptr));
    }
    impl_->adaptor.reset();
    impl_->open_device_id.clear();
    impl_->want_stream.store(false, std::memory_order_relaxed);
    return Result<void>::ok();
}

// Restarts a stream paused by stop() (idle suspension). The result matters:
// a stream that sat paused for hours may have been disconnected underneath us
// (a route change, the audio server restarting) and AAudio does not always
// deliver onErrorAfterClose to a paused stream, so nothing else would notice.
// Reporting the failure lets the engine reopen the device instead of playing
// into a dead stream.
Result<void> AudioDeviceManager::start() {
    if (!impl_->stream)
        return Result<void>::ok();
    if (impl_->stream->getState() == oboe::StreamState::Disconnected
        || (impl_->adaptor && impl_->adaptor->has_error())) {
        impl_->last_error = "oboe stream disconnected while paused";
        return Result<void>::err(impl_->last_error);
    }
    const oboe::Result result = impl_->stream->requestStart();
    if (result != oboe::Result::OK) {
        impl_->last_error =
            std::string("oboe requestStart failed: ") + oboe::convertToText(result);
        return Result<void>::err(impl_->last_error);
    }
    return Result<void>::ok();
}

Result<void> AudioDeviceManager::stop() {
    if (impl_->stream)
        impl_->stream->requestPause();
    return Result<void>::ok();
}

int AudioDeviceManager::actual_sample_rate() const { return impl_->sample_rate; }
int AudioDeviceManager::actual_buffer_size() const { return impl_->buffer_size; }
int AudioDeviceManager::actual_output_latency_samples() const {
    return impl_->output_latency_samples;
}
std::string AudioDeviceManager::actual_device_name() const {
    return impl_->stream ? kDeviceName : std::string{};
}
std::string AudioDeviceManager::actual_backend() const { return kBackend; }

DeviceInfo AudioDeviceManager::device_info() const {
    DeviceInfo info;
    // Report the endpoint that's actually open (empty = system default), not a
    // constant — the control layer compares this against the saved selection.
    info.device_id   = impl_->stream ? impl_->open_device_id : std::string{};
    info.device_name = actual_device_name();
    info.backend     = kBackend;
    info.sample_rate = impl_->sample_rate;
    info.buffer_size = impl_->buffer_size;
    info.output_channel_count = kOutputChannels;
    info.output_channel_names = {"Out 1", "Out 2"};
    // Without this the host reads "unknown" and gives up on matching the device
    // to the session, so a 44.1 kHz set on a device AAudio opened at 48 kHz got
    // every source decoded, resampled and written to the PCM cache — 36 stems
    // of pointless work on the slowest storage we run on. AAudio resamples any
    // rate internally, and both of these are safe to request.
    info.supported_sample_rates = {44100, 48000};
    info.last_error  = impl_->last_error;
    if (impl_->adaptor && impl_->adaptor->has_error())
        info.last_error = impl_->adaptor->last_error();
    info.fallback_active = fallback_active();
    return info;
}

double AudioDeviceManager::take_callback_gap_max_ms() {
    return impl_->adaptor ? impl_->adaptor->take_gap_max_ms() : 0.0;
}

double AudioDeviceManager::take_callback_work_max_ms() {
    return impl_->adaptor ? impl_->adaptor->take_work_max_ms() : 0.0;
}

// "There is no live output stream right now." Unlike the JUCE backend this is
// not backed by a fallback clock pump — a disconnected AAudio stream simply
// stops calling us, so the transport pauses for the ~2 s the watchdog takes to
// reopen rather than running on silently. What matters is that it flips to
// true, because two things downstream key off it:
//   * the Rust watchdog retries CmdRecoverOutputDevice while it is true, and
//   * CmdSetOutputDevice's idempotency guard is bypassed while it is true,
//     so re-sending the very same device id (what recovery does) is not
//     swallowed as a no-op.
// Without it a USB interface plugged in mid-session left the app permanently
// silent: AAudio had closed the stream and nothing ever opened another.
bool AudioDeviceManager::fallback_active() const {
    if (!impl_->want_stream.load(std::memory_order_relaxed))
        return false;                       // shut down on purpose
    if (!impl_->stream)
        return true;                        // open failed — keep retrying
    return impl_->adaptor && impl_->adaptor->has_error();  // AAudio disconnected us
}

} // namespace lt

#endif // LT_ENGINE_USE_OBOE
