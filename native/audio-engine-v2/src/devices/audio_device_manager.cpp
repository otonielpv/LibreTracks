#include <lt_engine/core/problems.h>
#include <lt_engine/devices/audio_device_manager.h>
#include <lt_engine/core/realtime_thread.h>
#include <lt_engine/devices/device_channel_layout.h>
#include <lt_engine/devices/driver_call_guard.h>
#include <lt_engine/devices/external_channel_probe.h>

#if defined(LT_ENGINE_IOS_AUDIO_SESSION)
#include <lt_engine/devices/ios_audio_session.h>
#endif

#if LT_ENGINE_USE_JUCE

// JUCE headers — must come after lt_engine headers to avoid name collisions.
#include <juce_audio_devices/juce_audio_devices.h>
#include <juce_core/juce_core.h>

#include <lt_engine/debug/logging.h>

#include <nlohmann/json.hpp>

#include <algorithm>
#include <atomic>
#include <cctype>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <mutex>
#include <thread>
#include <unordered_map>
#include <vector>

#if defined(_WIN32)
#  define WIN32_LEAN_AND_MEAN
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#  include <avrt.h>  // MMCSS — AvSetMmThreadCharacteristics ("Pro Audio")
#endif

namespace lt {

// La promocion del hilo de audio vivia aqui, Windows-only y dentro del .cpp.
// El pool de render del paso 08 necesita lo mismo para sus trabajadores, asi que
// se movio a core/realtime_thread.{h,cpp} con implementaciones para las demas
// plataformas y con la regla de "igualar, no superar" que explica el hecho 1.1
// del diagnostico: en WASAPI JUCE ya mete este hilo en "Pro Audio" a prioridad
// NORMAL, asi que los trabajadores no deben pedir CRITICAL.

// ---------------------------------------------------------------------------
// JUCE callback adaptor — bridges AudioRenderCallback to juce::AudioIODeviceCallback
// ---------------------------------------------------------------------------
class JuceCallbackAdaptor : public juce::AudioIODeviceCallback {
public:
    explicit JuceCallbackAdaptor(AudioRenderCallback* cb) : render_cb_(cb) {}

    void audioDeviceIOCallbackWithContext(
        const float* const*  /*input_channels*/,
        int                  /*num_input_channels*/,
        float* const*         output_channels,
        int                   num_output_channels,
        int                   num_sample_frames,
        const juce::AudioIODeviceCallbackContext& ctx) override
    {
        // ── Realtime rules: no alloc, no lock, no I/O ──────────────────
#if defined(_WIN32)
        promote_audio_thread_to_pro_audio();  // once per audio thread
#endif
        auto t0 = std::chrono::steady_clock::now();

        // Gap between the END of the previous callback and the START of this
        // one. If this is large while the work below stays small, the OS is
        // descheduling / under-feeding the audio thread between callbacks
        // (scheduling or device-driver buffering) — NOT our render cost.
        if (last_callback_end_.time_since_epoch().count() != 0) {
            const double gap_ms =
                std::chrono::duration<double, std::milli>(t0 - last_callback_end_).count();
            double gmax = gap_max_ms_.load(std::memory_order_relaxed);
            while (gap_ms > gmax
                   && !gap_max_ms_.compare_exchange_weak(gmax, gap_ms, std::memory_order_relaxed)) {}
        }

        // Clear outputs first so stale data never reaches the hardware.
        for (int ch = 0; ch < num_output_channels; ++ch)
            std::fill(output_channels[ch], output_channels[ch] + num_sample_frames, 0.f);

        if (render_cb_) {
            if (ctx.hostTimeNs != nullptr)
                render_cb_->set_block_host_time_ns(*ctx.hostTimeNs);
            render_cb_->render(const_cast<float**>(output_channels),
                               num_output_channels,
                               num_sample_frames,
                               device_sample_rate_.load(std::memory_order_relaxed));
        }

        // Field-only signal-path probe. Store just one atomic peak; logging is
        // performed by the monitor thread, never from this realtime callback.
        if (diag_enabled_) {
            float peak = 0.0f;
            for (int ch = 0; ch < num_output_channels; ++ch)
                for (int frame = 0; frame < num_sample_frames; ++frame)
                    peak = std::max(peak, std::abs(output_channels[ch][frame]));
            output_peak_.store(peak, std::memory_order_relaxed);
        }

        auto t1 = std::chrono::steady_clock::now();
        last_callback_end_ = t1;
        double dur_ms = std::chrono::duration<double, std::milli>(t1 - t0).count();
        double wmax = work_max_ms_.load(std::memory_order_relaxed);
        while (dur_ms > wmax
               && !work_max_ms_.compare_exchange_weak(wmax, dur_ms, std::memory_order_relaxed)) {}

        callback_count_.fetch_add(1, std::memory_order_relaxed);
        // Simple exponential moving average for callback duration.
        double prev = callback_duration_ms_.load(std::memory_order_relaxed);
        callback_duration_ms_.store(0.9 * prev + 0.1 * dur_ms, std::memory_order_relaxed);
        // NOTE: never log from this thread — lt_debug_log does fopen/fwrite/
        // fflush/fclose under a global mutex, which is exactly the kind of
        // blocking I/O that stalls the audio callback. The gap/work maxima are
        // exposed via take_gap_max_ms()/take_work_max_ms() and logged from the
        // snapshot poll thread instead.
    }

    // Read-and-reset the worst inter-callback gap and worst in-callback work
    // time since the last call (diagnostics). Distinguishes "thread starved
    // between callbacks" (gap high) from "render blocked inside" (work high).
    double take_gap_max_ms()  { return gap_max_ms_.exchange(0.0, std::memory_order_relaxed); }
    double take_work_max_ms() { return work_max_ms_.exchange(0.0, std::memory_order_relaxed); }

    void audioDeviceAboutToStart(juce::AudioIODevice* device) override {
        device_sample_rate_.store(device->getCurrentSampleRate(), std::memory_order_relaxed);
        if (render_cb_) {
            const auto active = device->getActiveOutputChannels();
            std::vector<int> physical_channels;
            physical_channels.reserve(static_cast<std::size_t>(active.countNumberOfSetBits()));
            for (int channel = active.findNextSetBit(0); channel >= 0;
                 channel = active.findNextSetBit(channel + 1)) {
                physical_channels.push_back(channel);
            }
            render_cb_->set_active_output_channels(physical_channels);
        }
    }

    void audioDeviceStopped() override {}

    void audioDeviceError(const juce::String& error_message) override {
        last_error_         = error_message.toStdString();
        error_flag_.store(true, std::memory_order_relaxed);
    }

    // Diagnostics — read from any thread (relaxed load is fine for display).
    double      callback_duration_ms()  const { return callback_duration_ms_.load(std::memory_order_relaxed); }
    int         callback_count()        const { return callback_count_.load(std::memory_order_relaxed); }
    float       output_peak()           const { return output_peak_.load(std::memory_order_relaxed); }
    bool        has_error()             const { return error_flag_.load(std::memory_order_relaxed); }
    std::string last_error()            const { return last_error_; }

private:
    AudioRenderCallback*      render_cb_;
    std::atomic<double>       device_sample_rate_{48000.0};
    std::atomic<double>       callback_duration_ms_{0.0};
    std::atomic<int>          callback_count_{0};
    std::atomic<float>        output_peak_{0.0f};
    std::atomic<bool>         error_flag_{false};
    std::string               last_error_;
    std::chrono::steady_clock::time_point last_callback_end_{};
    std::atomic<double>       gap_max_ms_{0.0};
    std::atomic<double>       work_max_ms_{0.0};
    const bool                diag_enabled_ = lt_env_flag_enabled("LIBRETRACKS_AUDIO_DIAG");
    std::chrono::steady_clock::time_point last_diag_log_{};
};

// ---------------------------------------------------------------------------
// AudioDeviceManager::Impl
// ---------------------------------------------------------------------------
struct AudioDeviceManager::Impl {
    juce::AudioDeviceManager     juce_manager;
    std::unique_ptr<JuceCallbackAdaptor> adaptor;
    AudioRenderCallback*         user_callback = nullptr;
    bool                         initialized = false;

