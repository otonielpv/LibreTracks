#pragma once

#include <lt_engine/core/types.h>
#include <lt_engine/core/snapshot.h>
#include <lt_engine/session/session.h>
#include <lt_engine/sources/source_manager.h>
#include <lt_engine/render/track_renderer.h>
#include <lt_engine/render/fade_processor.h>
#include <lt_engine/render/metronome_renderer.h>
#include <lt_engine/render/voice_guide_renderer.h>
#include <lt_engine/render/pad_renderer.h>
#include <lt_engine/render/sample_bank.h>
#include <lt_engine/render/loop_renderer.h>
#include <lt_engine/render/cue_preview.h>
#include <lt_engine/render/one_shot_renderer.h>
#include <lt_engine/render/render_thread_pool.h>
#include <lt_engine/render/rt_publisher.h>
#include <lt_engine/render/track_eq.h>
#include <lt_engine/render/spectrum_analyzer.h>
#include <lt_engine/devices/audio_device_manager.h>
#include <lt_engine/transport/transport_clock.h>
#include <lt_engine/transport/audio_clock_stamp.h>
#include <lt_engine/render/pilot_tone.h>
#include <lt_engine/scheduler/jump_scheduler.h>
#include <array>
#include <atomic>
#include <cstdlib>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <mutex>
#include <lt_engine/devices/device_channel_layout.h>
#include <vector>

namespace lt {

// Punto de medida del vumetro de PISTA (y de carpeta). Ajuste global de la app
// (CmdSetTrackMeterMode). El master no cambia nunca.
//
//   PostFader (por defecto, como Ableton): lo que la pista manda a la mezcla
//     tras su paneo, su volumen, su mute y el solo (una pista muteada o
//     silenciada por el solo de otra marca 0). La ganancia y el mute de las
//     CARPETAS padre NO entran en el medidor de la pista: igual que en
//     Ableton/Reaper/Logic, el fader del grupo va despues y se ve en el medidor
//     del grupo. El medidor de carpeta si lleva su propio fader (y los de sus
//     carpetas padre).
//   PostPan: post-paneo, pre-fader (no lo mueven volumen, mute ni solo).
//   PreFader: la entrada cruda de la pista, lo que entregan sus clips, antes
//     de suma a mono, paneo y volumen.
enum class TrackMeterMode : int { PostFader = 0, PostPan = 1, PreFader = 2 };

// ---------------------------------------------------------------------------
// Mixer — JUCE AudioRenderCallback implementation.
//
// Owns a TrackRenderer per track and mixes all tracks to stereo output.
// Realtime-safe: no allocations, no locks in render().
// ---------------------------------------------------------------------------
class Mixer : public AudioRenderCallback {
public:
    Mixer(const Session*       session,
          const SourceManager* sources,
          TransportClock*      clock,
          JumpScheduler*       scheduler);

    Mixer(std::shared_ptr<const Session> session,
          const SourceManager* sources,
          TransportClock* clock,
          JumpScheduler* scheduler);

    // Called by the JUCE audio thread.
    void set_active_output_channels(const std::vector<int>& channels) noexcept override;
    // Physical outputs of the Master and Monitor buses (CmdSetBusOutputs).
    // Control thread; applied between blocks without reopening the device.
    void set_bus_outputs(device_layout::BusOutputPair master,
                         device_layout::BusOutputPair monitor) noexcept;
    void set_block_host_time_ns(std::uint64_t host_time_ns) noexcept override {
        block_host_time_ns_ = host_time_ns;
    }
    // Where render() publishes (instant, frame) at the top of every block.
    // Set once before the device opens; null = no stamps.
    void set_audio_clock_stamp(AudioClockStamp* stamp) noexcept { audio_clock_stamp_ = stamp; }
    // Redundancy pilot tone (step 08): configured from the control thread,
    // written by render() after the final mix.
    PilotTone& pilot_tone() noexcept { return pilot_tone_; }
    const PilotTone& pilot_tone() const noexcept { return pilot_tone_; }
    void render(float** output_channels,
                int     num_channels,
                int     num_frames,
                double  sample_rate) noexcept override;

