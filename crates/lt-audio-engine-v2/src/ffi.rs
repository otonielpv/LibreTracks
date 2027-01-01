//! Raw C ABI declarations — mirrors include/lt_engine/lt_engine.h.
//!
//! Under the `no-link` feature the extern block is replaced by stubs so
//! `cargo test --features no-link` compiles without the C++ shared library.
//!
//! On Android, build.rs emits `lt_engine_android_link` when the NDK-built
//! engine (`native/audio-engine-v2/build-android-<abi>/liblt_audio_engine_v2.so`)
//! exists, linking it like any other platform. Without that build the stubs
//! take over and the app runs with a silent no-op engine — so a checkout
//! that never ran the NDK cmake build still compiles.

use std::ffi::{c_char, c_void};

pub type LtResult = i32;

/// Partial peaks reported while a progressive file analysis is still running.
/// The pointers are the analyser's own buffers: valid only for the duration of
/// the call and only for `bucket_count` entries. The right-channel pointers are
/// null for mono sources. Mirrors `LtPeakProgressCallback` in lt_engine.h.
pub type LtPeakProgressCallback = unsafe extern "C" fn(
    ctx: *mut c_void,
    sample_rate: i32,
    analyzed_frames: i64,
    total_frames: i64,
    resolution_frames: i32,
    min_peaks: *const f32,
    max_peaks: *const f32,
    min_peaks_right: *const f32,
    max_peaks_right: *const f32,
    bucket_count: i32,
);

/// Progress of an offline render, `fraction` in [0,1]. Return non-zero to keep
/// going, 0 to cancel. Mirrors `LtRenderProgressCallback` in lt_engine.h.
pub type LtRenderProgressCallback = unsafe extern "C" fn(ctx: *mut c_void, fraction: f64) -> i32;

/// Host probe for a driver's output channels. Mirrors `LtChannelProbeCallback`
/// in lt_engine.h: return 0 = not handled, 1 = `out_json` holds the answer.
pub type LtChannelProbeCallback = unsafe extern "C" fn(
    ctx: *mut c_void,
    backend: *const c_char,
    device_name: *const c_char,
    out_json: *mut c_char,
    out_capacity: i32,
) -> i32;

pub const LT_OK: LtResult = 0;
pub const LT_ERR_INVALID_HANDLE: LtResult = 1;
pub const LT_ERR_ALREADY_INIT: LtResult = 2;
pub const LT_ERR_NOT_INIT: LtResult = 3;
pub const LT_ERR_INVALID_COMMAND: LtResult = 4;
pub const LT_ERR_DEVICE: LtResult = 5;
#[allow(dead_code)]
pub const LT_ERR_INTERNAL: LtResult = 99;

#[repr(C)]
pub struct LtEngine {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LtSourcePeaksWindowView {
    pub data: *const u8,
    pub data_len: u64,
    pub sample_rate: i32,
    pub channel_count: i32,
    pub start_frame: i64,
    pub end_frame: i64,
    pub bucket_count: i32,
    pub ok: i32,
}

/// Mirrors `LtAudioClock` in lt_engine.h (docs/plans/completed/redundancy step 02).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LtAudioClock {
    pub frame: i64,
    pub callback_steady_ns: i64,
    pub host_time_ns: u64,
    pub steady_now_ns: i64,
    pub blocks: u64,
    pub sample_rate: i32,
    pub moving: i32,
    pub output_latency_samples: i32,
    pub latency_reported: i32,
    pub fallback_active: i32,
    pub valid: i32,
}