    // Last successfully opened device info.
    std::string  device_name;
    std::string  backend;
    int          sample_rate = 0;
    int          buffer_size = 0;
    int          output_latency_samples = 0;
    int          output_channel_count = 2;
    std::vector<std::string> output_channel_names;
    // Sample rates the OPEN device advertises. Captured in open_device from the
    // already-created juce::AudioIODevice, so it costs nothing: probing this in
    // list_devices would mean a createDevice per device (~2.5s each on some ASIO
    // drivers) and would resurrect the startup freeze fixed in 812d795.
    std::vector<int> supported_sample_rates;
    std::string  last_error;

    // Channel-layout cache for probed backends (ASIO/JACK/CoreAudio).
    // Key: device id "backend::name". Probing these via createDevice can
    // take seconds per device on some ASIO drivers, so we cache the result
    // for the lifetime of the AudioDeviceManager.
    struct CachedLayout {
        int count = 0;
        std::vector<std::string> names;
        // The driver threw or faulted while probing. Cached so it is not
        // loaded again until a forced rescan clears the cache.
        bool probe_failed = false;
    };
    mutable std::mutex                                    cache_mtx;
    mutable std::unordered_map<std::string, CachedLayout> channel_layout_cache;

    // --- Device-loss resilience (fallback pump + stall monitor) ------------
    // stream_mtx serializes every open/close/teardown of the JUCE stream and
    // of the pump, across the command thread (open_device / close_device /
    // list_devices) and the monitor thread. The monitor only try_locks: a
    // busy mutex means an open or rescan is in flight, where a callback
    // pause is expected and must not be mistaken for a dead device.
    mutable std::mutex         stream_mtx;
    std::atomic<bool>          fallback_active{false};
    // Bumped on every successful open so the monitor re-baselines its stall
    // timer instead of comparing counts across two different adaptors.
    std::atomic<std::uint64_t> open_generation{0};
    std::chrono::steady_clock::time_point last_open_time{};

    std::thread                pump_thread;
    std::atomic<bool>          pump_run{false};

    std::thread                monitor_thread;
    std::atomic<bool>          monitor_stop{false};