    // Called from command thread to update track gain/mute/solo atomically.
    // Changes take effect at the next render block.
    void set_track_gain(const Id& track_id, Gain gain);
    void set_track_pan(const Id& track_id, float pan);
    void set_track_mute(const Id& track_id, bool mute);
    void set_track_solo(const Id& track_id, bool solo);
    // EQ de la pista (plan track-eq, D5/D8). Vacío = quitar el EQ. Hilo de
    // comandos: publica una tabla nueva; el hilo de audio la recoge en el
    // siguiente bloque y suaviza hacia ella.
    // `smoothing_ms` > 0: el cambio se recorre en ese tiempo (rampa de cue).
    void set_track_eq(const Id& track_id, const std::optional<TrackEqParams>& eq,
                      double smoothing_ms = 0.0);
    // EQ de máster de una canción (plan track-eq-2, E10), por id de región.
    // Hilo de comandos, como set_track_eq: publica una tabla nueva.
    void set_song_master_eq(const Id& region_id, const std::optional<TrackEqParams>& eq);
    // Vuelve a tomar de la sesión el EQ de las pistas de `song_id`, por encima
    // del valor en vivo. Lo usa UpsertSongTracks, que es la foto del modelo.
    void sync_track_eqs_from_song(const Id& song_id);
    // EQ publicado para una pista (diagnóstico y tests). Hilo de comandos.
    std::optional<TrackEqParams> track_eq_for_test(const Id& track_id) const;
    // RTA del editor de EQ: qué pista se copia a la toma (vacío = ninguna, y
    // entonces no se copia nada). La toma la lee cualquier hilo no de audio.
    void set_analyzer_track(const Id& track_id) noexcept;
    const AnalyzerTap& analyzer_tap() const noexcept { return analyzer_tap_; }
    // from_gain < 0: ramp from the current gain. >= 0: start the ramp there
    // (only the latest request per block is applied, so "jump to 0, then ramp
    // up" has to travel as one request).
    void start_master_fade(float target_gain, double duration_seconds,
                           float from_gain = -1.0f) noexcept;
    // Pause the transport by itself on the frame where a song (region) ends.
    // Command thread; read by the audio thread at the top of each block.
    void set_pause_at_song_end(bool enabled) noexcept;
    // "Vamp between songs": the transport pauses on the frame a song ends on
    // (as with pause at song end), but the click keeps going at that song's
    // tempo and meter, and a pad that stops with the transport stays on, until
    // the next Play or end_song_gap_vamp() (a user Pause/Stop). Command thread.
    void set_song_gap_vamp(bool enabled) noexcept;
    void end_song_gap_vamp() noexcept;
    // Punto de medida de los vumetros de pista y carpeta (ver TrackMeterMode).
    // Hebra de control; el hilo de audio lo lee una vez por bloque.
    void set_track_meter_mode(TrackMeterMode mode) noexcept;
    TrackMeterMode track_meter_mode() const noexcept;
    bool song_gap_vamp_active() const noexcept;
    // preserve_realtime_state=true: keep existing gain/pan/mute/solo atomics for known tracks
    //   (used for session pointer swaps during transpose/region changes — slider state survives).
    // preserve_realtime_state=false: always load values from session
    //   (used after LoadSession — the session IS the source of truth for mixer values).
    void set_session(std::shared_ptr<const Session> session, bool preserve_realtime_state = true);
    // Atomic-only swap: replace the active session pointer without
    // rebuilding control slots or resizing renderer scratch. Use for
    // changes that only affect per-block reads (e.g. warp source BPM,
    // tempo edits) — anything that adds/removes tracks or changes their
    // identity needs the full set_session() path.
    void swap_session_atomic(std::shared_ptr<const Session> session) noexcept;
    void set_bungee_voice_manager(class BungeeVoiceManager* mgr) noexcept;
    void clear_session();
    void prepare_render_resources(int max_block_frames) noexcept;

    // Pool de render (paso 08). Solo desde la HEBRA DE CONTROL, nunca durante
    // un bloque. threads <= 1 deja el camino serie exacto de siempre.
    void set_render_thread_count(int threads);
    RenderThreadPoolDiagnostics render_pool_diagnostics() const noexcept;
#if defined(LT_ENGINE_BENCHMARK_HOOKS)
    void set_render_parallel_threshold_for_benchmark(int count) noexcept {
        render_parallel_threshold_for_benchmark_ = count;
    }
#endif
    void trigger_crossfade() noexcept;
    // Plan crossfade (paso 05, D14): modo reducido de la ventana entre
    // canciones. Distinto de trigger_crossfade (el fundido de salto). Seguro
    // desde cualquier hilo; el cableado a la interfaz es del paso 09.
    void set_crossfade_short(bool enabled) noexcept {
        crossfade_short_.store(enabled, std::memory_order_relaxed);
    }
    bool crossfade_short() const noexcept {
        return crossfade_short_.load(std::memory_order_relaxed);
    }
    bool crossfade_solo_in() const noexcept {
        return crossfade_solo_in_.load(std::memory_order_relaxed);
    }
    void set_metronome_config(const MetronomeConfig& config);
    void set_metronome_enabled(bool enabled);
    void set_metronome_volume(float volume);
    MetronomeDiagnostics metronome_diagnostics() const;

    void set_voice_guide_config(const VoiceGuideConfig& config);
    void set_voice_guide_enabled(bool enabled);
    void set_voice_guide_clip_bank(std::shared_ptr<const VoiceGuideClipBank> bank) noexcept;
    /// Free, on the control thread, the voice banks that stopped sounding.
    void collect_retired_voice_banks() { voice_guide_.collect_retired(); }
    VoiceGuideDiagnostics voice_guide_diagnostics() const;
    CuePreviewPlayer& cue_preview() noexcept { return cue_preview_; }

    void set_pad_config(const PadConfig& config);
    void set_pad_enabled(bool enabled);
    void set_pad_transport_gate(bool open);
    void set_pad_volume(float volume);
    void set_pad_clip(std::shared_ptr<const PadClip> clip) noexcept;
    /// Free, on the control thread, the pad clips that stopped sounding.
    void collect_retired_pad_clips() { pad_.collect_retired(); }
    PadDiagnostics pad_diagnostics() const;