// ── Real FFI (C++ library present) ─────────────────────────────────────────
#[cfg(not(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
)))]
#[link(name = "lt_audio_engine_v2")]
extern "C" {
    pub fn lt_audio_engine_create() -> *mut LtEngine;
    pub fn lt_audio_engine_destroy(engine: *mut LtEngine);
    pub fn lt_audio_engine_initialize(engine: *mut LtEngine) -> LtResult;
    pub fn lt_audio_engine_shutdown(engine: *mut LtEngine) -> LtResult;
    pub fn lt_audio_engine_get_version(engine: *mut LtEngine) -> *const c_char;
    pub fn lt_audio_engine_get_diagnostics(engine: *mut LtEngine) -> *const c_char;
    pub fn lt_audio_engine_send_command(
        engine: *mut LtEngine,
        command_json: *const c_char,
    ) -> LtResult;
    pub fn lt_audio_engine_service_control_thread(engine: *mut LtEngine);
    pub fn lt_audio_engine_poll_event(engine: *mut LtEngine) -> *const c_char;
    pub fn lt_audio_engine_take_problem() -> *const c_char;
    pub fn lt_audio_engine_get_snapshot(engine: *mut LtEngine) -> *const c_char;
    pub fn lt_audio_engine_get_meter_snapshot(engine: *mut LtEngine) -> *const c_char;
    pub fn lt_audio_engine_get_audio_clock(engine: *mut LtEngine, out: *mut LtAudioClock)
        -> LtResult;
    pub fn lt_audio_engine_read_track_spectrum(
        engine: *mut LtEngine,
        out: *mut f32,
        capacity: i32,
    ) -> i32;
    pub fn lt_audio_engine_list_devices(engine: *mut LtEngine, force_rescan: i32) -> *const c_char;
    pub fn lt_audio_set_channel_probe_callback(cb: Option<LtChannelProbeCallback>, ctx: *mut c_void);
    pub fn lt_audio_probe_device_channels(
        backend: *const c_char,
        device_name: *const c_char,
    ) -> *const c_char;
    pub fn lt_audio_show_driver_control_panel(device_name: *const c_char) -> *const c_char;
    pub fn lt_audio_engine_get_source_peaks(
        engine: *mut LtEngine,
        source_id: *const c_char,
        resolution_frames: i32,
    ) -> *const c_char;
    pub fn lt_audio_engine_get_source_peaks_window(
        engine: *mut LtEngine,
        source_id: *const c_char,
        start_frame: i64,
        end_frame: i64,
        bucket_count: i32,
    ) -> LtSourcePeaksWindowView;
    pub fn lt_audio_engine_capture_output_samples(engine: *mut LtEngine) -> *const c_char;
    pub fn lt_audio_engine_analyze_file_peaks(
        file_path: *const c_char,
        resolution_frames: i32,
    ) -> *const c_char;
    pub fn lt_audio_engine_recommend_worker_threads(role: i32) -> i32;
    pub fn lt_audio_engine_analyze_file_peaks_progressive(
        file_path: *const c_char,
        resolution_frames: i32,
        on_progress: Option<LtPeakProgressCallback>,
        progress_ctx: *mut c_void,
    ) -> *const c_char;
    pub fn lt_audio_engine_load_pad_clip(
        engine: *mut LtEngine,
        pads_dir: *const c_char,
        pad_id: *const c_char,
        key: i32,
        sample_rate: i32,
    ) -> i32;
    pub fn lt_audio_engine_render_offline(
        request_json: *const c_char,
        on_progress: Option<LtRenderProgressCallback>,
        progress_ctx: *mut c_void,
    ) -> *const c_char;
    pub fn lt_audio_engine_load_samples(
        engine: *mut LtEngine,
        request_json: *const c_char,
    ) -> *const c_char;
    pub fn lt_audio_engine_trigger(engine: *mut LtEngine, kind: i32, index: i32, value: i32) -> i32;
    pub fn lt_audio_engine_source_cache_dir() -> *const c_char;
    pub fn lt_audio_engine_source_cache_size_bytes() -> u64;
    pub fn lt_audio_engine_purge_source_cache() -> u64;
    pub fn lt_audio_engine_purge_source_cache_ex(out_failed: *mut u32) -> u64;
    pub fn lt_audio_engine_release_cached_audio(engine: *mut LtEngine, keep_per_source: u32)
        -> u64;
}