    void close_stream_locked();
    void start_pump_locked();
    void stop_pump_locked();
    void ensure_monitor_started_locked();
    void monitor_main();
};

// Tear down the JUCE stream (if any). Never touches the pump: open_device
// keeps the pump running through a reopen attempt so the engine clock stays
// smooth while the hardware is being negotiated.
void AudioDeviceManager::Impl::close_stream_locked() {
    if (adaptor) {
        juce_manager.removeAudioCallback(adaptor.get());
        adaptor.reset();
    }
    juce_manager.closeAudioDevice();
    // user_callback is deliberately kept: the monitor's takeover and
    // open_device's teardown-before-reopen both still need it (for the pump
    // and the fresh adaptor respectively). Only close_device() clears it.
}

// Start the internal fallback pump: a plain thread that drives the same
// render callback at the last-known sample rate / block size and discards
// the audio. This is what keeps the transport clock (advanced inside
// Mixer::render) running when there is no working hardware stream — the
// Ableton "No Device" behaviour. Renders for real (Bungee voices, caches,
// metronome state all keep advancing), so swapping the hardware back in is
// position-continuous.
void AudioDeviceManager::Impl::start_pump_locked() {
    if (pump_run.load(std::memory_order_relaxed) || user_callback == nullptr)
        return;
    if (pump_thread.joinable())
        pump_thread.join();
    const int sr = sample_rate > 0 ? sample_rate : 48000;
    const int bs = buffer_size > 0 ? buffer_size : 512;
    const int ch = std::clamp(output_channel_count, 2, 64);
    AudioRenderCallback* cb = user_callback;
    pump_run.store(true, std::memory_order_relaxed);
    fallback_active.store(true, std::memory_order_relaxed);
    fprintf(stderr,
            "[LT_AUDIO] fallback clock started (sr=%d bs=%d ch=%d) — transport "
            "keeps running silently while the output device is retried\n",
            sr, bs, ch);
    pump_thread = std::thread([this, cb, sr, bs, ch] {
        std::vector<std::vector<float>> buffers(
            static_cast<std::size_t>(ch), std::vector<float>(static_cast<std::size_t>(bs), 0.f));
        std::vector<float*> channels(static_cast<std::size_t>(ch));
        for (int i = 0; i < ch; ++i)
            channels[static_cast<std::size_t>(i)] = buffers[static_cast<std::size_t>(i)].data();
        const auto block = std::chrono::nanoseconds(
            1'000'000'000LL * static_cast<std::int64_t>(bs) / sr);
        auto next = std::chrono::steady_clock::now() + block;
        while (pump_run.load(std::memory_order_relaxed)) {
            for (auto& b : buffers)
                std::fill(b.begin(), b.end(), 0.f);
            cb->render(channels.data(), ch, bs, static_cast<double>(sr));
            std::this_thread::sleep_until(next);
            next += block;
            // Fell behind (system suspend, debugger, load spike): resync to
            // now instead of bursting blocks to catch up — wall alignment is
            // meaningless for a silent clock and a burst would race the
            // transport ahead audibly once the device returns.
            const auto now = std::chrono::steady_clock::now();
            if (next < now)
                next = now + block;
        }
    });
}

void AudioDeviceManager::Impl::stop_pump_locked() {
    pump_run.store(false, std::memory_order_relaxed);
    if (pump_thread.joinable())
        pump_thread.join();
    fallback_active.store(false, std::memory_order_relaxed);
}

void AudioDeviceManager::Impl::ensure_monitor_started_locked() {
    if (monitor_thread.joinable())
        return;
    monitor_thread = std::thread([this] { monitor_main(); });
}

// Stall monitor. A JUCE stream that is open keeps delivering callbacks
// forever (the mixer renders silence while stopped), so "callback count
// frozen" is a reliable death signal — the classic post-suspend /
// endpoint-powered-down state where pressing Play does nothing because the
// transport clock is advanced from the (now dead) audio callback. On death:
// tear the zombie stream down and hand the render callback to the pump; the
// control layer sees fallback_active() and retries open_device().
void AudioDeviceManager::Impl::monitor_main() {
    constexpr int kMonitorPeriodMs  = 500;
    constexpr int kStallThresholdMs = 1500;
    constexpr int kFreshOpenGraceMs = 3000;
    std::uint64_t last_gen   = 0;
    int           last_count = -1;
    int           diagnostic_ticks = 0;
    auto          last_change = std::chrono::steady_clock::now();
    const auto ms_between = [](auto a, auto b) {
        return std::chrono::duration<double, std::milli>(b - a).count();
    };
#if defined(LT_ENGINE_IOS_AUDIO_SESSION)
    // Seeded from the current value, not from zero: whatever happened before
    // the monitor started is already reflected in the device that is open.
    unsigned last_route_generation = ios_audio_route_generation();
#endif
    while (!monitor_stop.load(std::memory_order_relaxed)) {
        std::this_thread::sleep_for(std::chrono::milliseconds(kMonitorPeriodMs));
        if (monitor_stop.load(std::memory_order_relaxed))
            break;
        std::unique_lock<std::mutex> lk(stream_mtx, std::try_to_lock);
        if (!lk.owns_lock()) {
            // An open/rescan holds the stream — callbacks may pause legally.
            last_count = -1;
            continue;
        }
        if (pump_run.load(std::memory_order_relaxed) || !adaptor) {
            last_count = -1;
#if defined(LT_ENGINE_IOS_AUDIO_SESSION)
            // Already on the fallback clock: the control layer is reopening
            // anyway, and it will pick up whatever route is current. Absorbing
            // the event here keeps that recovery from being followed by a
            // second, pointless tear-down.
            last_route_generation = ios_audio_route_generation();
#endif
            continue;
        }
        const auto now = std::chrono::steady_clock::now();
#if defined(LT_ENGINE_IOS_AUDIO_SESSION)
        // iOS moved the hardware under us, or a call just ended. Neither shows
        // up as a stall — on a plug-in the callbacks never even pause — but the
        // open device no longer describes the route, most visibly in its
        // channel count. Hand it to the same path a dead device takes: tear the
        // stream down, let the pump carry the engine clock, and the control
        // layer reopens within its retry tick against the route that is
        // actually there now.
        const unsigned route_generation = ios_audio_route_generation();
        if (route_generation != last_route_generation) {
            last_route_generation = route_generation;
            lt_debug_log(
                "[LT_IOS_AUDIO] route/interruption event — reopening \"%s\"\n",
                device_name.c_str());
            last_error = "iOS audio route changed";
            close_stream_locked();
            start_pump_locked();
            last_count = -1;
            continue;
        }
#endif
        const std::uint64_t gen = open_generation.load(std::memory_order_relaxed);
        const int  count     = adaptor->callback_count();
        const bool dev_error = adaptor->has_error();
        if (++diagnostic_ticks >= 4) {
            diagnostic_ticks = 0;
            if (lt_env_flag_enabled("LIBRETRACKS_AUDIO_DIAG")) {
                lt_debug_log(
                    "[LT_IOS_AUDIO] hardware_callback device=\"%s\" backend=\"%s\" "
                    "callbacks=%d final_peak=%.6f sr=%d buffer=%d channels=%d\n",
                    device_name.c_str(), backend.c_str(), count,
                    static_cast<double>(adaptor->output_peak()), sample_rate,
                    buffer_size, output_channel_count);
            }
        }
        if (gen != last_gen || last_count < 0) {
            last_gen = gen;
            last_count = count;
            last_change = now;
            if (!dev_error) continue;
        } else if (count != last_count) {
            last_count = count;
            last_change = now;
            if (!dev_error) continue;
        }
        const double stalled_ms    = ms_between(last_change, now);
        const double since_open_ms = ms_between(last_open_time, now);
        if (!dev_error
            && (stalled_ms < kStallThresholdMs || since_open_ms < kFreshOpenGraceMs))
            continue;
        const std::string reason = dev_error
            ? adaptor->last_error()
            : std::string("output device stopped delivering audio callbacks "
                          "(system suspend or endpoint power-down?)");
        fprintf(stderr,
                "[LT_AUDIO] output device \"%s\" declared dead (%s; callbacks "
                "frozen %.0f ms) — switching to the internal fallback clock\n",
                device_name.c_str(), reason.c_str(), stalled_ms);
        report_problem("audio device lost, the transport runs in silence: " + reason);
        last_error = reason;
        close_stream_locked();
        start_pump_locked();
        last_count = -1;
    }
}

namespace {

constexpr const char* kDeviceIdSeparator = "::";
constexpr int kDefaultLowLatencyBufferSize = 512;

std::string make_device_id(const std::string& backend, const std::string& name) {
    return backend + kDeviceIdSeparator + name;
}

std::pair<std::string, std::string> split_device_id(const std::string& id) {
    auto pos = id.find(kDeviceIdSeparator);
    if (pos == std::string::npos)
        return { {}, id };
    return { id.substr(0, pos), id.substr(pos + 2) };
}

using device_layout::backend_needs_channel_probe;
using device_layout::lower_copy;

// Gated debug log: only emits when LIBRETRACKS_AUDIO_DEBUG is enabled in the
// environment. Keeps the device-enumeration / open timings available for
// support without polluting normal runs (or release logs).
bool device_debug_enabled() {
    static const bool on = lt_env_flag_enabled("LIBRETRACKS_AUDIO_DEBUG");
    return on;
}

template <typename... Args>
void device_debug_log(const char* fmt, Args&&... args) {
    if (!device_debug_enabled()) return;
    lt_debug_log(fmt, std::forward<Args>(args)...);
}

int preferred_type_score(const std::string& backend) {
    const auto name = lower_copy(backend);
    if (name.find("wasapi") != std::string::npos ||
        name.find("windows audio") != std::string::npos)
        return 0;
    if (name.find("coreaudio") != std::string::npos ||
        name.find("core audio") != std::string::npos)
        return 0;
    if (name.find("jack") != std::string::npos)
        return 1;
    if (name.find("alsa") != std::string::npos)
        return 2;
    if (name.find("asio") != std::string::npos)
        return 3;
    if (name.find("directsound") != std::string::npos)
        return 50;
    if (name.find("mme") != std::string::npos)
        return 60;
    return 20;
}

// True for backends whose reported sample rate cannot be trusted to match
// what the hardware actually runs at. The Windows DirectSound "primary sound
// driver" is the offender: it is a virtual endpoint routed through the OS
// shared mixer (KMixer), so when we ask for e.g. 48000 JUCE opens the primary
// buffer at 48000 and dutifully reports 48000 from getCurrentSampleRate(),
// while Windows silently resamples to the mixer rate (often 44100) underneath.
// Because the reported rate never changes, the engine's "did the SR change?"
// check fails to fire resample_sources_for_new_sample_rate(), and playback
// drifts ~9% slow/fast. WASAPI/ASIO/CoreAudio report honest rates.
bool backend_lies_about_sample_rate(const std::string& backend) {
    const auto name = lower_copy(backend);
    return name.find("directsound") != std::string::npos ||
           name.find("mme") != std::string::npos;
}

void select_preferred_default_device_type(juce::AudioDeviceManager& manager) {
    juce::AudioIODeviceType* best_type = nullptr;
    int best_score = std::numeric_limits<int>::max();
    for (auto* type : manager.getAvailableDeviceTypes()) {
        if (!type) continue;
        type->scanForDevices();
        if (type->getDeviceNames(false).isEmpty()) continue;
        const int score = preferred_type_score(type->getTypeName().toStdString());
        if (score < best_score) {
            best_type = type;
            best_score = score;
        }
    }
    if (best_type)
        manager.setCurrentAudioDeviceType(best_type->getTypeName(), true);
}

template <typename ImplT>
Result<void> ensure_initialized(ImplT& impl) {
    if (impl.initialized)
        return Result<void>::ok();

    // `initialise(in, out, savedState, selectDefaultDeviceOnFailure)`.
    // We pass `selectDefaultDeviceOnFailure = false` so JUCE only
    // enumerates the available backends without trying to open a
    // device. Opening happens later via open_device(), where we can
    // gracefully fall back when the saved device is gone.
    //
    // Previously this flag was `true`, which made initialise() try to
    // open the system default audio device immediately. On Windows
    // hosts where the default device had been unplugged (typical
    // headphone swap between sessions) JUCE would return
    // "Couldn't open the output device!" and refuse to mark itself as
    // initialised — and from that point list_devices() returned an
    // empty list, the settings dropdown only showed "System default",
    // and every subsequent device operation failed with the same
    // stale error.
    juce::String err = impl.juce_manager.initialise(0, 64, nullptr, false);
    if (err.isNotEmpty()) {
        // Even with selectDefaultDeviceOnFailure=false JUCE may still
        // report a soft error (e.g. driver enumeration warning). It's
        // recoverable for our purposes — backend types and device
        // names are still queryable. Stash the message so it shows up
        // under LIBRETRACKS_AUDIO_DEBUG without flooding normal runs.
        device_debug_log(
            "[LT_AUDIO_DEBUG] juce_manager.initialise soft-warned '%s' but continuing\n",
            err.toRawUTF8());
        impl.last_error = err.toStdString();
    }

    impl.initialized = true;
    return Result<void>::ok();
}

} // namespace

// ---------------------------------------------------------------------------
AudioDeviceManager::AudioDeviceManager() : impl_(std::make_unique<Impl>()) {
    // juce_manager initialises lazily on first device query/open.
}

AudioDeviceManager::~AudioDeviceManager() {
    impl_->monitor_stop.store(true, std::memory_order_relaxed);
    if (impl_->monitor_thread.joinable())
        impl_->monitor_thread.join();
    close_device();
}

std::vector<DeviceDescriptor> AudioDeviceManager::list_devices(bool force_rescan) const {
    using clk = std::chrono::steady_clock;
    const auto t_start = clk::now();
    // Hold the stream mutex for the whole scan: a forced rescan tears the live
    // stream down for seconds, and the stall monitor must see the mutex busy
    // (and skip its tick) instead of declaring the paused stream dead.
    std::lock_guard<std::mutex> stream_lk(impl_->stream_mtx);
    std::vector<DeviceDescriptor> result;

    auto init = ensure_initialized(*impl_);
    if (init.is_err()) {
        // Print unconditionally — when this fails the user sees an empty
        // device list with no explanation, which has been the source of
        // several confusing bug reports. The cause is almost always JUCE
        // failing to initialise on a Windows host whose default audio
        // device was unplugged/changed between sessions.
        fprintf(stderr,
                "[LT_AUDIO] list_devices ensure_initialized FAILED: %s\n",
                impl_->last_error.c_str());
        report_problem("audio devices could not be listed: " + impl_->last_error);
        return result;
    }

    auto& mgr = impl_->juce_manager;

    // A forced rescan (Settings "Refresh audio devices") must re-enumerate the
    // ACTIVE backend too, so freshly (un)plugged devices on the same driver
    // appear. Two things stand in the way of the fast path and get handled up
    // front here:
    //   1. The channel-layout cache is keyed by device id and never expires, so
    //      a changed driver layout would keep serving the stale count. Clear it.
    //   2. scanForDevices() on the backend that owns the live stream tears that
    //      stream down on Windows. We snapshot the current device setup now and
    //      re-apply it after the scan loop to reopen exactly what was playing —
    //      hence the brief, expected dropout while playing.
    juce::AudioDeviceManager::AudioDeviceSetup saved_setup;
    bool restore_active_device = false;
    if (force_rescan) {
        {
            std::lock_guard<std::mutex> lk(impl_->cache_mtx);
            impl_->channel_layout_cache.clear();
        }
        if (mgr.getCurrentAudioDevice() != nullptr) {
            saved_setup = mgr.getAudioDeviceSetup();
            restore_active_device = true;
            device_debug_log(
                "[LT_AUDIO_DEBUG] list_devices(force): will reopen active device "
                "\"%s\" after rescan\n",
                saved_setup.outputDeviceName.toRawUTF8());
            // An ASIO scan only reads the registry: it neither closes the
            // driver nor makes the reopen below do anything (JUCE skips a
            // setup equal to the live one). So a changed layout was never
            // picked up, and the channel probe ran while we still held the
            // hardware, which a driver like ASIO4ALL can report as missing
            // outputs. Close it first; the restore below reopens it.
            const auto type_name = lower_copy(
                mgr.getCurrentAudioDevice()->getTypeName().toStdString());
            if (type_name == "asio")
                mgr.closeAudioDevice();
        }
    }
    // getAvailableDeviceTypes() returns a const OwnedArray& — must be
    // bound by reference because OwnedArray is non-copyable. Capturing
    // by `auto` produces a copy attempt and a hard compile error.
    const auto& backend_types = mgr.getAvailableDeviceTypes();
    // Empty backend list is the clear failure signal — log it always.
    // Populated lists go through the LT_AUDIO_DEBUG channel so production
    // runs aren't flooded with per-backend timings.
    if (backend_types.size() == 0) {
        fprintf(stderr,
                "[LT_AUDIO] list_devices: 0 backend type(s) available — "
                "JUCE failed to enumerate audio backends\n");
        report_problem("audio devices could not be listed: no audio backends");
    }
    // If a device is currently open, find which backend owns it. Re-running
    // scanForDevices() on the backend that holds the live stream tears the
    // stream down on Windows: DirectSound's scan re-enumerates the primary
    // endpoint and leaves the open device in a dead state that only a fresh
    // open_device() (i.e. the user "changing device") can revive. Symptom:
    // opening Settings/Remote stops playback and it won't restart. On the fast
    // path we therefore NOT scan the active backend; its device list is already
    // known from the open, and getDeviceNames() below returns it without a
    // rescan. A forced rescan DOES scan it (and reopens the device afterwards,
    // see `restore_active_device` below) precisely to pick up hot (un)plugs.
    juce::AudioIODevice* open_dev = mgr.getCurrentAudioDevice();
    const std::string active_backend =
        open_dev ? open_dev->getTypeName().toStdString() : std::string{};
    for (auto* type : backend_types) {
        const juce::String backend_name = type->getTypeName();
        const auto t_scan = clk::now();
        const bool is_active_backend =
            !active_backend.empty() &&
            backend_name.toStdString() == active_backend;
        if (is_active_backend && !force_rescan) {
            device_debug_log(
                "[LT_AUDIO_DEBUG] list_devices: skipping scanForDevices on active "
                "backend \"%s\" to avoid disrupting the live stream\n",
                active_backend.c_str());
        } else {
            type->scanForDevices();
        }
        const double scan_ms = std::chrono::duration<double, std::milli>(clk::now() - t_scan).count();
        auto names = type->getDeviceNames(false); // false = output devices
        const auto backend = backend_name.toStdString();
        const bool probe_channels = backend_needs_channel_probe(backend);
        // Unconditional, like the summary at the end: when a user reports
        // "only System Default shows up", these lines say which backend came
        // back empty. A handful of lines per Settings open.
        lt_debug_log("[LT_AUDIO] list_devices backend=%s scan_ms=%.1f device_count=%d probe=%d\n",
                     backend.c_str(), scan_ms, static_cast<int>(names.size()),
                     probe_channels ? 1 : 0);

        for (const auto& name : names) {
            auto device_name = name.toStdString();
            DeviceDescriptor d;
            d.id      = make_device_id(backend, device_name);
            d.name    = device_name;
            d.backend = backend;

            if (probe_channels) {
                // ASIO / JACK / CoreAudio: ask the driver for the real
                // channel layout. createDevice may take several seconds
                // on some ASIO drivers because it touches the hardware,
                // so we cache the result for the lifetime of this manager.
                Impl::CachedLayout layout;
                bool cache_hit = false;
                {
                    std::lock_guard<std::mutex> lk(impl_->cache_mtx);
                    auto it = impl_->channel_layout_cache.find(d.id);
                    if (it != impl_->channel_layout_cache.end()) {
                        layout = it->second;
                        cache_hit = true;
                    }
                }
                if (!cache_hit) {
                    const auto t_probe = clk::now();
                    // createDevice loads the third-party driver into our
                    // process (see driver_call_guard.h for why it is fenced).
                    // Written before the call so that, if a driver still takes
                    // the process down, the last line names the culprit.
                    lt_debug_log("[LT_AUDIO] probe_device start backend=%s name=\"%s\"\n",
                                 backend.c_str(), device_name.c_str());
                    // The host may run the createDevice in a child process
                    // (see external_channel_probe.h): a driver that ends the
                    // process then only ends the child.
                    auto external = run_external_channel_probe(backend, device_name);
                    const char* where = "external";
                    if (external.status == ExternalProbeResult::Status::NotHandled) {
                        where = "in-process";
                        std::vector<std::string> probed_names;
                        const auto probe = call_driver_guarded([&] {
                            std::unique_ptr<juce::AudioIODevice> device(type->createDevice(name, {}));
                            if (device == nullptr) return;
                            for (const auto& cn : device->getOutputChannelNames())
                                probed_names.push_back(cn.toStdString());
                        });
                        if (probe.ok) {
                            external.status = ExternalProbeResult::Status::Ok;
                            external.channel_names = std::move(probed_names);
                        } else {
                            external.status = ExternalProbeResult::Status::Failed;
                            external.error = probe.error;
                        }
                    }
                    if (external.status == ExternalProbeResult::Status::Ok) {
                        layout.names = std::move(external.channel_names);
                        layout.count = static_cast<int>(layout.names.size());
                    } else {
                        layout.probe_failed = true;
                        // Unconditional: this is the line support needs when a
                        // user's interface is missing from the list.
                        lt_debug_log("[LT_AUDIO] probe_device FAILED (%s) backend=%s name=\"%s\": %s "
                                     "- device hidden from the list\n",
                                     where, backend.c_str(), device_name.c_str(),
                                     external.error.c_str());
                    }
                    const double probe_ms = std::chrono::duration<double, std::milli>(clk::now() - t_probe).count();
                    // Unconditional: runs once per driver (the result is
                    // cached) and is the only trace of which drivers we load.
                    lt_debug_log("[LT_AUDIO] probe_device (%s) backend=%s name=\"%s\" probe_ms=%.1f channels=%d\n",
                                 where, backend.c_str(), device_name.c_str(), probe_ms, layout.count);
                    std::lock_guard<std::mutex> lk(impl_->cache_mtx);
                    impl_->channel_layout_cache[d.id] = layout;
                }
                // A driver that blew up while probing would do the same on
                // open, so it is not offered. The saved-device check at engine
                // startup then falls back to the default device instead of
                // reopening it.
                if (layout.probe_failed)
                    continue;
                d.output_channel_count = layout.count;
                d.output_channel_names = std::move(layout.names);
            }
            if (d.output_channel_count <= 0) {
                // WASAPI / DirectSound / MME report stereo via this code path
                // without paying the createDevice cost. The exact channel count
                // is recomputed from getOutputChannelNames() on open_device().
                auto resolved = device_layout::resolve_layout(
                    d.output_channel_count, std::move(d.output_channel_names));
                d.output_channel_count = resolved.count;
                d.output_channel_names = std::move(resolved.names);
            }
            // Only the open device can report its rates for free (open_device
            // captured them from the live juce::AudioIODevice). Probing the
            // others would need a createDevice each — seconds per ASIO driver,
            // the startup freeze fixed in 812d795. Everyone else stays empty =
            // "unknown".
            if (device_name == impl_->device_name && backend == impl_->backend)
                d.supported_sample_rates = impl_->supported_sample_rates;
            result.push_back(std::move(d));
        }
    }
    // Reopen the device the forced rescan just tore down. Re-applying the
    // snapshotted setup revives the exact stream (same device, SR, buffer and
    // channel mask) without us having to reconstruct a DeviceOpenRequest. JUCE
    // reuses the still-installed callback adaptor, so audio resumes on its own.
    if (restore_active_device) {
        const auto t_reopen = clk::now();
        const juce::String reopen_err =
            mgr.setAudioDeviceSetup(saved_setup, /*treatAsChosenDevice=*/true);
        const double reopen_ms =
            std::chrono::duration<double, std::milli>(clk::now() - t_reopen).count();
        if (reopen_err.isNotEmpty()) {
            // Non-fatal: the list is still valid to return. Surface it so a
            // rescan that dropped audio without recovering is diagnosable.
            fprintf(stderr,
                    "[LT_AUDIO] list_devices(force): failed to reopen active "
                    "device \"%s\": %s\n",
                    saved_setup.outputDeviceName.toRawUTF8(),
                    reopen_err.toRawUTF8());
            report_problem("audio device could not be opened: after a rescan: "
                           + reopen_err.toStdString());
        } else {
            // The driver may have come back with another layout.
            if (auto* dev = mgr.getCurrentAudioDevice()) {
                const auto channel_names = dev->getOutputChannelNames();
                if (!channel_names.isEmpty()) {
                    impl_->output_channel_names.clear();
                    for (const auto& name : channel_names)
                        impl_->output_channel_names.push_back(name.toStdString());
                    impl_->output_channel_count = channel_names.size();
                }
            }
            device_debug_log(
                "[LT_AUDIO_DEBUG] list_devices(force): reopened active device "
                "\"%s\" reopen_ms=%.1f\n",
                saved_setup.outputDeviceName.toRawUTF8(), reopen_ms);
        }
    }

#if defined(LT_ENGINE_IOS_AUDIO_SESSION)
    // JUCE exposes the single system-openable iOS device. Replace its generic
    // label/channel metadata with AVAudioSession's active physical route so a
    // connected USB interface, headset, Bluetooth or AirPlay target appears by
    // its real name. Keep JUCE's id: iOS does not permit opening these outputs
    // independently like desktop CoreAudio devices.
    if (!result.empty()) {
        const auto route = current_ios_output_route();
        result.front().name = route.display_name;
        if (!route.channel_names.empty()) {
            result.front().output_channel_count =
                static_cast<int>(route.channel_names.size());
            result.front().output_channel_names = route.channel_names;
        }
        result.resize(1);
    }
#endif

    const double total_ms = std::chrono::duration<double, std::milli>(clk::now() - t_start).count();
    lt_debug_log("[LT_AUDIO] list_devices total_ms=%.1f total_devices=%d force=%d\n",
                 total_ms, static_cast<int>(result.size()), force_rescan ? 1 : 0);
    return result;
}

Result<void> AudioDeviceManager::open_device(const DeviceOpenRequest& request,
                                               AudioRenderCallback* callback) {
    using clk = std::chrono::steady_clock;
    const auto t_open = clk::now();
    device_debug_log("[LT_AUDIO_DEBUG] open_device begin device_id=\"%s\" sr=%d bs=%d active_channels=%zu\n",
                 request.device_id.c_str(), request.sample_rate, request.buffer_size,
                 request.active_output_channels.size());
    std::lock_guard<std::mutex> stream_lk(impl_->stream_mtx);
    // Tear down only the hardware stream. If the fallback pump is running
    // (previous device died / never opened) it keeps driving the engine clock
    // through this whole attempt, so the transport never hiccups while a slow
    // driver negotiates; it is stopped just before the new stream goes live.
    impl_->close_stream_locked();
    impl_->user_callback = callback;

    // On any failure: never leave the engine clockless. The pump takes over
    // the render callback so the transport keeps running (silently) and the
    // control layer can keep retrying via fallback_active().
    auto fail = [&](Result<void> r) {
        impl_->start_pump_locked();
        return r;
    };

#if defined(LT_ENGINE_IOS_AUDIO_SESSION)
    // JUCE owns the CoreAudio device callback, while the host application owns
    // the iOS audio-session policy. Activate it before JUCE enumerates/opens the
    // system route; otherwise iOS may leave the app in an ambient, silent, or
    // high-latency category inherited from the WebView host.
    std::string audio_session_error;
    if (!configure_ios_playback_session(&audio_session_error)) {
        return fail(Result<void>::err(
            "Could not activate the iOS audio session: " + audio_session_error));
    }
#endif

    auto init = ensure_initialized(*impl_);
    if (init.is_err())
        return fail(init);

    impl_->adaptor = std::make_unique<JuceCallbackAdaptor>(callback);

#if defined(LT_ENGINE_IOS_AUDIO_SESSION)
    // iOS exposes one system-managed route rather than independently openable
    // desktop-style devices. Asking setAudioDeviceSetup for a persisted device
    // name/channel mask makes JUCE reject perfectly valid route changes (built-
    // in speaker <-> headphones/USB). AVAudioSession above owns the policy;
    // let JUCE open the current system route with its native channel layout.
    //
    // The width is whatever the session just negotiated, NOT a hard-coded 2: a
    // USB interface with four or eight outputs used to come up stereo, so its
    // remaining outputs could not be reached at all — no separate click send,
    // which is the point of a playback rig. `audioDeviceAboutToStart` reads the
    // active channels back from the device and hands them to the render
    // callback, so the routing follows on its own.
    const int ios_output_channels = current_ios_output_channel_count();
    const auto t_setup = clk::now();
    juce::String err =
        impl_->juce_manager.initialiseWithDefaultDevices(0, ios_output_channels);
    const double setup_ms =
        std::chrono::duration<double, std::milli>(clk::now() - t_setup).count();
    device_debug_log(
        "[LT_AUDIO_DEBUG] open_device iOS default route channels=%d "
        "initialise_ms=%.1f err=\"%s\"\n",
        ios_output_channels, setup_ms, err.isEmpty() ? "" : err.toRawUTF8());
    if (err.isNotEmpty()) {
        impl_->last_error = err.toStdString();
        return fail(Result<void>::err(impl_->last_error));
    }
#else
    if (!request.device_id.empty()) {
        auto [backend, device_name] = split_device_id(request.device_id);
        if (!backend.empty()) {
            // setCurrentAudioDeviceType(name, treatAsChosenDevice=false):
            // we pass `false` so JUCE only switches the backend without
            // also trying to open a device. The actual open happens
            // below through setAudioDeviceSetup with the explicit
            // outputDeviceName we want. Passing `true` here used to make
            // JUCE pick whatever device its internal heuristic decided
            // (often the previous backend's stale "primary" alias),
            // producing nonsensical errors like
            // "Error opening Controlador primario de sonido" when the
            // caller actually asked for Razer Kraken.
            impl_->juce_manager.setCurrentAudioDeviceType(juce::String(backend), false);
        }
    } else {
        select_preferred_default_device_type(impl_->juce_manager);
    }

    auto setup = impl_->juce_manager.getAudioDeviceSetup();
    if (!request.device_id.empty()) {
        auto [_backend, device_name] = split_device_id(request.device_id);
        setup.outputDeviceName = juce::String(device_name);
    } else {
        // "System default" path. The user asked for whatever Windows
        // currently treats as the default playback device.
        //
        // We can't just leave `outputDeviceName` empty here — JUCE
        // interprets the empty string as the literal device name
        // "" and refuses to open anything, which is exactly the
        // reported bug ("predeterminado no funciona, pero el Razer
        // concreto si").
        //
        // The correct way to ask JUCE for the OS default is to
        // resolve the current backend's default device NAME ourselves
        // (Windows updates this automatically when the user changes
        // the system default device — e.g. swaps to the Razer
        // headset), then set `outputDeviceName` to that string.
        // setAudioDeviceSetup then opens that specific device, which
        // is what "system default" means in practice.
        auto* current_type = impl_->juce_manager.getCurrentDeviceTypeObject();
        if (current_type) {
            // Make sure scanForDevices ran on the now-current type so
            // getDefaultDeviceIndex returns a meaningful position even
            // right after we switched backends.
            current_type->scanForDevices();
            const auto names = current_type->getDeviceNames(false);
            const int default_index =
                current_type->getDefaultDeviceIndex(false);
            if (default_index >= 0 && default_index < names.size()) {
                setup.outputDeviceName = names[default_index];
            } else if (names.size() > 0) {
                // No explicit default — fall back to the first device
                // the driver exposes.
                setup.outputDeviceName = names[0];
            } else {
                setup.outputDeviceName = juce::String();
            }
        } else {
            setup.outputDeviceName = juce::String();
        }
    }
    // Always reset input — we are an output-only app, but JUCE's
    // setAudioDeviceSetup will refuse the call if input config is
    // stale from the previous backend (e.g. a microphone name that
    // doesn't exist in the new backend). Clearing it up front means
    // the only constraint that has to be satisfiable is the output.
    setup.inputDeviceName = juce::String();
    setup.inputChannels.clear();
    setup.useDefaultInputChannels = false;
    setup.outputChannels.clear();
    if (request.active_output_channels.empty()) {
        for (int ch = 0; ch < 2; ++ch)
            setup.outputChannels.setBit(ch);
    } else {
        for (int ch : request.active_output_channels) {
            if (ch >= 0)
                setup.outputChannels.setBit(ch);
        }
    }
    setup.useDefaultOutputChannels = false;
    if (request.sample_rate > 0) {
        // DirectSound ("Controlador primario de sonido") and MME are virtual
        // endpoints routed through the Windows shared mixer. They ACCEPT any
        // sample rate we ask for — getAvailableSampleRates() advertises the
        // full list and getCurrentSampleRate() echoes back whatever we
        // requested — but the hardware always runs at the OS mixer rate (e.g.
        // 44100) and resamples underneath. If we honor the request, the engine
        // believes the device is at the requested rate: clock + sources get
        // built for, say, 48000, while the hardware drains frames at 44100.
        // Because the clock advances by frames-consumed (not by SR), playback
        // ends up at 48000/44100 ≈ 1.088× — the "se acelera" bug on a 44.1k
        // device with 48k selected. Conversely 48k device + 44.1k selected
        // plays slow. There is no reliable way to read DirectSound's TRUE rate
        // from JUCE, and forcing a rate it merely resamples is pointless, so we
        // never override it: let JUCE open at the device default and report
        // that consistently, keeping clock, sources and hardware in agreement.
        const auto current_type = impl_->juce_manager.getCurrentAudioDeviceType().toStdString();
        if (backend_lies_about_sample_rate(current_type)) {
            device_debug_log(
                "[LT_AUDIO_DEBUG] open_device: ignoring requested %d Hz on "
                "backend \"%s\" (resamples internally; using device default to "
                "avoid playback speed drift)\n",
                request.sample_rate, current_type.c_str());
            // Leave setup.sampleRate untouched (device default).
        } else {
            setup.sampleRate = request.sample_rate;
        }
    }
    setup.bufferSize = request.buffer_size > 0
        ? request.buffer_size
        : kDefaultLowLatencyBufferSize;
    {
        const auto backend_now = impl_->juce_manager.getCurrentAudioDeviceType().toStdString();
        const int floor_frames = lt_min_buffer_frames_for_backend(backend_now);
        if (floor_frames > 0 && setup.bufferSize < floor_frames) {
            if (lt_env_flag_enabled("LIBRETRACKS_AUDIO_DIAG")) {
                lt_debug_log(
                    "[LT_DEVICE] buffer %d too small for backend \"%s\"; using %d "
                    "(smaller underruns and plays back sped up on this backend)\n",
                    setup.bufferSize, backend_now.c_str(), floor_frames);
            }
            setup.bufferSize = floor_frames;
        }
    }

    if (device_debug_enabled()) {
        const auto current_type = impl_->juce_manager.getCurrentAudioDeviceType();
        fprintf(stderr,
                "[LT_AUDIO_DEBUG] open_device -> setAudioDeviceSetup with backend=\"%s\" "
                "outputDeviceName=\"%s\" sampleRate=%.0f bufferSize=%d "
                "outputChannels(bits)=%d\n",
                current_type.toRawUTF8(),
                setup.outputDeviceName.toRawUTF8(),
                setup.sampleRate, setup.bufferSize,
                setup.outputChannels.countNumberOfSetBits());
    }
    const auto t_setup = clk::now();
    juce::String err = impl_->juce_manager.setAudioDeviceSetup(setup, true);
    if (err.isNotEmpty() && device_debug_enabled()) {
        // Inspect what JUCE actually picked when our request was
        // rejected. Helps explain mismatches like "asked for device A,
        // got 'primary X' in the error message". The hard error itself
        // is surfaced from the SetOutputDevice command handler so the
        // user always sees it; only the post-failure diagnostic dump
        // is gated behind the debug flag.
        auto post = impl_->juce_manager.getAudioDeviceSetup();
        fprintf(stderr,
                "[LT_AUDIO_DEBUG] open_device setAudioDeviceSetup err=\"%s\" "
                "post.outputDeviceName=\"%s\" post.sampleRate=%.0f post.bufferSize=%d\n",
                err.toRawUTF8(), post.outputDeviceName.toRawUTF8(),
                post.sampleRate, post.bufferSize);
    }
    if (err.isNotEmpty() && request.buffer_size <= 0) {
        setup.bufferSize = 0;
        err = impl_->juce_manager.setAudioDeviceSetup(setup, true);
    }
    const double setup_ms = std::chrono::duration<double, std::milli>(clk::now() - t_setup).count();
    device_debug_log("[LT_AUDIO_DEBUG] open_device setAudioDeviceSetup_ms=%.1f err=\"%s\"\n",
                 setup_ms, err.isEmpty() ? "" : err.toRawUTF8());
    if (err.isNotEmpty()) {
        impl_->last_error = err.toStdString();
        return fail(Result<void>::err(impl_->last_error));
    }
#endif

    auto* dev = impl_->juce_manager.getCurrentAudioDevice();
    if (!dev)
        return fail(Result<void>::err("No audio device opened after setup"));

#if defined(LT_ENGINE_IOS_AUDIO_SESSION)
    device_debug_log("[LT_IOS_AUDIO] session %s\n",
                     describe_ios_playback_session().c_str());
#endif

    impl_->device_name  = dev->getName().toStdString();
    impl_->backend      = dev->getTypeName().toStdString();
    impl_->sample_rate  = static_cast<int>(dev->getCurrentSampleRate());
    impl_->buffer_size  = dev->getCurrentBufferSizeSamples();
    impl_->output_latency_samples = dev->getOutputLatencyInSamples();
    // Redundancy (docs/plans/completed/redundancy step 02) needs this on every open, not
    // only with the diag flag: it is how long a rendered sample takes to be
    // HEARD. JUCE's figure already includes the buffer on every backend we
    // ship (DirectSound reports bufferSize*1.5, WASAPI/ASIO/CoreAudio/ALSA the
    // driver's own latency + buffer), so nothing is added here. A backend that
    // reports 0 is treated as "not reported".
    lt_debug_log("[LT_DEVICE] output latency backend=%s sr=%d buffer=%d latency=%d samples "
                 "(%.2f ms) reported=%d\n",
                 impl_->backend.c_str(), impl_->sample_rate, impl_->buffer_size,
                 impl_->output_latency_samples,
                 impl_->sample_rate > 0
                     ? 1000.0 * impl_->output_latency_samples / impl_->sample_rate
                     : 0.0,
                 impl_->output_latency_samples > 0 ? 1 : 0);
    // What the listener actually waits through. The transport moves in a couple
    // of milliseconds, but everything already handed to the driver keeps playing
    // first, so THIS is the floor on how instant a jump can feel — no amount of
    // engine work moves it. Logged at open so "the jump is not instant" can be
    // answered with a number instead of a guess.
    if (lt_env_flag_enabled("LIBRETRACKS_AUDIO_DIAG")) {
        const double sr = impl_->sample_rate > 0
            ? static_cast<double>(impl_->sample_rate) : 48000.0;
        lt_debug_log(
            "[LT_DEVICE] opened name=\"%s\" backend=%s sr=%d buffer=%d (%.1f ms) "
            "output_latency=%d samples (%.1f ms) total_out=%.1f ms channels=%d\n",
            impl_->device_name.c_str(),
            impl_->backend.c_str(),
            impl_->sample_rate,
            impl_->buffer_size,
            1000.0 * impl_->buffer_size / sr,
            impl_->output_latency_samples,
            1000.0 * impl_->output_latency_samples / sr,
            1000.0 * (impl_->buffer_size + impl_->output_latency_samples) / sr,
            impl_->output_channel_count);
    }
    impl_->output_channel_names.clear();
    auto names = dev->getOutputChannelNames();
    for (const auto& name : names)
        impl_->output_channel_names.push_back(name.toStdString());
    impl_->output_channel_count = static_cast<int>(impl_->output_channel_names.size());
    if (impl_->output_channel_count <= 0) {
        auto resolved = device_layout::resolve_layout(
            impl_->output_channel_count, std::move(impl_->output_channel_names));
        impl_->output_channel_count = resolved.count;
        impl_->output_channel_names = std::move(resolved.names);
    }

    // Record what this device can actually run at, so callers can align the
    // engine rate with the session's audio instead of forcing a decode+resample
    // of every mismatched file. Backends that lie about their rate (DirectSound
    // / MME: virtual endpoints that accept anything and resample underneath)
    // advertise a full list they don't honour, so we expose nothing for them
    // rather than an answer that would drive a wrong decision.
    impl_->supported_sample_rates.clear();
    if (!backend_lies_about_sample_rate(impl_->backend)) {
        for (const double rate : dev->getAvailableSampleRates()) {
            const int rounded = static_cast<int>(std::lround(rate));
            if (rounded > 0)
                impl_->supported_sample_rates.push_back(rounded);
        }
        std::sort(impl_->supported_sample_rates.begin(),
                  impl_->supported_sample_rates.end());
        impl_->supported_sample_rates.erase(
            std::unique(impl_->supported_sample_rates.begin(),
                        impl_->supported_sample_rates.end()),
            impl_->supported_sample_rates.end());
    }

    // The hardware stream is about to go live: retire the pump first so the
    // render callback never has two drivers at once. The sub-ms gap between
    // the two is inaudible (the engine was silent anyway if the pump ran).
    impl_->stop_pump_locked();
    impl_->last_error.clear();
    impl_->juce_manager.addAudioCallback(impl_->adaptor.get());
    impl_->open_generation.fetch_add(1, std::memory_order_relaxed);
    impl_->last_open_time = std::chrono::steady_clock::now();
    impl_->ensure_monitor_started_locked();
    const double total_ms = std::chrono::duration<double, std::milli>(clk::now() - t_open).count();
    device_debug_log("[LT_AUDIO_DEBUG] open_device done total_ms=%.1f device=\"%s\" backend=\"%s\" sr=%d bs=%d channels=%d\n",
                 total_ms, impl_->device_name.c_str(), impl_->backend.c_str(),
                 impl_->sample_rate, impl_->buffer_size, impl_->output_channel_count);
    return Result<void>::ok();
}

Result<void> AudioDeviceManager::close_device() {
    std::lock_guard<std::mutex> stream_lk(impl_->stream_mtx);
    impl_->close_stream_locked();
    impl_->stop_pump_locked();
    impl_->user_callback = nullptr;
    return Result<void>::ok();
}

Result<void> AudioDeviceManager::start() {
    // JUCE starts the callback as soon as the device is opened and the
    // callback is added.  This is a no-op for the JUCE backend.
    return Result<void>::ok();
}

Result<void> AudioDeviceManager::stop() {
    // Stopping without closing: remove callback, keep device open.
    std::lock_guard<std::mutex> stream_lk(impl_->stream_mtx);
    if (impl_->adaptor)
        impl_->juce_manager.removeAudioCallback(impl_->adaptor.get());
    return Result<void>::ok();
}

int AudioDeviceManager::actual_sample_rate()  const { return impl_->sample_rate; }
int AudioDeviceManager::actual_buffer_size()  const { return impl_->buffer_size; }
int AudioDeviceManager::actual_output_latency_samples() const { return impl_->output_latency_samples; }
std::string AudioDeviceManager::actual_device_name() const { return impl_->device_name; }
std::string AudioDeviceManager::actual_backend()      const { return impl_->backend; }

DeviceInfo AudioDeviceManager::device_info() const {
    // stream_mtx: the monitor thread can reset the adaptor and rewrite
    // last_error concurrently with this snapshot read.
    std::lock_guard<std::mutex> stream_lk(impl_->stream_mtx);
    DeviceInfo info;
    info.device_id   = impl_->device_name.empty() ? std::string{} : make_device_id(impl_->backend, impl_->device_name);
    info.device_name = impl_->device_name;
    info.backend     = impl_->backend;
    info.sample_rate = impl_->sample_rate;
    info.buffer_size = impl_->buffer_size;
    info.output_channel_count = impl_->output_channel_count;
    info.output_channel_names = impl_->output_channel_names;
    // What the OPEN device can run at. This is the channel the engine snapshot
    // uses, so callers deciding whether to align the engine rate with a
    // session's audio read it from here rather than re-enumerating devices.
    info.supported_sample_rates = impl_->supported_sample_rates;
    info.last_error  = impl_->last_error;
    if (impl_->adaptor && impl_->adaptor->has_error())
        info.last_error = impl_->adaptor->last_error();
    info.fallback_active = impl_->fallback_active.load(std::memory_order_relaxed);
    // While the fallback clock drives render nothing reaches a speaker: no
    // latency to report.
    const bool real_stream = !info.fallback_active && !impl_->device_name.empty();
    info.output_latency_samples = real_stream ? impl_->output_latency_samples : 0;
    info.latency_reported = real_stream && impl_->output_latency_samples > 0;
    info.output_latency_seconds =
        (info.latency_reported && impl_->sample_rate > 0)
            ? static_cast<double>(impl_->output_latency_samples) / impl_->sample_rate
            : 0.0;
    return info;
}

bool AudioDeviceManager::fallback_active() const {
    return impl_->fallback_active.load(std::memory_order_relaxed);
}

double AudioDeviceManager::take_callback_gap_max_ms() {
    std::lock_guard<std::mutex> stream_lk(impl_->stream_mtx);
    return impl_->adaptor ? impl_->adaptor->take_gap_max_ms() : 0.0;
}

double AudioDeviceManager::take_callback_work_max_ms() {
    std::lock_guard<std::mutex> stream_lk(impl_->stream_mtx);
    return impl_->adaptor ? impl_->adaptor->take_work_max_ms() : 0.0;
}

std::string probe_device_channels_json(const std::string& backend,
                                       const std::string& device_name) {
    // Runs in the throwaway child process (`--probe-audio-driver`): no engine,
    // no AudioDeviceManager state, just the one driver. Still guarded, so a
    // driver that merely throws answers ok:false instead of looking like a
    // crash to the parent.
    nlohmann::json out;
    std::vector<std::string> names;
    bool found_type = false;
    bool found_device = false;
    const auto probe = call_driver_guarded([&] {
        juce::AudioDeviceManager mgr;
        juce::OwnedArray<juce::AudioIODeviceType> types;
        mgr.createAudioDeviceTypes(types);
        for (auto* type : types) {
            if (type == nullptr || type->getTypeName().toStdString() != backend) continue;
            found_type = true;
            type->scanForDevices();
            const auto juce_name = juce::String::fromUTF8(device_name.c_str());
            if (!type->getDeviceNames(false).contains(juce_name)) return;
            found_device = true;
            std::unique_ptr<juce::AudioIODevice> device(type->createDevice(juce_name, {}));
            if (device == nullptr) return;
            for (const auto& cn : device->getOutputChannelNames())
                names.push_back(cn.toStdString());
            return;
        }
    });
    if (!probe.ok) {
        out["ok"] = false;
        out["error"] = probe.error;
    } else if (!found_type) {
        out["ok"] = false;
        out["error"] = "backend not available: " + backend;
    } else if (!found_device) {
        out["ok"] = false;
        out["error"] = "device not found: " + device_name;
    } else {
        out["ok"] = true;
        out["names"] = names;
    }
    // Driver names come from the registry and may not be valid UTF-8.
    return out.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace);
}

} // namespace lt