    // Banco de muestras de loops y one shots (plan drum-loops). Se carga y
    // recolecta desde el hilo de comandos; los renderers lo leen por bloque.
    SampleBank& sample_bank() noexcept { return sample_bank_; }
    const SampleBank& sample_bank() const noexcept { return sample_bank_; }
    // Loops de batería (plan drum-loops, paso 03): suenan con o sin
    // transporte, renderizados una vez por callback como los pads.
    LoopRenderer& loop_renderer() noexcept { return loop_; }
    const LoopRenderer& loop_renderer() const noexcept { return loop_; }
    // One shots (paso 04): disparo rápido por cola SPSC.
    OneShotRenderer& one_shot_renderer() noexcept { return one_shots_; }
    const OneShotRenderer& one_shot_renderer() const noexcept { return one_shots_; }
    // Build the voice-guide announce target from the next pending scheduled jump
    // (so the destination section is spoken before the jump fires). Empty target
    // when no announceable jump is pending.
    VoiceGuideTarget announceable_jump_target(const Session* session) const noexcept;

    // Meter read (from UI thread — relaxed atomic).
    MeterValues meters() const noexcept;

#if LT_ENGINE_ENABLE_E2E_CAPTURE
    // Compiled only into the WebDriver E2E binary.
    std::size_t capture_output_samples(std::vector<float>& out,
                                       int& sample_rate_out) const;
#endif
    std::vector<TrackMeterValues> track_meters() const;
    std::vector<RegionMeterValues> region_meters() const;

    // Diagnostic counters.
    int    callback_count()          const noexcept;
    double callback_duration_ms()    const noexcept;
    double callback_duration_max_ms() const noexcept;
    // Smoothed audio-thread load as a % of the per-buffer time budget
    // (Ableton's transport CPU meter; >100% means dropouts).
    double callback_load_percent()   const noexcept;
    // Read-and-reset the worst callback duration; lets a periodic diagnostic
    // report the peak per window instead of the stuck session-wide maximum.
    double take_callback_duration_max_ms() noexcept {
        return callback_duration_max_ms_.exchange(0.0, std::memory_order_relaxed);
    }
    std::uint64_t callback_over_budget_count() const noexcept;
    std::uint64_t callback_deadline_miss_count() const noexcept;
    std::uint64_t rendered_track_count() const noexcept;
    std::uint64_t skipped_track_count() const noexcept;
    // Track blocks that came out of the renderer with NaN/Inf and were
    // silenced. Should stay 0; anything else is a DSP bug worth a report.
    std::uint64_t non_finite_track_blocks() const noexcept;
    std::uint64_t scheduled_jump_executed_count() const noexcept;
    // Times render() paused the transport at a song end (set_pause_at_song_end).
    std::uint64_t song_end_pause_count() const noexcept;

    // Called from the control thread to check if a scheduled jump executed inside the audio
    // callback since the last call. Returns the target frame if one did, or -1 otherwise.
    // The control thread must then call prepare_for_transport_discontinuity for that frame.
    // This is the mechanism that ensures pitch streams are primed before a scheduled jump
    // becomes audible — the jump fires in the audio callback (atomic clock seek + crossfade),
    // and the control thread repairs pitch alignment immediately after.
    Frame take_pending_scheduled_jump() noexcept;

    // Sentinel returned by take_pending_scheduled_jump() when no jump is pending.
    static constexpr Frame kNoJumpPending = -1;

    // Same handshake for a PREPARED scheduled jump: its voice set only covers
    // the clips audible at the target, so the control thread must enroll the
    // ones that start later (BungeeVoiceManager::enroll_missing_voices) or they
    // play silent when the playhead reaches them. kNoJumpPending if none.
    Frame take_pending_prepared_jump() noexcept;

#if defined(LT_ENGINE_TEST_HOOKS)
    // Test-only latch: exercise the render fallback used while rebuilding the
    // control table. Never enabled in shipped engine targets.
    void force_control_count_zero_for_test() noexcept;
    std::uint64_t take_control_index_lookup_count_for_test() noexcept {
        return control_index_lookup_count_.exchange(0, std::memory_order_relaxed);
    }
    void accumulate_folder_meter_for_test(int meter_index, float value) noexcept;
    float folder_meter_peak_for_test(int meter_index) const noexcept;
    static std::pair<int, int> route_channels_for_test(std::string_view route,
                                                       int available_channels,
                                                       const int* active_channels,
                                                       int active_count) noexcept;
#endif

private:
    // std::atomic<shared_ptr> (C++20) instead of the free atomic_load/store
    // helpers: on MSVC the free helpers share a GLOBAL spinlock pool that
    // priority-inverts the audio thread against the control thread's session
    // swaps during import. See microsoft/STL#86 and the matching note in
    // source_manager.h. The audio thread loads session_ every render block.
    // GCC 11/libstdc++ and Apple libc++ in CI reject std::atomic<shared_ptr>,
    // so non-MSVC builds use the standard shared_ptr atomic free functions via
    // the helpers below.
#if !defined(_MSC_VER)
    std::shared_ptr<const Session> session_;
#else
    std::atomic<std::shared_ptr<const Session>> session_;
#endif
    // Sessions replaced while the audio thread may still hold its per-block
    // copy. Without this, a swap landing mid-callback left the callback with
    // the last reference, and the whole Session (songs, tracks, clips, ids)
    // was freed on the audio thread. Control thread only; swept on each swap.
    std::mutex                                  retired_sessions_mtx_;
    std::vector<std::shared_ptr<const Session>> retired_sessions_;
    const SourceManager* sources_;
    TransportClock*      clock_;
    JumpScheduler*       scheduler_;
    AudioClockStamp*     audio_clock_stamp_ = nullptr;
    PilotTone            pilot_tone_;
    // Audio thread only: the driver instant handed in before this block.
    std::uint64_t        block_host_time_ns_ = 0;
    class BungeeVoiceManager* bungee_voices_ = nullptr;

