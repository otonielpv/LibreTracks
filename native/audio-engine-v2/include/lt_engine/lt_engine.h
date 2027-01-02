#pragma once

// ---------------------------------------------------------------------------
// LibreTracks Audio Engine v2 — public C ABI
//
// All functions use the "lt_audio_engine_" prefix.
// Opaque handle pattern: callers receive LtEngine* and pass it back.
// All strings are UTF-8.  Caller owns nothing: the engine manages memory for
// returned strings.  A returned string pointer is valid until the next call
// that returns a string on the same engine instance, or until destroy().
// ---------------------------------------------------------------------------

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

// ---------------------------------------------------------------------------
// Platform visibility
// ---------------------------------------------------------------------------
#if defined(_WIN32)
#  if defined(LT_ENGINE_STATIC)
#    define LT_API  // linked statically (the C++ tests): nothing to import
#  elif defined(LT_ENGINE_EXPORT)
#    define LT_API __declspec(dllexport)
#  else
#    define LT_API __declspec(dllimport)
#  endif
#else
#  define LT_API __attribute__((visibility("default")))
#endif

// ---------------------------------------------------------------------------
// Opaque engine handle
// ---------------------------------------------------------------------------
typedef struct LtEngine LtEngine;

// ---------------------------------------------------------------------------
// Result codes
// ---------------------------------------------------------------------------
typedef enum LtResult {
    LT_OK                  = 0,
    LT_ERR_INVALID_HANDLE  = 1,
    LT_ERR_ALREADY_INIT    = 2,
    LT_ERR_NOT_INIT        = 3,
    LT_ERR_INVALID_COMMAND = 4,
    LT_ERR_DEVICE          = 5,
    LT_ERR_INTERNAL        = 99,
} LtResult;

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

/** Allocate and return a new engine instance.  Returns NULL on OOM. */
LT_API LtEngine* lt_audio_engine_create(void);

/** Release all resources held by the engine.  Safe to call after shutdown. */
LT_API void lt_audio_engine_destroy(LtEngine* engine);

/** Initialize the engine.  May open audio devices.  Call once per instance.
 *  Returns LT_ERR_ALREADY_INIT if called again without shutdown(). */
LT_API LtResult lt_audio_engine_initialize(LtEngine* engine);

/** Gracefully shut down the engine.  Safe to call multiple times. */
LT_API LtResult lt_audio_engine_shutdown(LtEngine* engine);

// ---------------------------------------------------------------------------
// Version / diagnostics
// ---------------------------------------------------------------------------

/** "MAJOR.MINOR.PATCH" version string of the engine library. */
LT_API const char* lt_audio_engine_get_version(LtEngine* engine);

/** JSON diagnostics snapshot.  See EngineSnapshot in the C++ headers for
 *  the schema.  Returned pointer is engine-owned, valid until next call. */
LT_API const char* lt_audio_engine_get_diagnostics(LtEngine* engine);

// ---------------------------------------------------------------------------
// Command / event pipeline
// ---------------------------------------------------------------------------

/** Send a JSON-encoded EngineCommand to the engine.
 *  Returns LT_ERR_INVALID_COMMAND if JSON is malformed or command unknown. */
LT_API LtResult lt_audio_engine_send_command(LtEngine* engine,
                                              const char* command_json);

/** Service control-thread housekeeping tasks (e.g. pitch stream repair).
 *  Call this once on the command thread before dispatching a batch of
 *  send_command() calls.  Never call from the audio callback. */
LT_API void lt_audio_engine_service_control_thread(LtEngine* engine);

/** Poll for the next pending EngineEvent as a JSON string.
 *  Returns NULL when the event queue is empty.
 *  The pointer is valid until the next call to poll_event on this instance. */
LT_API const char* lt_audio_engine_poll_event(LtEngine* engine);

/** Take the oldest problem the engine survived without reporting it to any
 *  caller, as {"message":"...","site":"file.cpp:12"}. Returns NULL when there
 *  are none left. Process-wide: needs no engine and never waits for one.
 *  The pointer is valid until the next call on the same thread. */