// ── Stubs (no-link feature — tests only) ───────────────────────────────────
//
// These make the engine behave as an in-memory no-op so the Rust-side logic
// tests (session/state management in libretracks-desktop) run without the
// compiled C++ library or any audio hardware. They are NOT a simulation of
// the DSP — the real engine behaviour is covered by the C++ doctest suite
// (see docs/testing-engine-v2.md). Contract held here:
//   * create() returns a valid non-null handle that is never dereferenced.
//   * initialize()/shutdown()/send_command() succeed (LT_OK).
//   * snapshot()/diagnostics()/list_devices() return well-formed JSON so the
//     safe wrapper deserializes cleanly.

// A non-null, properly-aligned address used as the opaque handle. The handle
// is opaque (`LtEngine` is a zero-sized `[u8; 0]`) and every stub ignores it,
// so this pointer is never read or written — it only has to be non-null so
// `Engine::new()` treats creation as successful.
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
static STUB_ENGINE_HANDLE: u8 = 0;

#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_create() -> *mut LtEngine {
    (&STUB_ENGINE_HANDLE as *const u8 as *mut u8).cast::<LtEngine>()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_destroy(_: *mut LtEngine) {}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_initialize(_: *mut LtEngine) -> LtResult {
    LT_OK
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_shutdown(_: *mut LtEngine) -> LtResult {
    LT_OK
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_get_version(_: *mut LtEngine) -> *const c_char {
    b"0.0.0\0".as_ptr().cast()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_get_diagnostics(_: *mut LtEngine) -> *const c_char {
    b"{}\0".as_ptr().cast()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_send_command(_: *mut LtEngine, _: *const c_char) -> LtResult {
    LT_OK
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_service_control_thread(_: *mut LtEngine) {}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_poll_event(_: *mut LtEngine) -> *const c_char {
    std::ptr::null()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_take_problem() -> *const c_char {
    std::ptr::null()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_get_snapshot(_: *mut LtEngine) -> *const c_char {
    STUB_SNAPSHOT_CALLS.with(|calls| calls.set(calls.get() + 1));
    // The safe wrapper deserializes this into EngineSnapshot, which has a few
    // non-defaulted fields (current_frame, device, cpu, meters…). Returning a
    // bare "{}" fails to deserialize, so emit a fully-defaulted snapshot. The
    // CString is cached per thread so the returned pointer stays valid for the
    // duration of the call (the wrapper copies it immediately).
    use std::cell::RefCell;
    use std::ffi::CString;
    thread_local! {
        static SNAPSHOT_JSON: RefCell<Option<CString>> = const { RefCell::new(None) };
    }
    SNAPSHOT_JSON.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let json = serde_json::to_string(&crate::snapshot::EngineSnapshot::default())
                .unwrap_or_else(|_| "{}".to_string());
            *slot = Some(CString::new(json).unwrap_or_default());
        }
        slot.as_ref()
            .map(|s| s.as_ptr())
            .unwrap_or(std::ptr::null())
    })
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_get_meter_snapshot(engine: *mut LtEngine) -> *const c_char {
    lt_audio_engine_get_snapshot(engine)
}
/// Stub: sin motor no hay espectro (el RTA del editor de EQ se queda vacío).
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_read_track_spectrum(
    _: *mut LtEngine,
    _: *mut f32,
    _: i32,
) -> i32 {
    0
}

/// Stub: a fixed, recognisable reading (frame 48 000 at 48 kHz, stamped
/// 2 ms before "now", 480 samples of latency) so the Rust reading path is
/// tested without the engine.
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_get_audio_clock(
    engine: *mut LtEngine,
    out: *mut LtAudioClock,
) -> LtResult {
    if engine.is_null() || out.is_null() {
        return LT_ERR_INVALID_HANDLE;
    }
    *out = LtAudioClock {
        frame: 48_000,
        callback_steady_ns: 1_000_000_000,
        host_time_ns: 0,
        steady_now_ns: 1_002_000_000,
        blocks: 1,
        sample_rate: 48_000,
        moving: 1,
        output_latency_samples: 480,
        latency_reported: 1,
        fallback_active: 0,
        valid: 1,
    };
    LT_OK
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_list_devices(_: *mut LtEngine, _force_rescan: i32) -> *const c_char {
    b"[]\0".as_ptr().cast()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_set_channel_probe_callback(
    _: Option<LtChannelProbeCallback>,
    _: *mut c_void,
) {
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_probe_device_channels(_: *const c_char, _: *const c_char) -> *const c_char {
    c"{\"ok\":false,\"error\":\"engine not linked\"}".as_ptr()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_show_driver_control_panel(_: *const c_char) -> *const c_char {
    c"{\"ok\":false,\"error\":\"engine not linked\"}".as_ptr()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_get_source_peaks(
    _: *mut LtEngine,
    _: *const c_char,
    _: i32,
) -> *const c_char {
    b"{\"ok\":false,\"error\":\"no-link\"}\0".as_ptr().cast()
}

#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_get_source_peaks_window(
    _: *mut LtEngine,
    _: *const c_char,
    _: i64,
    _: i64,
    _: i32,
) -> LtSourcePeaksWindowView {
    LtSourcePeaksWindowView {
        data: std::ptr::null(),
        data_len: 0,
        sample_rate: 0,
        channel_count: 0,
        start_frame: 0,
        end_frame: 0,
        bucket_count: 0,
        ok: 0,
    }
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_capture_output_samples(_: *mut LtEngine) -> *const c_char {
    b"{\"ok\":false,\"error\":\"no-link\"}\0".as_ptr().cast()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_analyze_file_peaks(_: *const c_char, _: i32) -> *const c_char {
    b"{\"ok\":false,\"error\":\"no-link\"}\0".as_ptr().cast()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_recommend_worker_threads(_: i32) -> i32 {
    1
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_analyze_file_peaks_progressive(
    _: *const c_char,
    _: i32,
    _: Option<LtPeakProgressCallback>,
    _: *mut c_void,
) -> *const c_char {
    b"{\"ok\":false,\"error\":\"no-link\"}\0".as_ptr().cast()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_render_offline(
    _: *const c_char,
    _: Option<LtRenderProgressCallback>,
    _: *mut c_void,
) -> *const c_char {
    b"{\"ok\":false,\"error\":\"no-link\"}\0".as_ptr().cast()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_load_pad_clip(
    _: *mut LtEngine,
    _: *const c_char,
    _: *const c_char,
    _: i32,
    _: i32,
) -> i32 {
    1
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_trigger(_: *mut LtEngine, _: i32, _: i32, _: i32) -> i32 {
    STUB_TRIGGER_CALLS.with(|calls| calls.set(calls.get() + 1));
    0
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
thread_local! {
    /// Llamadas a los stubs en este hilo (test de que disparar no pide
    /// snapshot, plan drum-loops paso 04).
    pub static STUB_TRIGGER_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    pub static STUB_SNAPSHOT_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_load_samples(_: *mut LtEngine, _: *const c_char) -> *const c_char {
    c"{\"ok\":false,\"error\":\"engine not linked\",\"entries\":[]}".as_ptr()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_source_cache_dir() -> *const c_char {
    b"\0".as_ptr().cast()
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_source_cache_size_bytes() -> u64 {
    0
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_purge_source_cache() -> u64 {
    0
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_purge_source_cache_ex(out_failed: *mut u32) -> u64 {
    if !out_failed.is_null() {
        *out_failed = 0;
    }
    0
}
#[cfg(any(
    feature = "no-link",
    all(target_os = "android", not(lt_engine_android_link))
))]
pub unsafe fn lt_audio_engine_release_cached_audio(
    _engine: *mut LtEngine,
    _keep_per_source: u32,
) -> u64 {
    0
}