    // Physical device channel for each dense callback slot. JUCE/ASIO packs
    // enabled outputs, so {12,13,14,15} arrives at render() as four buffers.
    // The control side publishes atoms; the audio thread snapshots them once
    // per block without allocating or locking.
    static constexpr int kMaxOutputChannels = 64;
    std::array<std::atomic<int>, kMaxOutputChannels> active_output_channels_{};
    // Device callback channel behind each mixer slot: slots 0/1 are always the
    // Master and 2/3 the Monitor, whatever outputs the user gave them.
    std::array<std::atomic<int>, kMaxOutputChannels> active_slot_sources_{};
    std::array<float*, kMaxOutputChannels> render_slot_buffers_{};
    // Inputs of the slot order. Never touched by the audio thread.
    std::mutex output_layout_mutex_;
    std::vector<int> device_output_channels_;
    device_layout::BusOutputPair master_output_;
    device_layout::BusOutputPair monitor_output_;
    void publish_output_layout_locked() noexcept;
    std::atomic<int> active_output_channel_count_{0};
    std::array<int, kMaxOutputChannels> render_output_channels_{};
    int render_output_channel_count_ = 0;

    // Per-track renderer pool (one per track). Grown on the CONTROL thread only
    // (prepare_render_resources, called from set_session and the constructor),
    // never in render(). The audio thread bounds its loops by renderer_count_,
    // which is published with release after the pool is fully grown+prepared, so
    // it never indexes a slot that doesn't exist or isn't scratch-allocated.
    //
    // This used to be a std::array<TrackRenderer, 64> and the render loops were
    // bounded by that 64. Sessions with more than 64 tracks in one song had
    // track 65+ silently skipped (no audio at all, while its mixer controls
    // still responded because those live in controls_, capped separately at
    // kMaxControlSlots). Track count is now limited only by memory/CPU.
    // Heap-boxed: TrackRenderer owns a BlockCache (mutex + atomics) so it is
    // neither copyable nor movable, and growing a vector of them by value would
    // have to relocate the live ones. With unique_ptr the growth only moves
    // pointers, so a renderer the audio thread is mid-render on never moves.
    static constexpr int kInitialTrackCapacity = 64;
    std::vector<std::unique_ptr<TrackRenderer>> renderers_;
    std::atomic<int> renderer_count_{0};
    // Growing the per-track pools (renderers_, track_buses_, track_meters_,
    // track_block_state_, controls_) reallocates their arrays of pointers, and
    // the render loops reach some of them without going through
    // renderer_count_ / control_count_ (meters, the renderer->slot maps). A
    // zero count is therefore not enough: while pool_resizing_ is set render()
    // outputs silence without touching any pool, and the control thread waits
    // for renders_in_flight_ (the render() calls already past that check) to
    // drain before it reallocates. Play reported the crash this prevents
    // (SIGSEGV in the phase-A job, 1.16); tests/test_mixer_grow_during_render.
    std::atomic<int> renders_in_flight_{0};
    std::atomic<bool> pool_resizing_{false};
    // Control thread: raises pool_resizing_ and waits for the renders in
    // flight. False if one is still running after 500 ms (pool_resizing_ is
    // left set; end_pool_resize() clears it either way).
    bool begin_pool_resize() noexcept;
    void end_pool_resize() noexcept;

    // Per-track mix overrides (command thread writes, audio thread reads).
    struct TrackControlState {
        Id track_id;
        Id parent_track_id;
        int parent_control_index = -1;     // index into controls_[], -1 = no parent
        int route_left_channel = 0;
        int route_right_channel = -1;
        bool is_folder = false;
        std::atomic<float> gain{1.0f};
        std::atomic<float> pan{0.0f};
        std::atomic<bool>  mute{false};
        std::atomic<bool>  solo{false};
        float current_gain = 1.0f;
        float current_pan = 0.0f;
        float current_mute_gain = 1.0f;
        float current_solo_gain = 1.0f;
        bool initialized = false;
    };
    // Control slots cover every track of every song in the session, so a set of
    // songs with many tracks each used to exhaust the old fixed 256 and leave
    // the surplus tracks without gain/pan/mute/solo. Grown on the control thread
    // in rebuild_control_slots while control_count_ is 0 (audio thread is then
    // reading fallback_control_), so the growth never races a live scan.
    static constexpr int kInitialControlSlots = 256;
    static constexpr int kMaxFolderDepth  = 8;
    std::vector<std::unique_ptr<TrackControlState>> controls_;
    std::atomic<int> control_count_{0};
    TrackControlState fallback_control_;

