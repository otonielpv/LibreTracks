#pragma once

// ---------------------------------------------------------------------------
// BungeeVoiceManager
//
// Owns one BungeePitchVoice per (clip_id × effective semitones) entry in the
// session. Control-thread methods build, replace, or destroy voices; the
// audio thread calls voice_for() to fetch a stable pointer for the current
// block. Lookups are lock-free via shared_ptr atomic swap on a small map.
//
// Compiled to a hollow stub when LT_ENGINE_HAVE_BUNGEE=0 so the engine
// still links cleanly without Bungee.
// ---------------------------------------------------------------------------

#include <lt_engine/core/types.h>
#include <lt_engine/pitch/bungee_pitch_voice.h>
#include <lt_engine/pitch/prepared_voice_map.h>
#include <lt_engine/session/session.h>

#include <cstdint>
#include <memory>
#include <optional>
#include <unordered_map>
#include <vector>

namespace lt {

class SourceManager;

// Snapshot of voice-manager counters, safe to read from any thread.
// Useful for confirming whether the audio thread is actually consuming
// Bungee voices or silently falling back to the legacy pitch engine.
struct BungeeVoiceManagerDiagnostics {
    int           active_voice_count   = 0;
    std::uint64_t voices_built_total   = 0;   // construct + prime calls
    std::uint64_t rebuilds_for_session = 0;
    std::uint64_t rebuilds_for_seek    = 0;
    std::uint64_t voice_lookups_hit    = 0;   // voice_for() returned non-null
    std::uint64_t voice_lookups_miss   = 0;   // voice_for() returned nullptr

    // Voces cuyo destructor corrió en el hilo de audio. Debe ser 0.
    //
    // Destruir una voz libera los buffers de Bungee, o sea toma el lock del
    // allocator dentro del callback. Pasa cuando el hilo de audio suelta la
    // última referencia a un mapa ya reemplazado. La hebra de control retira
    // los mapas salientes justo para que no ocurra; este contador es lo que
    // convierte «no debería pasar» en «no pasa», y lo que delataría una ruta
    // de publicación nueva que se saltara el retiro.
    //
    // Sólo cuenta cuando el motor se compila con LT_ENGINE_RT_GUARD (tests):
    // saber si estamos en el hilo de audio requiere la marca del paso 02.
    std::uint64_t voices_destroyed_on_audio_thread = 0;
};

class BungeeVoiceManager {
public:
    BungeeVoiceManager();
    ~BungeeVoiceManager();

    BungeeVoiceManager(const BungeeVoiceManager&) = delete;
    BungeeVoiceManager& operator=(const BungeeVoiceManager&) = delete;

    // ── Control-thread lifecycle ─────────────────────────────────────────

    // Configure once at engine init. Must be called before any rebuild_*.
    // Returns true when Bungee is compiled in and parameters are valid.
    bool prepare(int sample_rate, int channel_count, int max_input_frames);

    // True when prepare() has succeeded AND Bungee is compiled in.
    bool is_available() const noexcept;

    // Build/replace voices for every transposed clip in the session at the
    // given playhead. Cheap when called repeatedly with the same session and
    // unchanged effective pitches — existing voices are reused.
    //
    // The Source pointer for each clip must be valid for the lifetime of the
    // voice (until the next rebuild_*). source_manager_ provides them.
    void rebuild_for_session(const Session& session,
                             const SourceManager& sources,
                             Frame playhead);

    // Destroy voices for clips whose effective pitch is non-zero at the new
    // playhead and rebuild them primed at that position. Bungee's reset
    // model (upstream issue #16) is destroy-and-reconstruct, which the
    // construction benchmark shows is ~1.5 ms for 9 voices.
    void rebuild_for_seek(Frame target_frame,
                          const Session& session,
                          const SourceManager& sources);

    // Reposition already-active voices after a tempo/warp-ratio edit without
    // rebuilding Bungee streams. The next render block keeps the warm stream
    // state but reads from the source frame that matches `playhead`.
    // `live` = a drag is in progress (per-tick update). When true, voices whose
    // clip mapping changed are NOT hard-retimed (cursor reset + FIFO clear +
    // fade-in) — doing that every tick of a big drag buzzes ("trrrr"). The drag
    // commit calls again with live=false so they retime cleanly once at the drop.
    //
    // Además ENROLA (sólo con live=false) los clips que ahora necesitan voz y no
    // la tienen. Sin eso, cualquier edición que saque a un clip del warp neutro
    // —cambiar la nota de una región a ratio 1.0 es la de todos los días— lo
    // dejaba mudo hasta el siguiente build completo, porque
    // render_path_stretched devuelve silencio si no encuentra voz. Las voces ya
    // calientes se reusan tal cual (mismo shared_ptr): enrolar no debe costar
    // la fase de las que ya sonaban.
    void retime_existing_for_session(const Session& session,
                                     const SourceManager& sources,
                                     Frame playhead,
                                     bool live = false) noexcept;

    // Build a seek-ready voice map without publishing it. This lets callers
    // commit the transport seek and the Bungee voice swap together, avoiding
    // an audio callback that sees the old playhead with the new target voices.
    std::shared_ptr<const PreparedVoiceMap>
    build_seek_voice_map(Frame target_frame,
                         const Session& session,
                         const SourceManager& sources);

