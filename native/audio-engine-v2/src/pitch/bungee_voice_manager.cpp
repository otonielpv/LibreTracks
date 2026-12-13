#include <lt_engine/pitch/bungee_voice_manager.h>
#include <lt_engine/core/denormals.h>
#include <lt_engine/pitch/voice_priming.h>

#include <lt_engine/debug/logging.h>
#include <lt_engine/render/pitch_resolution.h>
#include <lt_engine/sources/source_manager.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#ifdef _WIN32
  #ifndef NOMINMAX
  #define NOMINMAX
  #endif
  #include <windows.h>
#elif defined(__APPLE__)
  #include <pthread.h>
  #include <pthread/qos.h>
#elif defined(__linux__)
  #include <sys/resource.h>
  #include <sys/time.h>
#endif

namespace lt {

namespace {

// Every caller that reaches here has something BLOCKED on the result: a seek
// whose clock will not move until the voices are built, a session load waiting
// to become playable, or a repair of a discontinuity the listener is already
// hearing. So these go down the urgent lane.
//
// Queuing them as ordinary read-ahead is what left `build_voices_ms` at 160 ms
// on a real 39-clip session: the blocks needed to build the voice for the jump
// sat behind every track's lookahead, and the transport waited for all of it.
//
// PrearmedJumpManager keeps its own copy of this helper deliberately
// non-urgent — that one is speculative, preparing jumps nobody has asked for
// yet, and must not push aside blocks a playing track needs now.
void request_source_range(const SourceManager& sources,
                          const Id& source_id,
                          Frame start,
                          int frames) {
    // Through request_range, never block indices computed here: `start` is in
    // engine frames, and a source resampled on the fly keeps its file's own
    // frames in the cache. Dividing by the block size here asked for the wrong
    // blocks, and the wait below then ran to its deadline for every voice.
    sources.request_range(source_id, start, frames, /*urgent=*/true);
}

// Mirror of the LIBRETRACKS_AUDIO_DEBUG flag used in engine_impl.cpp. Cached
// on first call. Used to gate all [BUNGEE] stdout traces — they're useful in
// dev but pure noise in production where stdout may be a real terminal.
bool bungee_debug_enabled() {
    static const bool on = [] {
        const char* raw = std::getenv("LIBRETRACKS_AUDIO_DEBUG");
        if (!raw) return false;
        return raw[0] == '1' || raw[0] == 't' || raw[0] == 'T'
            || raw[0] == 'y' || raw[0] == 'Y' || raw[0] == 'o' || raw[0] == 'O';
    }();
    return on;
}

} // namespace

// ─── Key / map ───────────────────────────────────────────────────────────

// Voices are keyed on clip_id only. Pitch is supplied per render block via
// Bungee's Request::pitch parameter, so a single voice carries a clip through
// arbitrary live pitch changes gaplessly. Rebuilding when pitch changes was
// the bug that caused ~200 ms of silence on every transpose adjustment.
using VoiceMap = PreparedVoiceMap;

// ─── Impl ────────────────────────────────────────────────────────────────

struct BungeeVoiceManager::Impl {
    bool prepared      = false;
    int  sample_rate   = 0;
    int  channel_count = 0;
    int  max_in_frames = 0;

    // Mapa de voces publicado. El hilo de audio lo lee una vez por clip
    // warpeado y por bloque; la hebra de control construye uno nuevo y lo
    // intercambia.
    //
    // En MSVC usamos std::atomic<std::shared_ptr> y NO las funciones libres
    // std::atomic_load/store, porque allí comparten un spinlock GLOBAL DEL
    // PROCESO (microsoft/STL#86), y este es el camino caliente del warp — con
    // 25 pistas warpeadas son 25 tomas de ese spinlock por bloque, que puede
    // tener un hilo BELOW_NORMAL de los que construyen voces. Inversión de
    // prioridad de manual. Ya estaba diagnosticado en
    // docs/HANDOFF_import_while_playing_glitches.md y arreglado para el puntero
    // de sesión (mixer.h:160); esta era la instancia que quedó viva.
    //
    // No es lock-free: la implementación usa un lock POR OBJETO. La mejora es
    // dejar de competir con cualquier otro shared_ptr atómico del proceso.
    // Apple libc++ y GCC 11 no ofrecen la especialización C++20. En esos
    // targets usamos las funciones libres, encapsuladas en estos helpers.
    std::shared_ptr<const VoiceMap> empty{std::make_shared<const VoiceMap>()};
#if !defined(_MSC_VER)
    std::shared_ptr<const VoiceMap> active{empty};
#else
    std::atomic<std::shared_ptr<const VoiceMap>> active{empty};
#endif

    std::shared_ptr<const VoiceMap> load_active() const noexcept {
#if !defined(_MSC_VER)
        return std::atomic_load_explicit(&active, std::memory_order_acquire);
#else
        return active.load(std::memory_order_acquire);
#endif
    }

    void store_active(std::shared_ptr<const VoiceMap> next) noexcept {
        // Whatever replaces the map is no longer the Play standby; the
        // standby builder marks its own map again right after publishing.
        standby_generation.store(~0ull, std::memory_order_release);
#if !defined(_MSC_VER)
        std::atomic_store_explicit(&active, std::move(next), std::memory_order_release);
#else
        active.store(std::move(next), std::memory_order_release);
#endif
    }

    // Mapas retirados que todavía podría estar usando el hilo de audio.
    //
    // Sin esto, el hilo de audio destruye voces: suelta su copia del
    // shared_ptr al acabar el bloque y, si el mapa ya fue reemplazado, ese
    // decremento llega a cero ahí mismo — liberando los buffers de Bungee bajo
    // el lock del allocator, en el callback. La hebra de control se queda una
    // referencia de cada mapa saliente para que el contador no pueda llegar a
    // cero en el hilo equivocado, y las suelta más tarde, cuando ya sólo las
    // tiene ella.
    //
    // Sólo la toca la hebra de control, siempre bajo build_mutex.
    std::vector<std::shared_ptr<const VoiceMap>> retired;

    // Cuántas publicaciones se conserva un mapa retirado antes de soltarlo.
    //
    // El hilo de audio coge y suelta sus referencias dentro de UN bloque, así
    // que con una sola publicación de gracia ya sobraría. Cuatro es margen
    // barato: un mapa vacío pesa poco y las publicaciones son cosa de la hebra
    // de control, no del callback.
    static constexpr std::size_t kRetiredMapsKept = 4;