LT_API const char* lt_audio_engine_take_problem(void);

/** Read the current EngineSnapshot as a JSON string.
 *  Always returns a valid JSON object even before Initialize(). */
LT_API const char* lt_audio_engine_get_snapshot(LtEngine* engine);

/** Same JSON as lt_audio_engine_get_snapshot without the per-source state
 *  (`source_states` is empty and the disk-cache total is 0). Its cost does
 *  not grow with the session: meant for frequent reads such as the meters.
 *  The pointer is valid until the next call on this thread. */
LT_API const char* lt_audio_engine_get_meter_snapshot(LtEngine* engine);

/** Where the transport was at the start of the last rendered block and WHEN
 *  (docs/plans/completed/redundancy step 02). Plain struct, no JSON, no locks: cheap
 *  enough for 20 Hz. `steady_now_ns` is this engine's steady clock at the
 *  moment of the read, so the caller can age `callback_steady_ns` without
 *  assuming its own clock shares steady_clock's epoch. */
typedef struct LtAudioClock {
    int64_t  frame;                  /* transport frame at block start (clock rate) */
    int64_t  callback_steady_ns;     /* steady_clock at block start */
    uint64_t host_time_ns;           /* driver hardware instant, 0 = none */
    int64_t  steady_now_ns;          /* steady_clock at this read */
    uint64_t blocks;                 /* blocks rendered so far, 0 = never */
    int32_t  sample_rate;            /* the clock's (timeline) rate */
    int32_t  moving;                 /* playing and advancing */
    int32_t  output_latency_samples; /* 0 when not reported / fallback */
    int32_t  latency_reported;
    int32_t  fallback_active;
    int32_t  valid;                  /* 0 = nothing rendered yet */
} LtAudioClock;

LT_API LtResult lt_audio_engine_get_audio_clock(LtEngine* engine, LtAudioClock* out);

/* RTA del editor de EQ (plan track-eq): escribe hasta `capacity` bandas en dB
   (log, 20 Hz - 20 kHz) de la pista elegida con el comando SetTrackAnalyzer.
   Devuelve las bandas escritas. Llamar fuera del hilo de audio. */
LT_API int32_t lt_audio_engine_read_track_spectrum(LtEngine* engine, float* out, int32_t capacity);

// ---------------------------------------------------------------------------
// Device enumeration helpers (convenience wrappers)
// ---------------------------------------------------------------------------

/** JSON array of available output devices.
 *  Each element has: { "id": "...", "name": "...", "backend": "..." }
 *  When `force_rescan` is non-zero, re-scans every backend (including the one
 *  driving the live stream) and reopens the active device afterwards, so hot
 *  (un)plugged devices appear — at the cost of a brief audio dropout while
 *  playing. Pass 0 for the cheap, dropout-free path used on Settings open. */
LT_API const char* lt_audio_engine_list_devices(LtEngine* engine,
                                                int32_t force_rescan);

/** Host probe for a driver's output channels (see
 *  devices/external_channel_probe.h). list_devices calls it, from the thread
 *  that enumerates, instead of loading the driver in-process.
 *  Return 0 = not handled (the engine probes in-process, guarded), or
 *  1 = handled, with `out_json` holding a NUL-terminated answer in the
 *  lt_audio_probe_device_channels format. Process-wide; NULL clears it. */
typedef int32_t (*LtChannelProbeCallback)(void* ctx,
                                          const char* backend,
                                          const char* device_name,
                                          char* out_json,
                                          int32_t out_capacity);
LT_API void lt_audio_set_channel_probe_callback(LtChannelProbeCallback cb, void* ctx);

/** Probe ONE device in this process, with no engine: what the probe child
 *  process runs. {"ok":true,"names":[...]} or {"ok":false,"error":"..."}.
 *  The pointer stays valid until the next call on the same thread. */