    // Immutable lookup tables published with control_count_: flattened by
    // song, then track.  The audio thread uses these in the normal path;
    // string lookup remains only for the rebuild fallback window.
    std::vector<int> control_slot_for_renderer_;
    std::vector<std::array<int, kMaxFolderDepth>> ancestor_meter_indices_for_renderer_;
    std::vector<int> renderer_song_offsets_;

    // Compute effective (folder-chained) controls for a track slot.
    // Must only be called from the audio thread.
    struct EffectiveControls {
        float target_gain;
        float target_pan;
        bool  target_muted;
        float target_solo_gain;
    };
    EffectiveControls compute_effective_controls(int slot_index, bool solo_active) const noexcept;

    // Same computation for a track with no control slot, walking the parent
    // chain in the session instead of the slot table. Folder gain/pan/mute and
    // inherited solo eligibility must survive the fallback path.
    EffectiveControls effective_controls_from_session(const Song& song,
                                                      const Track& track,
                                                      bool solo_active) const noexcept;

    // Solo eligibility: true if track or any ancestor is soloed, or no solo is active at all.
    bool is_solo_eligible(int slot_index) const noexcept;

    // Stereo mix bus (reused each block, fixed size).
    static constexpr int kMaxBlockFrames = 4096;

    // ── Buses de mezcla POR PISTA ───────────────────────────────────────────
    //
    // Antes había un único bus (`mix_l_`/`mix_r_`) que se reutilizaba pista a
    // pista. Era *el* punto de serialización del render: dos pistas no pueden
    // calcularse a la vez si escriben en el mismo sitio.
    //
    // Con un bus por ranura, el bucle se parte en dos fases:
    //
    //   FASE A  por pista: limpiar su bus, renderizar dentro, medir sus picos.
    //           Independiente entre pistas. Es la que repartirá el paso 08.
    //   FASE B  reducción: ganancia, pan, routing, medidores de carpeta y
    //           acumulación en la salida. Se queda siempre en el director y
    //           recorre las ranuras EN ORDEN ASCENDENTE.
    //
    // El orden de la fase B no es un detalle de implementación, es el contrato
    // de bit-exactitud del plan (docs/plans/completed/audio-thread-parallelism/
    // 07-buses-de-mezcla-por-pista.md): la suma de flotantes no es asociativa,
    // así que sumar en orden de ranura hace que la salida NO dependa de cuántos
    // hilos la calculen. Sin eso, el test de equivalencia serie-vs-paralelo del
    // paso 08 sería imposible de escribir y cada usuario oiría un audio
    // ligeramente distinto según su CPU.
    //
    // Coste: 2 canales x max_block_frames x 4 B por ranura. Es el mismo orden
    // que los scratch que TrackRenderer ya reserva por ranura (6x block), así
    // que no cambia la clase de consumo del render.
    struct TrackBusSlot {
        std::vector<float> left;
        std::vector<float> right;
        // EQ de la pista que ocupa esta ranura (plan track-eq, D4). Solo lo
        // toca el hilo que renderiza la ranura en la fase A. La identidad de la
        // pista se sigue por el hash de su id: si la ranura pasa a otra pista,
        // el EQ salta a la suya sin fundido ni estado heredado.
        TrackEq eq;
        const Track*  eq_track = nullptr;
        std::size_t   eq_id_hash = 0;
        std::uint64_t eq_table_version = 0;
        double        eq_sample_rate = 0.0;
        bool          eq_was_silent = false;
    };
    std::vector<std::unique_ptr<TrackBusSlot>> track_buses_;

    // Lo que la fase A calcula y la fase B consume. Un valor por ranura.
    struct TrackBlockState {
        bool  rendered = false;   // false ⇒ la fase B se salta esta ranura
        float start_gain = 0.f, end_gain = 0.f;
        float start_pan = 0.f, end_pan = 0.f;
        float start_mute_gain = 0.f, end_mute_gain = 0.f;
        float start_solo_gain = 0.f, end_solo_gain = 0.f;
        // Lo que marca el medidor de la pista (segun TrackMeterMode); las
        // carpetas acumulan esto.
        float meter_peak_l = 0.f, meter_peak_r = 0.f;
        float meter_rms_l = 0.f, meter_rms_r = 0.f;
        int   left_channel = 0, right_channel = -1;
        const Track* track = nullptr;
        std::size_t  map_index = 0;
        bool         has_ancestor_map = false;
        // Modo de medida con el que se midio este bloque: las carpetas lo
        // siguen (en PostFader aplican su propio fader).
        TrackMeterMode meter_mode = TrackMeterMode::PostFader;
        // Carpeta con EQ (plan track-eq-2, E9). Solo en ranuras de carpeta:
        // `folder_eq_active` = su EQ suena este bloque (lo decide la fase A);
        // `folder_bus_used` = alguna hija sumo en su bus; los canales son los
        // de la salida que heredan sus hijas (los de la primera que suma).
        bool folder_eq_active = false;
        bool folder_bus_used = false;
        int  folder_left_channel = 0, folder_right_channel = -1;
    };
    std::vector<TrackBlockState> track_block_state_;