    // Publicación desde la HEBRA DE CONTROL. Retira el mapa saliente antes de
    // instalar el nuevo, y suelta los más viejos.
    //
    // El orden importa: primero quedarse la referencia, después intercambiar.
    // Al revés habría una ventana en la que el hilo de audio es el único dueño.
    //
    // La primera versión podaba por `use_count()==1` sobre el MAPA, y estaba
    // mal de una forma que el test destapó: el hilo de audio no se queda con el
    // mapa, se queda con las VOCES (`voice_for_shared` devuelve la voz; el
    // snapshot del mapa muere al salir de la función). Así que el mapa saliente
    // llegaba con use_count()==1 y se podaba en la misma llamada, destruyendo
    // sus voces salvo las que el audio sostenía — que morían después, dentro
    // del callback. Contaba 4 destrucciones donde debía contar 0.
    //
    // Una cola de longitud fija no necesita razonar sobre quién referencia qué:
    // el mapa se destruye cuando lo expulsa el cuarto siguiente, y eso ocurre
    // AQUÍ, en una hebra de control. Correcto por construcción.
    void publish_from_control(std::shared_ptr<const VoiceMap> next) {
        auto outgoing = load_active();
        store_active(std::move(next));
        if (!outgoing) return;

        retired.push_back(std::move(outgoing));
        while (retired.size() > kRetiredMapsKept)
            retired.erase(retired.begin());   // destruye aquí, no en el audio
    }

    // Igual que publish_from_control, pero sólo si el mapa activo sigue siendo
    // `expected`. Para quien construye fuera del hilo de audio mientras éste
    // puede publicar un salto preparado: si perdió la carrera, devuelve false
    // y el llamante vuelve a fusionar sobre el mapa nuevo.
    bool publish_from_control_if(std::shared_ptr<const VoiceMap> expected,
                                 std::shared_ptr<const VoiceMap> next) {
        auto outgoing = expected;
#if !defined(_MSC_VER)
        const bool swapped = std::atomic_compare_exchange_strong_explicit(
            &active, &expected, std::move(next),
            std::memory_order_acq_rel, std::memory_order_acquire);
#else
        const bool swapped = active.compare_exchange_strong(
            expected, std::move(next), std::memory_order_acq_rel);
#endif
        if (!swapped) return false;
        if (outgoing) {
            retired.push_back(std::move(outgoing));
            while (retired.size() > kRetiredMapsKept)
                retired.erase(retired.begin());
        }
        return true;
    }

    // Source-ready callbacks and explicit seeks can ask for rebuilds from
    // different control threads. Building/warming Bungee streams is expensive
    // and not guaranteed to be reentrant, so serialize build/publish work while
    // keeping audio-thread lookup lock-free through the atomic voice map.
    std::mutex build_mutex;

    // Diagnostic counters. All relaxed atomics — we only need to know "did
    // the audio thread ever consume a Bungee voice?", not strict ordering.
    std::atomic<std::uint64_t> voices_built_total{0};
    std::atomic<std::uint64_t> rebuilds_for_session{0};
    std::atomic<std::uint64_t> rebuilds_for_seek{0};
    std::atomic<std::uint64_t> voice_lookups_hit{0};
    std::atomic<std::uint64_t> voice_lookups_miss{0};
    std::atomic<std::uint64_t> publish_generation{0};