LT_API const char* lt_audio_probe_device_channels(const char* backend,
                                                  const char* device_name);

/** Show an ASIO driver's own settings window and return once it is closed (see
 *  devices/driver_control_panel.h). Only for a child process: it blocks and
 *  runs a message loop. {"ok":true} or {"ok":false,"error":"..."}.
 *  The pointer stays valid until the next call on the same thread. */
LT_API const char* lt_audio_show_driver_control_panel(const char* device_name);

/** JSON object with downsampled peaks for a loaded source.
 *  Returns { "ok": false, "error": "..." } when the source is not ready. */
LT_API const char* lt_audio_engine_get_source_peaks(LtEngine* engine,
                                                    const char* source_id,
                                                    int32_t resolution_frames);

/** Borrowed binary view of an exact source interval. `data` contains little-
 *  endian float32 planes in this order: min-left, max-left, then (for stereo)
 *  min-right, max-right. The pointer remains valid until the next call on the
 *  same thread and must not be freed. This API is additive; the JSON overview
 *  endpoint above remains available to older hosts. */
typedef struct LtSourcePeaksWindowView {
    const uint8_t* data;
    uint64_t data_len;
    int32_t sample_rate;
    int32_t channel_count;
    int64_t start_frame;
    int64_t end_frame;
    int32_t bucket_count;
    int32_t ok;
} LtSourcePeaksWindowView;

LT_API LtSourcePeaksWindowView lt_audio_engine_get_source_peaks_window(
    LtEngine* engine,
    const char* source_id,
    int64_t start_frame,
    int64_t end_frame,
    int32_t bucket_count);

/** E2E-only output capture. Returns an error unless its build flag is enabled. */
LT_API const char* lt_audio_engine_capture_output_samples(LtEngine* engine);

/** JSON object with downsampled peaks for an audio file decoded directly by
 *  the native decoder stack. Does not require a live engine handle. */
LT_API const char* lt_audio_engine_analyze_file_peaks(const char* file_path,
                                                      int32_t resolution_frames);

/** Background worker count recommended for `role` on this machine, from the
 *  same thread policy the engine's own pools use (scaled by cores and RAM).
 *  Roles: 0 = decode, 1 = fill, 2 = waveform analysis. Unknown roles answer 1.
 *  Exposed so a host-side pool (the waveform queue) follows one policy instead
 *  of restating it and drifting. Needs no engine handle. */
LT_API int32_t lt_audio_engine_recommend_worker_threads(int32_t role);

/** Partial peaks reported while `lt_audio_engine_analyze_file_peaks_progressive`
 *  is still reading the file. The pointers are the analyser's own buffers and
 *  are valid ONLY for the duration of the call, for `bucket_count` entries —
 *  copy what you need before returning. `bucket_count` counts complete buckets
 *  only. The right-channel pointers are null for mono sources.
 *  Called on the calling thread; must not block. */
typedef void (*LtPeakProgressCallback)(void* ctx,
                                       int32_t sample_rate,
                                       int64_t analyzed_frames,
                                       int64_t total_frames,
                                       int32_t resolution_frames,
                                       const float* min_peaks,
                                       const float* max_peaks,
                                       const float* min_peaks_right,
                                       const float* max_peaks_right,
                                       int32_t bucket_count);

/** Same as `lt_audio_engine_analyze_file_peaks`, but reports partial peaks
 *  every ~150 ms so the host can paint the waveform as it is analysed instead
 *  of blocking on a placeholder until the whole file is done. Passing a null
 *  callback is equivalent to the non-progressive call. */
LT_API const char* lt_audio_engine_analyze_file_peaks_progressive(
    const char* file_path,
    int32_t resolution_frames,
    LtPeakProgressCallback on_progress,
    void* progress_ctx);

/** Progress of `lt_audio_engine_render_offline`, `fraction` in [0,1]. Return
 *  non-zero to keep going, 0 to cancel. Called on the rendering thread. */
typedef int32_t (*LtRenderProgressCallback)(void* ctx, double fraction);