    // ── EQ por pista (plan track-eq, D5) ────────────────────────────────────
    // Tabla inmutable {pista -> parámetros} que publica el hilo de comandos con
    // RtPublisher (swap atómico + puntero de peligro; lo retirado se libera en
    // el hilo de comandos). El director la adquiere una vez por bloque antes de
    // la fase A y la suelta al terminarla; las ranuras solo releen su entrada
    // cuando cambia `version`.
    struct TrackEqEntry {
        Id track_id;
        std::optional<TrackEqParams> params;
        // Duración del recorrido hacia `params` (plan track-eq-2, E4); 0 = el
        // suavizado corto por defecto. Solo cuenta cuando cambian los params.
        double smoothing_ms = 0.0;
    };
    struct TrackEqTable {
        std::vector<TrackEqEntry> entries;
        std::uint64_t version = 0;
    };
    RtPublisher<TrackEqTable> eq_table_;
    // Estado del EQ de máster (solo el hilo de audio).
    TrackEq       master_eq_;
    double        master_eq_sample_rate_ = 0.0;
    std::uint64_t master_eq_table_version_ = 0;
    const Region* master_eq_region_ = nullptr;
    bool          master_eq_read_ = false;
    // RTA: hash del id de la pista analizada (0 = apagado) y su toma.
    std::atomic<std::size_t> analyzer_track_hash_{0};
    AnalyzerTap analyzer_tap_;
    mutable std::mutex eq_writer_mutex_;   // solo hilo de comandos
    std::uint64_t eq_table_version_ = 0;   // bajo eq_writer_mutex_
    void publish_eq_table_locked(std::vector<TrackEqEntry> entries);
    void rebuild_eq_table(const std::shared_ptr<const Session>& session, bool preserve_realtime_state);
    // Fase A: aplica el EQ de la ranura sobre su bus, antes de medir y del fader.
    // Lleva el EQ de la ranura a los parámetros de la tabla (y lo prepara o
    // salta si cambió la frecuencia de muestreo o la pista). Fase A.
    void sync_track_eq_target(TrackBusSlot& bus, const Track& track,
                              const TrackEqTable* table) noexcept;
    // Fase A de una carpeta (plan track-eq-2, E9): sincroniza su EQ y, si
    // suena, limpia su bus para que las hijas sumen en él en la fase B.
    void prepare_folder_eq(std::size_t slot, const Track& folder, const TrackEqTable* table,
                           int frames) noexcept;
    // Fase B: la carpeta con EQ activo donde suma esta pista, o -1 (sale
    // directa). Solo hijas que heredan la salida y en el MISMO bloque.
    int folder_eq_destination(const Song& song, std::size_t slot, std::size_t slots) const noexcept;
    // Tras la fase B: cada carpeta con EQ que recibió algo se ecualiza y se
    // suma a su carpeta padre (si también tiene EQ) o a la salida. De la más
    // profunda a la más externa (orden de ranura descendente). Sin carpetas
    // con EQ no hace nada: la salida es bit-idéntica a sin EQ en carpetas.
    void mix_folder_eq_buses(const Song& song, float** output_channels, int num_channels,
                             int num_frames, int output_offset, std::size_t slots) noexcept;
    // EQ de máster (E10): sobre el par `master`, tras la ganancia y los
    // fundidos de canción y el fundido de salto. Un solo TrackEq que cambia de
    // objetivo al cambiar de canción (sin reiniciar filtros). Sin EQ de máster
    // no toca nada.
    void note_crossfade_span(const Session* session, Frame start, int frames) noexcept;
    void apply_song_master_eq(float** output_channels, int num_channels, int num_frames,
                              int output_offset, const Session* session,
                              Frame timeline_frame) noexcept;
    void process_track_eq(TrackBusSlot& bus, const Track& track, const TrackEqTable* table,
                          float* left, float* right, int frames, bool settled_silent) noexcept;

    // Reparte la FASE A entre el director y sus trabajadores. La fase B no pasa
    // por aqui nunca: es la reduccion, y su orden es el contrato de
    // bit-exactitud del plan.
    RenderThreadPool render_pool_;
#if defined(LT_ENGINE_BENCHMARK_HOOKS)
    int render_parallel_threshold_for_benchmark_ = 8;
#endif

    // Meters (peak hold, updated each block).
    std::atomic<float> meter_l_{0.f};
    std::atomic<float> meter_r_{0.f};
    std::atomic<float> meter_l_rms_{0.f};
    std::atomic<float> meter_r_rms_{0.f};

#if LT_ENGINE_ENABLE_E2E_CAPTURE
    static constexpr std::size_t kCaptureFrames = 24000; // 0.5 s @ 48 kHz
    static constexpr std::size_t kCaptureSlots = kCaptureFrames * 2;
    std::array<float, kCaptureSlots> capture_ring_{};
    std::atomic<std::uint64_t> capture_write_frames_{0};
    std::atomic<int> capture_sample_rate_{0};
#endif