    // ── Async rebuild worker ────────────────────────────────────────────────
    // Single dedicated thread that processes the "latest" rebuild_for_seek_async
    // request. If a new request arrives before the previous one starts, the
    // pending slot is overwritten — the audio thread cares about the freshest
    // target, not the queue. Captures Session by value so the caller may mutate
    // session state while the worker runs.
    struct AsyncJob {
        Frame                          target_frame = 0;
        std::shared_ptr<const Session> session;     // owned snapshot
        const SourceManager*           sources = nullptr;
        std::uint64_t                  expected_generation = 0;
        // Only add the voices the live map lacks (enroll_missing_voices)
        // instead of rebuilding them all at `target_frame`.
        bool                           enroll_only = false;
        // A standby build for Play (prepare_standby_async).
        bool                           standby = false;
        std::uint64_t                  standby_tag = 0;
    };
    // What the published map is standby for. standby_generation is the
    // publish_generation it was published at; any later publish moves the
    // generation on and so retires it.
    std::atomic<Frame>         standby_frame{-1};
    std::atomic<std::uint64_t> standby_tag{0};
    std::atomic<std::uint64_t> standby_generation{~0ull};
    std::mutex                  worker_mutex;
    std::condition_variable     worker_cv;
    std::optional<AsyncJob>     pending_job;
    bool                        worker_shutdown = false;
    std::thread                 worker_thread;
};

BungeeVoiceManager::BungeeVoiceManager()
    : impl_(std::make_unique<Impl>()) {}

BungeeVoiceManager::~BungeeVoiceManager() {
    if (!impl_) return;
    {
        std::lock_guard lock(impl_->worker_mutex);
        impl_->worker_shutdown = true;
        impl_->pending_job.reset();
    }
    impl_->worker_cv.notify_all();
    if (impl_->worker_thread.joinable())
        impl_->worker_thread.join();
}

// ─── prepare / availability ──────────────────────────────────────────────

bool BungeeVoiceManager::prepare(int sample_rate,
                                  int channel_count,
                                  int max_input_frames) {
    if (!impl_) return false;
    if (sample_rate <= 0 || channel_count <= 0 || max_input_frames <= 0)
        return false;
#if !LT_ENGINE_HAVE_BUNGEE
    impl_->prepared = false;
    return false;
#else
    impl_->sample_rate   = sample_rate;
    impl_->channel_count = channel_count;
    impl_->max_in_frames = max_input_frames;
    impl_->prepared      = true;
    // Start with an empty map — voices are built on the first rebuild_*.
    impl_->publish_from_control(impl_->empty);
    return true;
#endif
}

bool BungeeVoiceManager::is_available() const noexcept {
#if !LT_ENGINE_HAVE_BUNGEE
    return false;
#else
    return impl_ && impl_->prepared;
#endif
}

// ─── Helpers ─────────────────────────────────────────────────────────────

namespace {

// Iterate the session and collect (clip_id, source, source_frame) tuples for
// every transposed-and-currently-playing voice at `playhead`. We enumerate by
// clip rather than by (clip, semitones) — the same voice handles arbitrary
// live pitch changes via the per-block pitch_scale parameter.
struct VoiceSpec {
    Id                   clip_id;
    Id                   source_id;
    std::shared_ptr<const DecodedSource> source;
    Frame                source_frame = 0;  // where in the source we will start
    // Raw clip placement (NOT playhead-relative) used to detect whether a
    // clip's mapping actually changed across an edit, so retime only resets
    // voices whose clip really moved. See retime_existing_for_session.
    Frame                timeline_start_frame = 0;
    Frame                source_start_frame = 0;
    Semitones            effective_semitones = 0;
    // Time-stretch ratio to use during warm + prefeed so Bungee's internal
    // speed state matches what track_renderer will request at runtime. 1.0
    // means no warp.
    double               time_ratio = 1.0;
};

std::vector<VoiceSpec> enumerate_voices(const Session& session,
                                        const SourceManager& sources,
                                        Frame playhead) {
    std::vector<VoiceSpec> out;
    out.reserve(16);
    for (const auto& song : session.songs) {
        // Determine which regions in this song have warp active. A clip
        // counts as "in a warp region" if its timeline range overlaps any
        // of these regions. We don't gate by playhead position — once the
        // user enables warp on a region, every clip inside it must own a
        // Bungee voice so playback can transition into the region without
        // a build hiccup.
        std::vector<const Region*> warp_regions;
        warp_regions.reserve(song.regions.size());
        for (const auto& r : song.regions) {
            if (r.warp_enabled && r.warp_source_bpm > 0.0)
                warp_regions.push_back(&r);
        }

        for (const auto& track : song.tracks) {
            (void)track;
            for (const auto& clip : track.clips) {
                const Frame clip_end = clip.timeline_start_frame + clip.length_frames;
                // Bungee voices are now scoped strictly to warp-active clips.
                // Pitch-only-no-warp now goes through TrackRenderer's
                // Varispeed path (linear resample), so we deliberately do not
                // enroll those clips here — even on the same track as the
                // playhead. Region edges don't need to align with clip edges,
                // so any overlap with a non-neutral warp region qualifies.
                // A neutral intro must not hide a later transposed region.
                const Region* clip_warp_region = nullptr;
                for (const Region* wr : warp_regions) {
                    if (clip.timeline_start_frame < wr->end_frame
                        && clip_end > wr->start_frame
                        && !is_neutral_warp(track, clip, song,
                            std::max(clip.timeline_start_frame, wr->start_frame))) {
                        clip_warp_region = wr;
                        break;
                    }
                }
                if (!clip_warp_region) continue;

                auto src = sources.get_shared(clip.source_id);
                if (!src || !src->is_loaded()) continue;

                const auto decision = resolve_pitch_render_decision(
                    track, clip, song, playhead);

                VoiceSpec spec;
                spec.clip_id      = clip.id;
                spec.source_id    = clip.source_id;
                spec.source       = std::move(src);
                // Prime from where playback will resume: if the playhead is
                // already past this clip's start, jump into the middle;
                // otherwise prime from the clip's own start so the first
                // audible block is warm. Scale by warp ratio so the prefeed
                // reads from the same source frame that runtime will read
                // (otherwise Bungee's prefed FIFO contains audio shifted by
                // ~ratio relative to where playback expects to start).
                const Frame timeline_offset =
                    std::max<Frame>(0, playhead - clip.timeline_start_frame);
                const double spec_ratio = decision.warp_active
                    ? stable_warp_ratio(song, std::max(playhead, clip.timeline_start_frame),
                                        decision.warp_time_ratio)
                    : 1.0;
                const Frame source_offset = decision.warp_active
                    ? static_cast<Frame>(clip_source_offset_frames(
                        song, clip, clip.timeline_start_frame + timeline_offset,
                        decision.warp_time_ratio))
                    : timeline_offset;
                spec.source_frame = clip.source_start_frame + source_offset;
                spec.timeline_start_frame = clip.timeline_start_frame;
                spec.source_start_frame = clip.source_start_frame;
                spec.effective_semitones = decision.effective_semitones;
                spec.time_ratio = spec_ratio;
                out.push_back(spec);
            }
        }
    }
    return out;
}

#if LT_ENGINE_HAVE_BUNGEE
double semitones_to_pitch_scale(Semitones semitones) {
    return std::pow(2.0, static_cast<double>(semitones) / 12.0);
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

bool ensure_seek_read_window_ready(const SourceManager& sources,
                                   const VoiceSpec& spec,
                                   int max_in_frames,
                                   int latency_frames,
                                   int preroll_frames) {
    if (!spec.source)
        return false;

    const Frame src_end = spec.source->duration_frames();
    if (src_end <= 0 || spec.source_frame >= src_end)
        return false;

    const Frame read_start =
        spec.source_frame + static_cast<Frame>(latency_frames);
    const int read_ahead = std::max(
        std::max(1, max_in_frames) * 2,
        std::max(1, spec.source->sample_rate() / 2));
    // Rubber Band also reads `preroll_frames` before the target (see
    // BungeePitchVoice::preroll_frames); a cold cache there would feed it
    // silence and blur the first transient again.
    const Frame required_start = std::min(spec.source_frame - static_cast<Frame>(preroll_frames), read_start);
    const Frame required_end = read_start + static_cast<Frame>(read_ahead);

    const Frame clamped_start = std::max<Frame>(0, required_start);
    const Frame clamped_end = std::min<Frame>(
        src_end, std::max<Frame>(clamped_start, required_end));
    if (clamped_end <= clamped_start)
        return true;

    const int required_frames = static_cast<int>(std::min<Frame>(
        clamped_end - clamped_start,
        static_cast<Frame>(std::numeric_limits<int>::max())));
    if (spec.source->is_range_ready(clamped_start, required_frames))
        return true;

    request_source_range(sources, spec.source_id, clamped_start, required_frames);
    const int wait_ms = seek_source_wait_ms();
    if (lt_env_flag_enabled("LIBRETRACKS_JUMP_DEBUG")) {
        lt_debug_log(
            "[LT_JUMP_DEBUG][bungee] wait_seek_source clip=%s source=%s source_frame=%lld ready_start=%lld ready_frames=%d latency=%d max_in=%d wait_ms=%d\n",
            spec.clip_id.c_str(),
            spec.source_id.c_str(),
            static_cast<long long>(spec.source_frame),
            static_cast<long long>(clamped_start),
            required_frames,
            latency_frames,
            max_in_frames,
            wait_ms);
    }
    if (wait_ms <= 0)
        return false;

    const auto start = std::chrono::steady_clock::now();
    const auto deadline = start + std::chrono::milliseconds(wait_ms);
    while (std::chrono::steady_clock::now() < deadline) {
        if (spec.source->is_range_ready(clamped_start, required_frames))
            return true;
        request_source_range(sources, spec.source_id, clamped_start, required_frames);
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    return spec.source->is_range_ready(clamped_start, required_frames);
}

// Construye y ceba UNA voz para `spec`. Único sitio donde nace una voz de
// sesión: lo comparten rebuild_for_session (mapa completo) y
// retime_existing_for_session (sólo lo que falta), para que las dos den voces
// idénticamente cebadas y ancladas.
std::shared_ptr<BungeePitchVoice> build_voice_for_spec(
        const VoiceSpec& spec,
        const SourceManager& sources,
        int sample_rate, int channel_count, int max_in_frames) {
    auto voice = std::make_shared<BungeePitchVoice>();
    if (!voice->configure(sample_rate, channel_count, max_in_frames))
        return nullptr;

    const double pitch_scale = semitones_to_pitch_scale(spec.effective_semitones);
    voice_priming::warm(*voice, sample_rate, channel_count, max_in_frames,
                        spec.time_ratio, pitch_scale);
    // Prefeed the voice with real source audio so the audio thread's first
    // render_block returns aligned output instead of the ~140ms of silence that
    // voice_priming::warm (zero input) leaves in Bungee's output FIFO.
    const int latency_frames = static_cast<int>(voice->latency_frames());
    const bool window_ready = ensure_seek_read_window_ready(
        sources, spec, max_in_frames, latency_frames, voice->preroll_frames());
    voice_priming::Alignment aligned{spec.source_frame,
                                     spec.source_frame + latency_frames};
    if (window_ready && spec.source) {
        aligned = voice_priming::align_on_source(
            *voice, *spec.source, spec.source_frame,
            channel_count, max_in_frames, pitch_scale, spec.time_ratio);
    }
    // Without a prefeed the fallback above skips `latency` into the source
    // rather than letting the voice run permanently late: a brief head gap is
    // masked by the fade-in armed below, whereas a constant lag never stops
    // fighting the click.
    voice->set_feed_anchor(static_cast<long long>(aligned.anchor),
                           static_cast<long long>(aligned.fed_through));
    voice->set_clip_mapping(spec.timeline_start_frame,
                            spec.source_start_frame, spec.time_ratio);
    // Voice is already primed with real audio above; ask for 0-frame fade-in.
    // If the source window was not ready (very rare: source not yet decoded at
    // session-build time), re-arm a short fade-in to mask the warm-only silence.
    voice->arm_fade_in(window_ready ? 0 : 3);
    return voice;
}

// Construye las voces de `specs` en paralelo; `out[i]` es la de `specs[i]`
// (nula si falló). Cada BungeePitchVoice es independiente y SourceManager
// admite lecturas concurrentes, igual que en build_seek_voice_map.
//
// Lo usa el enrolado de retime_existing_for_session: cambiar la nota de una
// región con warp a ratio 1.0 enrola una voz por clip de golpe, y en serie
// eran ~1,8 ms por voz en el PC (50 ms con 28 pistas; ~180 ms en el emulador)
// con el cerrojo de sesión de Rust cogido (song-patches/state/09.md).
//
// Pool acotado en vez de un hilo por voz, y la hebra que llama trabaja
// también: si no se puede crear ningún hilo, sale en serie como antes. Los
// trabajadores bajan su prioridad para no robar CPU al hilo de audio; la hebra
// que llama conserva la suya (es la de control y la prioridad no se restaura).
std::vector<std::shared_ptr<BungeePitchVoice>> build_voices_parallel(
        const std::vector<const VoiceSpec*>& specs,
        const SourceManager& sources,
        int sample_rate, int channel_count, int max_in_frames) {
    std::vector<std::shared_ptr<BungeePitchVoice>> out(specs.size());
    if (specs.empty()) return out;
    std::atomic<std::size_t> next{0};
    auto drain = [&] {
        // Scoped: the calling (control) thread drains too.
        lt::ScopedNoDenormals no_denormals;
        for (std::size_t i = next.fetch_add(1); i < specs.size();
             i = next.fetch_add(1)) {
            out[i] = build_voice_for_spec(*specs[i], sources, sample_rate,
                                          channel_count, max_in_frames);
        }
    };

    const std::size_t hw = std::max(1u, std::thread::hardware_concurrency());
    const std::size_t helpers =
        std::min<std::size_t>(specs.size(), std::min<std::size_t>(hw, 8)) - 1;
    std::vector<std::thread> workers;
    workers.reserve(helpers);
    for (std::size_t w = 0; w < helpers; ++w) {
        try {
            workers.emplace_back([&] {
#ifdef _WIN32
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
#elif defined(__APPLE__)
                pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0);
#elif defined(__linux__)
                setpriority(PRIO_PROCESS, 0, 10);
#endif
                drain();
            });
        } catch (...) {
            break;  // sin más hilos: lo que quede lo hace la hebra que llama
        }
    }
    drain();
    for (auto& worker : workers)
        worker.join();
    return out;
}

#endif // LT_ENGINE_HAVE_BUNGEE

} // namespace

// ─── Control-thread rebuilds ─────────────────────────────────────────────

void BungeeVoiceManager::rebuild_for_session(const Session& session,
                                              const SourceManager& sources,
                                              Frame playhead) {
    if (!is_available()) return;

#if LT_ENGINE_HAVE_BUNGEE
    impl_->publish_generation.fetch_add(1, std::memory_order_acq_rel);
    std::lock_guard build_lock(impl_->build_mutex);
    impl_->rebuilds_for_session.fetch_add(1, std::memory_order_relaxed);

    const auto specs = enumerate_voices(session, sources, playhead);

    auto current = impl_->load_active();
    auto next    = std::make_shared<VoiceMap>();
    next->reserve(specs.size());

    int reused = 0;
    int built  = 0;
    for (const auto& spec : specs) {
        // Reuse the existing voice whenever the clip is unchanged. Pitch
        // changes are handled via the per-block pitch_scale parameter and
        // do NOT require rebuilding — that was the bug causing 200 ms of
        // silence on every transpose adjustment.
        auto it = current->find(spec.clip_id);
        if (it != current->end()) {
            (*next)[spec.clip_id] = it->second;
            ++reused;
            continue;
        }

        // Prefeed included: the first Play after LoadSession must not suffer
        // the initial silence the seek path already avoids.
        auto voice = build_voice_for_spec(spec, sources,
                                          impl_->sample_rate,
                                          impl_->channel_count,
                                          impl_->max_in_frames);
        if (!voice) continue;
        (*next)[spec.clip_id] = std::move(voice);
        ++built;
        impl_->voices_built_total.fetch_add(1, std::memory_order_relaxed);
    }

    const int active_count = static_cast<int>(next->size());
    impl_->publish_from_control(std::shared_ptr<const VoiceMap>(std::move(next)));
    if (bungee_debug_enabled()) {
        lt_debug_log(
            "[BUNGEE] rebuild_for_session playhead=%lld active=%d built=%d reused=%d\n",
            static_cast<long long>(playhead), active_count, built, reused);
    }
#else
    (void)session; (void)sources; (void)playhead;
#endif
}

void BungeeVoiceManager::rebuild_for_seek(Frame target_frame,
                                           const Session& session,
                                           const SourceManager& sources) {
    auto next = build_seek_voice_map(target_frame, session, sources);
    if (!impl_ || !next) return;
#if LT_ENGINE_HAVE_BUNGEE
    if (!impl_->prepared) return;
    // Publica por el camino de control, no por publish_prepared_voice_map_realtime:
    // esto es una hebra de control, así que puede —y debe— retirar el mapa
    // saliente en vez de dejar que muera en el hilo de audio.
    std::lock_guard build_lock(impl_->build_mutex);
    impl_->publish_generation.fetch_add(1, std::memory_order_acq_rel);
    impl_->publish_from_control(std::move(next));
    impl_->rebuilds_for_seek.fetch_add(1, std::memory_order_relaxed);
#else
    (void)next;
#endif
}

void BungeeVoiceManager::retime_existing_for_session(
        const Session& session,
        const SourceManager& sources,
        Frame playhead,
        bool live) noexcept {
    if (!is_available()) return;

#if LT_ENGINE_HAVE_BUNGEE
    const auto specs = enumerate_voices(session, sources, playhead);
    auto current = impl_->load_active();
    // A clip/track edit during playback (move clip, cut, duplicate, reorder
    // tracks, tempo tweak) re-publishes the session, which calls us. We must
    // NOT touch voices whose clip is unchanged: their Bungee pipeline is warm
    // and the source_cursor already advances itself with the playhead, so
    // resetting the cursor + clearing the output FIFO would force a refill from
    // scratch (~210 ms structural latency at hop=0) — heard as playback that
    // "jumps back then recovers" on EVERY edit, even edits to other clips.
    //
    // Compare each voice's CLIP MAPPING (timeline start, source start, warp
    // ratio it was last built/retimed for) against the new session's mapping
    // for the same clip_id. Hard-retime only when the mapping genuinely changed
    // (that clip was moved / its source window or warp ratio changed). An
    // unchanged clip keeps its warm pipeline untouched, so editing one clip no
    // longer glitches the others.
    constexpr long long kMappingEpsilonFrames = 2;  // sub-ms rounding tolerance
    int retimed = 0;
    int retimed_soft = 0;
    int missing = 0;
    // Clips que AHORA necesitan voz y no la tienen. Un retime que sólo mueve lo
    // que ya existe los deja mudos para siempre: render_path_stretched devuelve
    // silencio cuando no encuentra voz, y nada vuelve a pasar por aquí hasta
    // que otro comando fuerza un build completo.
    //
    // El caso real es cambiar la nota de una región con warp a ratio 1.0: hasta
    // ese momento todos los clips eran warp NEUTRO (sin voz, camino Direct) y
    // el cambio de tono los saca a todos de la neutralidad a la vez. Se oye
    // como que al transponer enmudecen todas las pistas menos las marcadas
    // «no transponer» (esas siguen siendo neutras), hasta que se toca
    // cualquier otro control.
    std::vector<const VoiceSpec*> to_enroll;
    for (const auto& spec : specs) {
        auto it = current->find(spec.clip_id);
        if (it == current->end() || !it->second) {
            ++missing;
            // En vivo no: un arrastre publica por tick y construir voces ahí
            // puede esperar por bloques de disco. El commit del drop
            // (live=false) las enrola.
            if (!live) to_enroll.push_back(&spec);
            continue;
        }
        auto& voice = *it->second;
        const bool timeline_changed =
            std::llabs(static_cast<long long>(spec.timeline_start_frame)
                       - voice.mapped_timeline_start()) > kMappingEpsilonFrames;
        const bool source_changed =
            std::llabs(static_cast<long long>(spec.source_start_frame)
                       - voice.mapped_source_start()) > kMappingEpsilonFrames;
        const bool ratio_changed =
            std::abs(spec.time_ratio - voice.mapped_time_ratio()) > 1e-9;
        if (!timeline_changed && !source_changed && !ratio_changed) {
            // Unchanged clip: leave the warm pipeline completely alone.
            ++retimed_soft;
            continue;
        }
        if (live) {
            // Drag in progress: the clip's mapping is changing every tick. A
            // hard retime per tick (FIFO clear + ~210ms refill + fade-in) is the
            // "trrrr" the user hears on big/multi-clip drags. Defer it entirely —
            // do NOT touch the voice and do NOT update its recorded mapping, so
            // the final commit (live=false) still sees the full pre-drag→drop
            // delta and retimes exactly once at the drop. The voice keeps playing
            // its current audio during the drag (churn-free); the drop snaps it.
            ++retimed_soft;
            continue;
        }
        // Hard retime: the clip really moved. Keep the pipeline lead the voice
        // already established — it is warm and that lead is still valid — and
        // just move the anchor to the new source position.
        voice.set_feed_anchor(
            static_cast<long long>(spec.source_frame),
            static_cast<long long>(spec.source_frame) + voice.feed_lead_frames());
        voice.clear_queued_output();
        voice.arm_fade_in(3);
        voice.set_clip_mapping(spec.timeline_start_frame,
                               spec.source_start_frame, spec.time_ratio);
        ++retimed;
    }
    // Enrolar SIN tocar las voces calientes: el mapa nuevo reusa exactamente
    // los mismos shared_ptr, así que las que ya sonaban conservan su pipeline y
    // su fase. Reconstruirlas es lo que desincronizaba el clic al transponer
    // (ver el contrato de esta clase en el cabecero).
    int enrolled = 0;
    if (!to_enroll.empty()) try {
        std::lock_guard build_lock(impl_->build_mutex);
        auto next = std::make_shared<VoiceMap>(*current);
        auto voices = build_voices_parallel(to_enroll, sources,
                                            impl_->sample_rate,
                                            impl_->channel_count,
                                            impl_->max_in_frames);
        for (std::size_t i = 0; i < to_enroll.size(); ++i) {
            if (!voices[i]) continue;
            (*next)[to_enroll[i]->clip_id] = std::move(voices[i]);
            ++enrolled;
            impl_->voices_built_total.fetch_add(1, std::memory_order_relaxed);
        }
        if (enrolled > 0) {
            impl_->publish_generation.fetch_add(1, std::memory_order_acq_rel);
            impl_->publish_from_control(
                std::shared_ptr<const VoiceMap>(std::move(next)));
            current = impl_->load_active();
        }
    } catch (...) {
        // Esta función es noexcept: si la reserva falla se queda el mapa
        // anterior. Peor caso, el silencio que ya había; nunca un terminate.
    }
    if (bungee_debug_enabled()) {
        lt_debug_log(
            "[BUNGEE] retime_existing live=%d playhead=%lld specs=%zu retimed=%d soft=%d missing=%d enrolled=%d active=%zu\n",
            live ? 1 : 0,
            static_cast<long long>(playhead), specs.size(),
            retimed, retimed_soft, missing, enrolled,
            current ? current->size() : 0);
    }
#else
    (void)session; (void)sources; (void)playhead;
#endif
}

std::shared_ptr<const PreparedVoiceMap>
BungeeVoiceManager::build_seek_voice_map(Frame target_frame,
                                          const Session& session,
                                          const SourceManager& sources) {
    if (!is_available()) return {};

#if LT_ENGINE_HAVE_BUNGEE
    if (impl_)
        impl_->publish_generation.fetch_add(1, std::memory_order_acq_rel);
    std::lock_guard build_lock(impl_->build_mutex);

    // Per Bungee issue #16: the recommended reset model is destroy + rebuild.
    // Build fresh voices for every audible clip at the seek target, but do not
    // publish them here. The caller owns the atomicity of clock seek + publish.
    const auto specs = enumerate_voices(session, sources, target_frame);

    auto next = std::make_shared<VoiceMap>();
    next->reserve(specs.size());

    // Build voices in parallel. Each voice is an isolated BungeePitchVoice
    // instance — Bungee itself is not thread-safe per-instance but instances
    // are independent. Warming used to dominate this call — the comment here
    // claimed ~150-200 ms — but that was while is_warm() never returned true
    // and every voice burned its whole frame budget. With convergence detection
    // the whole map now builds in 2.6 ms for one track and 5.7 ms for sixteen,
    // measured. The parallelism is kept because it is already written and
    // harmless, not because it is load-bearing. Reads from SourceManager are
    // thread-safe
    // (it serves a streaming background worker and concurrent renderers
    // already).
    const int sample_rate = impl_->sample_rate;
    const int channel_count = impl_->channel_count;
    const int max_in_frames = impl_->max_in_frames;

    struct BuildResult {
        std::shared_ptr<BungeePitchVoice> voice;  // null on failure
        Id clip_id;
        bool succeeded = false;
    };

    std::vector<BuildResult> results(specs.size());
    std::vector<std::thread> workers;
    workers.reserve(specs.size());
    for (std::size_t i = 0; i < specs.size(); ++i) {
        workers.emplace_back([&, i] {
            // Lower priority so 8 parallel Bungee FFT warms (~250ms each)
            // do NOT steal CPU from the audio thread. Without this the user
            // hears 50-200ms of silence at the moment of pitch change because
            // these 8 threads saturate the P-cores and the audio callback
            // misses its deadline.
#ifdef _WIN32
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
#elif defined(__APPLE__)
            pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0);
#elif defined(__linux__)
            setpriority(PRIO_PROCESS, 0, 10);
#endif
            lt::disable_denormals_for_current_thread();

            const auto& spec = specs[i];
            auto& result = results[i];
            result.clip_id = spec.clip_id;

            auto voice = std::make_shared<BungeePitchVoice>();
            if (!voice->configure(sample_rate, channel_count, max_in_frames))
                return;

            voice_priming::warm(*voice, sample_rate, channel_count, max_in_frames,
                                spec.time_ratio,
                                semitones_to_pitch_scale(spec.effective_semitones));
            const double pitch_scale = semitones_to_pitch_scale(spec.effective_semitones);
            const int latency_frames = static_cast<int>(voice->latency_frames());
            // The prefeed window may not be decoded yet the FIRST time a region's
            // warp is toggled on (its source hasn't been streamed into the block
            // cache). Do NOT abandon the voice in that case — publishing without
            // a voice for the clip makes render_path_stretched return silence, so
            // the region's tracks go mute until the user toggles warp again (by
            // then the cache is warm). Mirror rebuild_for_session's tolerant
            // policy instead: always install the voice; only the prefeed and the
            // fade length are conditional on the window being ready.
            const bool window_ready = ensure_seek_read_window_ready(
                sources, spec, max_in_frames,
                latency_frames, voice->preroll_frames());
            voice_priming::Alignment aligned{spec.source_frame,
                                  spec.source_frame + latency_frames};
            if (window_ready && spec.source) {
                aligned = voice_priming::align_on_source(
                    *voice, *spec.source, spec.source_frame,
                    channel_count, max_in_frames,
                    pitch_scale, spec.time_ratio);
            }
            // Which source frame the voice will emit next, and how far input
            // has been fed. The renderer derives every later read from the
            // timeline plus the lead those two numbers imply.
            voice->set_feed_anchor(static_cast<long long>(aligned.anchor),
                                   static_cast<long long>(aligned.fed_through));
            voice->set_clip_mapping(spec.timeline_start_frame,
                                    spec.source_start_frame, spec.time_ratio);
            // Prefed voice starts clean (fade 0); un-prefed voice masks its
            // warm-up silence with a short fade so the first blocks don't click.
            voice->arm_fade_in(window_ready ? 0 : 3);
            result.voice = std::move(voice);
            result.succeeded = true;
        });
    }
    for (auto& worker : workers)
        worker.join();