/** Render a timeline range to WAV files ("Render audio"), faster than realtime
 *  and without touching any engine instance: it builds its own session from
 *  the request's `project_json` (the LoadSession payload). Blocks the calling
 *  thread for the whole render. `request_json` schema: see
 *  lt::offline_render_request_from_json. Returns a JSON report
 *  {ok, error?, cancelled?, files:[{path,frames,peak}], missing_clips,
 *  missing_files}, valid until the next call on this thread. */
LT_API const char* lt_audio_engine_render_offline(const char* request_json,
                                                  LtRenderProgressCallback on_progress,
                                                  void* progress_ctx);

/** Decode a pad key (`<pads_dir>/<pad_id>/<key>.<ext>`) and swap it into the
 *  ambient-pad renderer immediately, on the calling thread. Intended to be
 *  called WITHOUT holding the host's engine lock, so the multi-second MP3
 *  decode of a long pad never stalls playback. `sample_rate <= 0` uses the
 *  current device rate. The swap itself is realtime-safe. */
LT_API int32_t lt_audio_engine_load_pad_clip(LtEngine* engine,
                                             const char* pads_dir,
                                             const char* pad_id,
                                             int32_t key,
                                             int32_t sample_rate);

/** Plan drum-loops: decode the drum-loop / one-shot samples and publish a new
 *  sample bank. Request: {"samples":[{"slot","path"}],"maxBytes"?,"sampleRate"?}.
 *  Runs on the calling thread, intended WITHOUT the host's engine lock. Returns
 *  {ok,error?,totalBytes,sampleRate,entries:[{slot,ok,error?,channels,frames}]},
 *  valid until the next call on this thread. Over the memory cap nothing is
 *  published. */
LT_API const char* lt_audio_engine_load_samples(LtEngine* engine, const char* request_json);

/** Plan drum-loops: fast trigger for one shots and live loop controls. No JSON,
 *  no snapshot, no lock; safe from any thread (UI, MIDI). kind: 0 OneShotDown
 *  (index=pad, value=velocity 0-127), 1 OneShotUp, 2 OneShotStopAll,
 *  3 LoopToggle, 4 LoopRow (index=row, toggles it), 5 LoopVariation (index=row
 *  or -1 for all, value=variation). Returns 0 queued, 1 queued but the output
 *  stream is suspended (send SetOutputSuspended{false}), -1 dropped. */
LT_API int32_t lt_audio_engine_trigger(LtEngine* engine, int32_t kind, int32_t index, int32_t value);

// ---------------------------------------------------------------------------
// Decoding cache maintenance (no engine handle required)
//
// These operate on the env-resolved on-disk PCM cache directory
// ($LIBRETRACKS_CACHE_DIR), so the host UI can report or clear the cache
// without a live engine instance. Both honour the configured folder.
// ---------------------------------------------------------------------------

/** Effective on-disk decoded-PCM cache directory (honours $LIBRETRACKS_CACHE_DIR).
 *  Returned pointer is valid until the next string-returning call on this thread. */
LT_API const char* lt_audio_engine_source_cache_dir(void);

/** Total bytes occupied by the on-disk decoded-PCM cache (.rf64 files). */
LT_API uint64_t lt_audio_engine_source_cache_size_bytes(void);

/** Delete all on-disk decoded-PCM cache files. Returns bytes freed. */
LT_API uint64_t lt_audio_engine_purge_source_cache(void);

/**
 * Release cached audio blocks from RAM when the OS reports memory pressure
 * (Android's onTrimMemory). Keeps `keep_per_source` freshest blocks per source
 * so playback in progress survives — pass 0 to drop everything. Returns bytes
 * freed. Unlike purge_source_cache this touches memory, not the disk cache.
 */
LT_API uint64_t lt_audio_engine_release_cached_audio(LtEngine* engine,
                                                     uint32_t keep_per_source);

#ifdef __cplusplus
} // extern "C"
#endif