    struct TrackMeterSlot {
        std::atomic<float> left_peak{0.f};
        std::atomic<float> right_peak{0.f};
        std::atomic<float> left_rms{0.f};
        std::atomic<float> right_rms{0.f};
    };
    // Sized alongside renderers_ on the control thread. std::atomic is neither
    // copyable nor movable, so the slots are heap-boxed: growing the outer
    // vector then only moves pointers and never touches a slot the audio thread
    // may be storing into. track_meter_count_ still bounds audio-thread access.
    std::vector<std::unique_ptr<TrackMeterSlot>> track_meters_;
    std::atomic<int> track_meter_count_{0};

    // Per-region meters. Updated inside update_region_meters so the value
    // reflects the post-master signal of the TRACKS of whichever region holds
    // the playhead (never the metronome, voice guide or pad).
    // Inactive regions decay toward zero with a fixed release time so the bar
    // doesn't snap off when crossing region boundaries.
    static constexpr int kMaxRegions = 128;
    struct RegionMeterSlot {
        Id region_id;
        std::atomic<float> left_peak{0.f};
        std::atomic<float> right_peak{0.f};
    };
    std::array<RegionMeterSlot, kMaxRegions> region_meters_;
    std::atomic<int> region_meter_count_{0};
    // Track-bus peak (L, R) of the current callback, captured right after the
    // song master is applied and before the click/guide/pad are mixed in.
    // Audio thread only; update_region_meters consumes and clears it.
    float region_block_peaks_[2] = {0.f, 0.f};

    // Callback stats.
    std::atomic<int>    callback_count_{0};
    std::atomic<double> callback_duration_ms_{0.0};
    std::atomic<double> callback_duration_max_ms_{0.0};
    std::atomic<double> callback_load_percent_{0.0};

public:
    // Phase breakdown (LIBRETRACKS_AUDIO_DIAG) — worst µs spent in each phase of
    // render() since the last read. Pinpoints WHICH part of the callback blocks
    // when cbwork spikes. Read-and-reset from the snapshot poll thread.
    struct PhaseMaxUs { std::uint64_t load, sched, tracks, post; };
    PhaseMaxUs take_phase_max_us() noexcept {
        return { phase_load_us_.exchange(0, std::memory_order_relaxed),
                 phase_sched_us_.exchange(0, std::memory_order_relaxed),
                 phase_tracks_us_.exchange(0, std::memory_order_relaxed),
                 phase_post_us_.exchange(0, std::memory_order_relaxed) };
    }
private:
    std::atomic<std::uint64_t> phase_load_us_{0};
    std::atomic<std::uint64_t> phase_sched_us_{0};
    std::atomic<std::uint64_t> phase_tracks_us_{0};
    std::atomic<std::uint64_t> phase_post_us_{0};
    const bool diag_phases_ = [] {
        const char* v = std::getenv("LIBRETRACKS_AUDIO_DIAG");
        return v && *v && !(v[0] == '0' && v[1] == '\0');
    }();
    std::atomic<std::uint64_t> callback_over_budget_count_{0};
    std::atomic<std::uint64_t> callback_deadline_miss_count_{0};
    std::atomic<std::uint64_t> rendered_track_count_{0};
    std::atomic<std::uint64_t> skipped_track_count_{0};
    std::atomic<std::uint64_t> non_finite_track_blocks_{0};
    std::atomic<std::uint64_t> scheduled_jump_executed_count_{0};
    std::atomic<bool> pause_at_song_end_{false};
    std::atomic<bool> crossfade_short_{false};
    // Paso 06 (D10): una discontinuidad aterrizó en la ventana sobre la
    // entrante; la saliente calla y la entrante va a ganancia plena hasta que
    // la reproducción salga de la ventana o haya otra discontinuidad.
    std::atomic<bool> crossfade_solo_in_{false};
    // Fotograma en el que debería empezar el siguiente tramo si no hay salto.
    // -1 = aún no se ha renderizado nada. Solo lo toca el hilo de audio.
    Frame crossfade_expected_frame_ = -1;
    std::atomic<std::uint64_t> song_end_pause_count_{0};
    std::atomic<bool> song_gap_vamp_enabled_{false};
    std::atomic<int> track_meter_mode_{static_cast<int>(TrackMeterMode::PostFader)};
    // Set by the audio thread when it pauses on a song end with the vamp on;
    // cleared by Play (either thread) or end_song_gap_vamp().
    std::atomic<bool> song_gap_vamp_active_{false};
    // Audio thread only: the ended song's frozen click timing and the virtual
    // playhead the click runs on while the transport is parked.
    Song song_gap_vamp_timing_;
    Frame song_gap_vamp_frame_ = 0;

    std::atomic<std::uint64_t> master_fade_request_seq_{0};
    std::atomic<float> master_fade_target_gain_{1.0f};
    std::atomic<double> master_fade_duration_seconds_{0.0};
    std::atomic<float> master_fade_from_gain_{-1.0f};
    std::uint64_t master_fade_applied_seq_ = 0;
    float master_gain_current_ = 1.0f;
    float master_gain_start_ = 1.0f;
    float master_gain_target_ = 1.0f;
    int master_fade_total_frames_ = 0;
    int master_fade_processed_frames_ = 0;
    // Frames of the ramp already consumed when the current callback started.
    // The fade is resolved once per block and applied per span, so the split
    // jump path can map each span back to the right point of the ramp.
    int master_fade_block_start_frames_ = 0;