    // Phase 2: install successful voices into the map serially. Cheap (just
    // moves + atomic counter increments).
    int built = 0;
    for (auto& result : results) {
        if (!result.succeeded) continue;
        (*next)[result.clip_id] = std::move(result.voice);
        ++built;
        impl_->voices_built_total.fetch_add(1, std::memory_order_relaxed);
    }

    if (bungee_debug_enabled()) {
        lt_debug_log(
            "[BUNGEE] build_seek_voice_map target=%lld voices=%d built=%d\n",
            static_cast<long long>(target_frame),
            static_cast<int>(next->size()),
            built);
    }
    return std::shared_ptr<const VoiceMap>(std::move(next));
#else
    (void)target_frame; (void)session; (void)sources;
    return {};
#endif
}

bool BungeeVoiceManager::rebuild_for_seek_guarded(Frame target_frame,
                                                   const Session& session,
                                                   const SourceManager& sources,
                                                   std::uint64_t expected_generation) {
    if (!is_available()) return false;

#if LT_ENGINE_HAVE_BUNGEE
    std::lock_guard build_lock(impl_->build_mutex);
    impl_->rebuilds_for_seek.fetch_add(1, std::memory_order_relaxed);

    // Per Bungee issue #16: the recommended reset model is destroy + rebuild.
    // We unconditionally build fresh voices for every audible clip at the
    // seek target, primed to that exact source frame.
    const auto specs = enumerate_voices(session, sources, target_frame);

    auto next = std::make_shared<VoiceMap>();
    next->reserve(specs.size());

    int built = 0;
    for (const auto& spec : specs) {
        auto voice = std::make_shared<BungeePitchVoice>();
        if (!voice->configure(impl_->sample_rate,
                              impl_->channel_count,
                              impl_->max_in_frames)) {
            continue;
        }
        voice_priming::warm(*voice,
                            impl_->sample_rate, impl_->channel_count,
                            impl_->max_in_frames, spec.time_ratio,
                            semitones_to_pitch_scale(spec.effective_semitones));
        // Warming consumed the voice's initial fade window with zero
        // input. Prefeed target audio and discard Bungee's silence->audio
        // transition so the audio thread starts on an already-stable grain.
        const double pitch_scale = semitones_to_pitch_scale(spec.effective_semitones);
        const int latency_frames = static_cast<int>(voice->latency_frames());
        // Never abandon the voice when the prefeed window isn't decoded yet —
        // that leaves the clip without a Bungee voice and its region plays
        // silent until the source warms. Install the voice regardless; make
        // only the prefeed + fade length conditional. Same policy as
        // rebuild_for_session / build_seek_voice_map.
        const bool window_ready = ensure_seek_read_window_ready(
            sources, spec, impl_->max_in_frames,
            latency_frames, voice->preroll_frames());
        voice_priming::Alignment aligned{spec.source_frame,
                              spec.source_frame + latency_frames};
        if (window_ready && spec.source) {
            aligned = voice_priming::align_on_source(
                *voice, *spec.source, spec.source_frame,
                impl_->channel_count, impl_->max_in_frames,
                pitch_scale, spec.time_ratio);
        }
        voice->set_feed_anchor(static_cast<long long>(aligned.anchor),
                               static_cast<long long>(aligned.fed_through));
        voice->set_clip_mapping(spec.timeline_start_frame,
                                spec.source_start_frame, spec.time_ratio);
        // A prefed voice starts clean (mixer's seek de-click ramp covers the
        // boundary); an un-prefed voice masks its warm-up silence with a short
        // fade so the first blocks don't click.
        voice->arm_fade_in(window_ready ? 0 : 3);
        (*next)[spec.clip_id] = std::move(voice);
        ++built;
        impl_->voices_built_total.fetch_add(1, std::memory_order_relaxed);
    }

    const int active_count = static_cast<int>(next->size());
    if (expected_generation != 0
        && impl_->publish_generation.load(std::memory_order_acquire) != expected_generation) {
        if (bungee_debug_enabled()) {
            lt_debug_log(
                "[BUNGEE] discard_stale_rebuild_for_seek target=%lld expected_generation=%llu current_generation=%llu\n",
                static_cast<long long>(target_frame),
                static_cast<unsigned long long>(expected_generation),
                static_cast<unsigned long long>(
                    impl_->publish_generation.load(std::memory_order_acquire)));
        }
        return false;
    }
    impl_->publish_from_control(std::shared_ptr<const VoiceMap>(std::move(next)));
    if (bungee_debug_enabled()) {
        lt_debug_log(
            "[BUNGEE] rebuild_for_seek target=%lld active=%d built=%d\n",
            static_cast<long long>(target_frame), active_count, built);
    }
    return true;
#else
    (void)target_frame; (void)session; (void)sources;
    return false;
#endif
}

// Spawn the worker on first use. Single thread, runs at lowered priority
// so it never starves the audio callback during the ~600ms warm. Same
// reasoning as PrearmedJumpManager's worker — without this, transposes
// mid-playback caused 50-200ms audio dropouts on macOS for several
// seconds while the worker rebuilt voices in the background.
void BungeeVoiceManager::ensure_async_worker() {
#if LT_ENGINE_HAVE_BUNGEE
    std::lock_guard lock(impl_->worker_mutex);
    if (impl_->worker_thread.joinable() || impl_->worker_shutdown)
        return;
    impl_->worker_thread = std::thread([this] {
      #ifdef _WIN32
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
      #elif defined(__APPLE__)
        pthread_set_qos_class_self_np(QOS_CLASS_BACKGROUND, 0);
      #elif defined(__linux__)
        setpriority(PRIO_PROCESS, 0, 10);
      #endif
        lt::disable_denormals_for_current_thread();
        for (;;) {
            Impl::AsyncJob job;
            {
                std::unique_lock lk(impl_->worker_mutex);
                impl_->worker_cv.wait(lk, [this] {
                    return impl_->worker_shutdown || impl_->pending_job.has_value();
                });
                if (impl_->worker_shutdown) return;
                job = std::move(*impl_->pending_job);
                impl_->pending_job.reset();
            }
            if (!job.session || !job.sources) continue;
            if (job.enroll_only) {
                enroll_missing_voices(*job.session, *job.sources, job.target_frame);
                continue;
            }
            const bool published = rebuild_for_seek_guarded(
                job.target_frame, *job.session, *job.sources,
                job.expected_generation);
            if (published && job.standby)
                mark_standby(job.target_frame, job.standby_tag);
        }
    });
#endif
}

void BungeeVoiceManager::rebuild_for_seek_async(Frame target_frame,
                                                 const Session& session,
                                                 const SourceManager& sources) {
    if (!is_available()) return;
#if !LT_ENGINE_HAVE_BUNGEE
    (void)target_frame; (void)session; (void)sources;
#else
    {
        std::lock_guard lock(impl_->worker_mutex);
        // Latest-wins: overwrite any pending job rather than queueing.
        impl_->pending_job = Impl::AsyncJob{
            target_frame,
            std::make_shared<const Session>(session),
            &sources,
            impl_->publish_generation.load(std::memory_order_acquire),
        };
    }
    ensure_async_worker();
    impl_->worker_cv.notify_one();
    if (bungee_debug_enabled()) {
        lt_debug_log(
            "[BUNGEE] rebuild_for_seek_async target=%lld scheduled\n",
            static_cast<long long>(target_frame));
    }
#endif
}

void BungeeVoiceManager::prepare_standby_async(Frame frame,
                                                const Session& session,
                                                const SourceManager& sources,
                                                std::uint64_t tag) {
    if (!is_available()) return;
#if !LT_ENGINE_HAVE_BUNGEE
    (void)frame; (void)session; (void)sources; (void)tag;
#else
    {
        std::lock_guard lock(impl_->worker_mutex);
        Impl::AsyncJob job;
        job.target_frame = frame;
        job.session = std::make_shared<const Session>(session);
        job.sources = &sources;
        job.expected_generation = impl_->publish_generation.load(std::memory_order_acquire);
        job.standby = true;
        job.standby_tag = tag;
        impl_->pending_job = std::move(job);
    }
    ensure_async_worker();
    impl_->worker_cv.notify_one();
#endif
}

void BungeeVoiceManager::mark_standby(Frame frame, std::uint64_t tag) noexcept {
    if (!impl_) return;
    impl_->standby_frame.store(frame, std::memory_order_relaxed);
    impl_->standby_tag.store(tag, std::memory_order_relaxed);
    impl_->standby_generation.store(
        impl_->publish_generation.load(std::memory_order_acquire),
        std::memory_order_release);
}

std::optional<Frame> BungeeVoiceManager::standby_frame(std::uint64_t tag) const noexcept {
    if (!impl_) return std::nullopt;
    const Frame frame = impl_->standby_frame.load(std::memory_order_relaxed);
    if (!standby_ready(frame, tag)) return std::nullopt;
    return frame;
}

bool BungeeVoiceManager::standby_ready(Frame frame, std::uint64_t tag) const noexcept {
    if (!impl_ || frame < 0) return false;
    return impl_->standby_generation.load(std::memory_order_acquire)
               == impl_->publish_generation.load(std::memory_order_acquire)
        && impl_->standby_frame.load(std::memory_order_relaxed) == frame
        && impl_->standby_tag.load(std::memory_order_relaxed) == tag;
}

void BungeeVoiceManager::clear() {
    if (!impl_) return;
    impl_->publish_generation.fetch_add(1, std::memory_order_acq_rel);
    std::lock_guard build_lock(impl_->build_mutex);
    impl_->publish_from_control(impl_->empty);
}

void BungeeVoiceManager::swap_in_prepared_voices(PreparedVoiceMap prepared_voices) {
    if (!impl_) return;
#if !LT_ENGINE_HAVE_BUNGEE
    (void)prepared_voices;
    return;
#else
    if (!impl_->prepared) return;
    std::lock_guard build_lock(impl_->build_mutex);
    auto next = build_prepared_voice_map(std::move(prepared_voices));
    if (!next) return;

    const int active_count = static_cast<int>(next->size());
    impl_->publish_generation.fetch_add(1, std::memory_order_acq_rel);
    impl_->publish_from_control(std::move(next));
    impl_->rebuilds_for_seek.fetch_add(1, std::memory_order_relaxed);
    if (bungee_debug_enabled()) {
        lt_debug_log(
            "[BUNGEE] swap_in_prepared_voices active=%d (prearmed)\n",
            active_count);
    }
#endif
}

std::shared_ptr<const PreparedVoiceMap>
BungeeVoiceManager::build_prepared_voice_map(PreparedVoiceMap prepared_voices) const {
    if (!impl_) return {};
#if !LT_ENGINE_HAVE_BUNGEE
    (void)prepared_voices;
    return {};
#else
    if (!impl_->prepared) return {};
    auto next = std::make_shared<VoiceMap>();
    next->reserve(prepared_voices.size());
    for (auto& kv : prepared_voices) {
        if (kv.second) next->emplace(kv.first, std::move(kv.second));
    }
    return next;
#endif
}

void BungeeVoiceManager::enroll_missing_voices(const Session& session,
                                               const SourceManager& sources,
                                               Frame playhead) noexcept {
    if (!is_available()) return;
#if !LT_ENGINE_HAVE_BUNGEE
    (void)session; (void)sources; (void)playhead;
#else
    int enrolled = 0;
    try {
        std::lock_guard build_lock(impl_->build_mutex);
        const auto specs = enumerate_voices(session, sources, playhead);
        const auto current = impl_->load_active();
        std::vector<const VoiceSpec*> to_enroll;
        for (const auto& spec : specs) {
            auto it = current ? current->find(spec.clip_id) : VoiceMap::const_iterator{};
            if (!current || it == current->end() || !it->second)
                to_enroll.push_back(&spec);
        }
        if (to_enroll.empty()) return;

        auto voices = build_voices_parallel(to_enroll, sources,
                                            impl_->sample_rate,
                                            impl_->channel_count,
                                            impl_->max_in_frames);
        // The audio thread publishes prepared maps without build_mutex, so a
        // scheduled jump may have replaced `current` while we built. Merge onto
        // whatever is live and only install if it is still the one we read;
        // a clip the newer map already covers keeps the newer voice.
        for (;;) {
            auto live = impl_->load_active();
            auto next = live ? std::make_shared<VoiceMap>(*live)
                             : std::make_shared<VoiceMap>();
            int added = 0;
            for (std::size_t i = 0; i < to_enroll.size(); ++i) {
                if (!voices[i]) continue;
                auto& slot = (*next)[to_enroll[i]->clip_id];
                if (slot) continue;
                slot = voices[i];
                ++added;
            }
            if (added == 0) break;
            if (impl_->publish_from_control_if(
                    live, std::shared_ptr<const VoiceMap>(std::move(next)))) {
                enrolled = added;
                impl_->voices_built_total.fetch_add(
                    static_cast<std::uint64_t>(added), std::memory_order_relaxed);
                break;
            }
        }
    } catch (...) {
        // noexcept: if anything fails the map stays as it was — the silence
        // this exists to fix, never a terminate.
    }
    if (bungee_debug_enabled()) {
        lt_debug_log(
            "[BUNGEE] enroll_missing_voices playhead=%lld enrolled=%d\n",
            static_cast<long long>(playhead), enrolled);
    }
#endif
}

void BungeeVoiceManager::enroll_missing_voices_async(Frame playhead,
                                                     const Session& session,
                                                     const SourceManager& sources) {
    if (!is_available()) return;
#if !LT_ENGINE_HAVE_BUNGEE
    (void)playhead; (void)session; (void)sources;
#else
    {
        std::lock_guard lock(impl_->worker_mutex);
        // A pending full rebuild already builds every voice; replacing it with
        // an enroll would lose its re-priming at the seek target.
        if (impl_->pending_job && !impl_->pending_job->enroll_only)
            return;
        impl_->pending_job = Impl::AsyncJob{
            playhead,
            std::make_shared<const Session>(session),
            &sources,
            0,
            /*enroll_only=*/true,
        };
    }
    ensure_async_worker();
    impl_->worker_cv.notify_one();
#endif
}

void BungeeVoiceManager::publish_prepared_voice_map_realtime(
    std::shared_ptr<const PreparedVoiceMap> prepared_voices) noexcept {
    if (!impl_ || !prepared_voices) return;
#if !LT_ENGINE_HAVE_BUNGEE
    (void)prepared_voices;
    return;
#else
    if (!impl_->prepared) return;
    impl_->publish_generation.fetch_add(1, std::memory_order_acq_rel);
    // Store desnudo, sin retirar el saliente: esto lo llama el HILO DE AUDIO
    // (mixer.cpp, camino del salto prearmado) y publish_from_control hace
    // push_back. Ver la nota de "lo que este paso NO cierra" en la bitácora:
    // el mapa saliente puede morir aquí, y el contador
    // voices_destroyed_on_audio_thread está para medirlo en vez de suponerlo.
    impl_->store_active(std::move(prepared_voices));
    impl_->rebuilds_for_seek.fetch_add(1, std::memory_order_relaxed);
#endif
}

// ─── Audio-thread lookup ─────────────────────────────────────────────────

void BungeeVoiceManager::publish_empty_voice_map_realtime() noexcept {
    if (!impl_) return;
#if LT_ENGINE_HAVE_BUNGEE
    if (!impl_->prepared) return;
    impl_->publish_generation.fetch_add(1, std::memory_order_acq_rel);
    impl_->store_active(impl_->empty);   // ver arriba
#endif
}

std::shared_ptr<BungeePitchVoice> BungeeVoiceManager::voice_for_shared(const Id& clip_id) noexcept {
    if (!impl_) return nullptr;
    auto snapshot = impl_->load_active();
    if (!snapshot) {
        impl_->voice_lookups_miss.fetch_add(1, std::memory_order_relaxed);
        return {};
    }
    auto it = snapshot->find(clip_id);
    if (it == snapshot->end()) {
        impl_->voice_lookups_miss.fetch_add(1, std::memory_order_relaxed);
        return {};
    }
    impl_->voice_lookups_hit.fetch_add(1, std::memory_order_relaxed);
    return it->second;
}

BungeePitchVoice* BungeeVoiceManager::voice_for(const Id& clip_id) noexcept {
    return voice_for_shared(clip_id).get();
}

BungeeVoiceManagerDiagnostics BungeeVoiceManager::diagnostics() const noexcept {
    BungeeVoiceManagerDiagnostics d;
    if (!impl_) return d;
    auto snapshot = impl_->load_active();
    d.active_voice_count   = snapshot ? static_cast<int>(snapshot->size()) : 0;
    d.voices_built_total   = impl_->voices_built_total.load(std::memory_order_relaxed);
    d.rebuilds_for_session = impl_->rebuilds_for_session.load(std::memory_order_relaxed);
    d.rebuilds_for_seek    = impl_->rebuilds_for_seek.load(std::memory_order_relaxed);
    d.voice_lookups_hit    = impl_->voice_lookups_hit.load(std::memory_order_relaxed);
    d.voice_lookups_miss   = impl_->voice_lookups_miss.load(std::memory_order_relaxed);
    d.voices_destroyed_on_audio_thread =
        BungeePitchVoice::destroyed_on_audio_thread_count();
    return d;
}

} // namespace lt