    // Same as rebuild_for_seek but runs the build (~600 ms warm + prefeed)
    // on a dedicated worker thread. The previous voice map stays active so
    // the audio thread keeps rendering without a gap; the new map is
    // published via atomic_store the moment it's ready.
    //
    // Safe to use ONLY when the previous voice map is still musically
    // correct for `target_frame` — i.e. play after pause, or the no-op
    // seek the UI sends as part of its play sequence. For a real seek to
    // a different position the previous voices play the wrong audio for
    // the build duration; use the synchronous variant instead.
    //
    // Captures a copy of the Session so callers can mutate session state
    // without racing the worker.
    void rebuild_for_seek_async(Frame target_frame,
                                const Session& session,
                                const SourceManager& sources);

    // Standby voices for Play. While the transport is stopped nothing renders
    // the published voices, so voices built for the paused frame stay exactly
    // there until Play. `tag` identifies what they were built for (the engine
    // packs the session, the pitch backend and the device into it).
    //  - prepare_standby_async: build them in the background (after Pause or
    //    Stop) and publish them when ready.
    //  - mark_standby: the map just published (a seek while stopped) is the
    //    standby for `frame`.
    //  - standby_ready: true while the published map is still the standby for
    //    `frame` and `tag`; any later publish or rebuild clears it.
    void prepare_standby_async(Frame frame, const Session& session,
                               const SourceManager& sources, std::uint64_t tag);
    void mark_standby(Frame frame, std::uint64_t tag) noexcept;
    bool standby_ready(Frame frame, std::uint64_t tag) const noexcept;
    // The frame the published map is standby for, if it still is (for `tag`).
    std::optional<Frame> standby_frame(std::uint64_t tag) const noexcept;

    // Drop all voices (e.g. session unload).
    void clear();

    // Atomically replace the active voice map with `prepared_voices`. Used by
    // PrearmedJumpManager when the user triggers a marker/region/song/vamp
    // jump and a fully prepared voice set is available — the audio thread's
    // next voice_for() lookup sees the new map (or the old, never partial).
    //
    // Semantics:
    //   - The full set is published in one atomic_store; no partial state is
    //     ever visible. Either every voice in `prepared_voices` becomes
    //     active or none does (if the manager isn't prepared).
    //   - The previous active map's voices are released when their last
    //     shared_ptr referent drops. The audio thread may still hold a
    //     snapshot from before the swap for one block — that's fine, those
    //     voices stay alive until the snapshot releases.
    //   - Bumps `rebuilds_for_seek` so diagnostics counts this as a seek-
    //     equivalent event (audio thread will start using new voices on the
    //     next block).
    //
    // Caller must ensure every voice in `prepared_voices` was configured for
    // the same (sample_rate, channel_count, max_input_frames) this manager
    // was prepared with — otherwise audio thread behaviour is undefined.
    void swap_in_prepared_voices(PreparedVoiceMap prepared_voices);

    std::shared_ptr<const PreparedVoiceMap>
    build_prepared_voice_map(PreparedVoiceMap prepared_voices) const;

    // Build the voices the session needs and the active map lacks, and add
    // them WITHOUT touching the ones already there (same shared_ptr, warm
    // pipeline and phase kept).
    //
    // A prepared jump publishes only the clips audible at its target, so any
    // warp clip that starts later is left without a voice and plays silent
    // when the playhead reaches it. Call this after publishing a prepared set.
    // The merge is a compare-and-swap against the live map: if another jump
    // publishes meanwhile, the new voices are merged onto that one instead.
    // It does not bump the publish generation — it adds voices, it does not
    // move the playhead — so a pending seek rebuild is not discarded by it.
    void enroll_missing_voices(const Session& session,
                               const SourceManager& sources,
                               Frame playhead) noexcept;

    // Same, on the async worker. Never displaces a pending full rebuild (that
    // one builds every voice anyway).
    void enroll_missing_voices_async(Frame playhead,
                                     const Session& session,
                                     const SourceManager& sources);

    void publish_prepared_voice_map_realtime(
        std::shared_ptr<const PreparedVoiceMap> prepared_voices) noexcept;

    // Audio-thread safe: publish the preallocated empty voice map so pitched
    // tracks do not keep rendering stale voices after an unprepared jump.
    void publish_empty_voice_map_realtime() noexcept;

    // ── Audio-thread lookup (must not allocate) ──────────────────────────

    // Returns a non-owning pointer to the voice owning this clip. Returns
    // nullptr if no voice exists yet — the caller should fall back to its
    // legacy pitch path.
    //
    // Voices are keyed per-clip, NOT per-(clip, semitones), because Bungee's
    // Request::pitch parameter is updated on every audio block. Live pitch
    // changes do not require rebuilding the voice; only the playhead moving
    // to a different position does (handled by rebuild_for_seek).
    //
    // Audio-thread safe: snapshots the current voice map via atomic_load.
    std::shared_ptr<BungeePitchVoice> voice_for_shared(const Id& clip_id) noexcept;
    BungeePitchVoice* voice_for(const Id& clip_id) noexcept;

    // ── Diagnostics (any thread) ─────────────────────────────────────────
    BungeeVoiceManagerDiagnostics diagnostics() const noexcept;

private:
    struct Impl;
    bool rebuild_for_seek_guarded(Frame target_frame,
                                  const Session& session,
                                  const SourceManager& sources,
                                  std::uint64_t expected_generation);
    void ensure_async_worker();
    std::unique_ptr<Impl> impl_;
};

} // namespace lt