    // When a scheduled jump fires inside the audio callback, the target frame is written here
    // so the control thread can call prepare_for_transport_discontinuity() for pitch.
    // Sentinel: -1 means no pending jump. Written from audio thread, read from control thread.
    std::atomic<Frame> pending_scheduled_jump_frame_{kNoJumpPending};
    // Target of the last prepared scheduled jump, awaiting its voice top-up.
    std::atomic<Frame> pending_prepared_jump_frame_{kNoJumpPending};

    // Click-free crossfade around seeks/jumps.
    FadeProcessor fade_;
    MetronomeRenderer metronome_;
    VoiceGuideRenderer voice_guide_;
    CuePreviewPlayer cue_preview_;
    PadRenderer pad_;
    SampleBank sample_bank_;
    LoopRenderer loop_;
    OneShotRenderer one_shots_;
    // Tramos del bloque en curso y su reloj, para el renderer de loops (que
    // corre una sola vez por callback aunque un salto parta el bloque).
    std::array<LoopSpan, 4> loop_spans_{};
    int loop_span_count_ = 0;
    void push_loop_span(int offset, int frames, Frame timeline_frame, LoopSpanKind kind,
                        const Song* frozen_song = nullptr) noexcept;

    // Check whether any track is soloed (scans control slots).
    bool any_solo_active_in_slots() const noexcept;
    void reset_track_meters() noexcept;
    void update_ancestor_folder_meters(const Song& song,
                                       const Track& track,
                                       float left_peak,
                                       float right_peak,
                                       float left_rms,
                                       float right_rms,
                                       const std::array<int, kMaxFolderDepth>* precomputed_ancestors = nullptr,
                                       bool apply_folder_faders = false,
                                       std::size_t song_slot_base = 0) noexcept;
    void render_timeline_span(float** output_channels,
                              int num_channels,
                              int num_frames,
                              int output_offset,
                              const std::shared_ptr<const Session>& session) noexcept;
    // Transition fade (the fade-out/fade-in of a jump). Like the region master
    // gain, it attenuates ONLY the tracks: a song that fades out must not drag
    // the metronome, the voice guide or the ambient pad down with it — those
    // are cues for the player, not part of the song.
    //
    // The ramp is resolved once per callback (begin_), each render span
    // multiplies its own window by master_fade_gain_at(), and the block ends by
    // advancing the ramp (end_) whether or not anything was rendered, so the
    // fade keeps wall-clock time even with the transport stopped.
    // Frame of the song end this block has to pause on, if the option is on,
    // the transport is rolling and a region ends inside (cur, cur + frames].
    std::optional<Frame> song_end_pause_frame(const Session* session,
                                              int num_frames) const noexcept;
    void begin_master_fade_block() noexcept;
    float master_fade_gain_at(int frame_in_block) const noexcept;
    void apply_master_fade_to_tracks(float** output_channels,
                                     int num_channels,
                                     int num_frames,
                                     int output_offset) noexcept;
    void end_master_fade_block(int num_frames) noexcept;
    void apply_output_limiter(float** output_channels, int num_channels, int num_frames) noexcept;
    // Clicks the vamp between songs into `num_frames` frames from
    // `output_offset`, advancing its virtual playhead. Audio thread.
    void render_song_gap_vamp(float** output_channels,
                              int num_channels,
                              int num_frames,
                              int output_offset) noexcept;
    // Multiplies the track bus by the master_gain of whichever region
    // contains `timeline_frame`. Called right after the track render loop and
    // BEFORE the metronome/voice-guide are mixed in, so the song master volume
    // only attenuates the song's tracks — the click and the guide voice stay at
    // their own level (a user can lower the song under them). No-op if no region
    // covers the playhead. `output_offset` shifts the write window for the
    // split-block jump path.
    void apply_region_master_gain_to_tracks(float** output_channels,
                                            int num_channels,
                                            int num_frames,
                                            int output_offset,
                                            const Session* session,
                                            Frame timeline_frame) noexcept;
    // Accumulates the track-bus peak into region_block_peaks_. Called right
    // after the song master / transition fade, BEFORE the metronome and voice
    // guide are mixed in: the song meter must show the song, not the click.
    void capture_region_track_peaks(float** output_channels,
                                    int num_channels,
                                    int num_frames,
                                    int output_offset) noexcept;
    // Updates the per-region meters from the peaks captured this callback.
    void update_region_meters(int num_frames,
                              const Session* session,
                              Frame timeline_frame) noexcept;
    TrackControlState* control_for_track(const Id& track_id) noexcept;
    const TrackControlState* control_for_track(const Id& track_id) const noexcept;
    int control_index_for_track(const Id& track_id) const noexcept;
    mutable std::atomic<std::uint64_t> control_index_lookup_count_{0};
    void rebuild_control_slots(std::shared_ptr<const Session> session, bool preserve_realtime_state);
    void recalculate_control_routing(const std::shared_ptr<const Session>& session,
                                     const int* active_output_channels,
                                     int active_output_channel_count,
                                     int control_count) noexcept;
    std::shared_ptr<const Session> load_session() const noexcept;
    void store_session(std::shared_ptr<const Session> session) noexcept;
    void retire_session(std::shared_ptr<const Session> previous) noexcept;
};

} // namespace lt