// No JUCE, no Oboe and no iOS RemoteIO backend (audio_device_manager_ios.mm) —
// stub implementation. iOS must be excluded explicitly: without JUCE it would
// otherwise match here and collide with the real backend at link time.
#elif !LT_ENGINE_USE_OBOE && !defined(LT_ENGINE_IOS_AUDIO_SESSION)
// (the Oboe backend lives in audio_device_manager_oboe.cpp)

namespace lt {

struct AudioDeviceManager::Impl {
    DeviceOpenRequest request;
    bool open = false;
    int output_channel_count = 2;
};

AudioDeviceManager::AudioDeviceManager()  : impl_(std::make_unique<Impl>()) {}
AudioDeviceManager::~AudioDeviceManager() = default;

std::vector<DeviceDescriptor> AudioDeviceManager::list_devices(bool /*force_rescan*/) const {
    DeviceDescriptor descriptor;
    descriptor.id = "stub-default";
    descriptor.name = "C++ v2 stub output";
    descriptor.backend = "stub";
    descriptor.output_channel_count = 2;
    descriptor.output_channel_names = {"Out 1", "Out 2"};
    descriptor.supported_sample_rates = { 44100, 48000 };
    descriptor.supported_buffer_sizes = { 128, 256, 512, 1024 };
    return { descriptor };
}

Result<void> AudioDeviceManager::open_device(const DeviceOpenRequest& request, AudioRenderCallback*) {
    impl_->request = request;
    impl_->open = true;
    return Result<void>::ok();
}
Result<void> AudioDeviceManager::close_device() {
    impl_->open = false;
    return Result<void>::ok();
}
Result<void> AudioDeviceManager::start()        { return Result<void>::ok(); }
Result<void> AudioDeviceManager::stop()         { return Result<void>::ok(); }

int         AudioDeviceManager::actual_sample_rate()  const { return impl_->request.sample_rate > 0 ? impl_->request.sample_rate : 48000; }
int         AudioDeviceManager::actual_buffer_size()  const { return impl_->request.buffer_size > 0 ? impl_->request.buffer_size : 512; }
int         AudioDeviceManager::actual_output_latency_samples() const { return 0; }
std::string AudioDeviceManager::actual_device_name()  const { return impl_->request.device_id.empty() ? "C++ v2 stub output" : impl_->request.device_id; }
std::string AudioDeviceManager::actual_backend()      const { return "stub"; }
DeviceInfo AudioDeviceManager::device_info() const {
    DeviceInfo info;
    info.device_id = impl_->request.device_id.empty() ? "stub-default" : impl_->request.device_id;
    info.device_name = actual_device_name();
    info.backend = actual_backend();
    info.sample_rate = actual_sample_rate();
    info.buffer_size = actual_buffer_size();
    info.output_channel_count = 2;
    info.output_channel_names = {"Out 1", "Out 2"};
    return info;
}
double AudioDeviceManager::take_callback_gap_max_ms()  { return 0.0; }
double AudioDeviceManager::take_callback_work_max_ms() { return 0.0; }
bool   AudioDeviceManager::fallback_active()     const { return false; }

} // namespace lt

#endif // LT_ENGINE_USE_JUCE / !LT_ENGINE_USE_OBOE / !LT_ENGINE_IOS_AUDIO_SESSION
