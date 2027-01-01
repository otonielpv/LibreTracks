//! Host-side probing of a driver's output channels (see
//! native/audio-engine-v2/include/lt_engine/devices/external_channel_probe.h).
//!
//! The engine learns an ASIO device's outputs by loading its driver. Some
//! drivers end the whole process while loading, so the desktop app installs a
//! probe here that runs the load in a child process instead.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

use crate::ffi::{
    lt_audio_probe_device_channels, lt_audio_set_channel_probe_callback,
    lt_audio_show_driver_control_panel,
};

/// What the host answers when the engine asks it to probe a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelProbeAnswer {
    /// The host did not probe it; the engine probes in-process (guarded).
    NotHandled,
    /// The JSON answer, in the format of [`probe_device_channels`]:
    /// `{"ok":true,"names":[...]}` or `{"ok":false,"error":"..."}`.
    Json(String),
}

pub type ChannelProbe = Box<dyn Fn(&str, &str) -> ChannelProbeAnswer + Send + Sync>;

fn slot() -> &'static Mutex<Option<ChannelProbe>> {
    static SLOT: OnceLock<Mutex<Option<ChannelProbe>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Install (Some) or remove (None) the process-wide channel probe.
pub fn set_channel_probe(probe: Option<ChannelProbe>) {
    let installed = probe.is_some();
    *slot().lock().unwrap_or_else(|e| e.into_inner()) = probe;
    unsafe {
        lt_audio_set_channel_probe_callback(
            if installed { Some(trampoline) } else { None },
            std::ptr::null_mut(),
        );
    }
}

/// Run the installed probe. Public so the host's own tests can drive it the
/// way the engine does.
pub fn answer_probe(backend: &str, device_name: &str) -> ChannelProbeAnswer {
    let guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(probe) => probe(backend, device_name),
        None => ChannelProbeAnswer::NotHandled,
    }
}

/// Copy `json` into the engine's buffer, NUL-terminated, cut at a char
/// boundary if it does not fit (the engine then reports a parse failure).
fn write_answer(json: &str, out: &mut [u8]) {
    if out.is_empty() {
        return;
    }
    let mut len = json.len().min(out.len() - 1);
    while len > 0 && !json.is_char_boundary(len) {
        len -= 1;
    }
    out[..len].copy_from_slice(&json.as_bytes()[..len]);
    out[len] = 0;
}

unsafe extern "C" fn trampoline(
    _ctx: *mut c_void,
    backend: *const c_char,
    device_name: *const c_char,
    out_json: *mut c_char,
    out_capacity: i32,
) -> i32 {
    if backend.is_null() || device_name.is_null() || out_json.is_null() || out_capacity <= 0 {
        return 0;
    }
    let backend = CStr::from_ptr(backend).to_string_lossy().into_owned();
    let device_name = CStr::from_ptr(device_name).to_string_lossy().into_owned();
    // A panic must not unwind into C++.
    let answer = std::panic::catch_unwind(|| answer_probe(&backend, &device_name))
        .unwrap_or(ChannelProbeAnswer::NotHandled);
    match answer {
        ChannelProbeAnswer::NotHandled => 0,
        ChannelProbeAnswer::Json(json) => {
            let out = std::slice::from_raw_parts_mut(out_json.cast::<u8>(), out_capacity as usize);
            write_answer(&json, out);
            1
        }
    }
}

/// Probe ONE device in this process, with no engine. This is what the probe
/// child process runs; the parent never calls it for a driver it distrusts.
pub fn probe_device_channels(backend: &str, device_name: &str) -> String {
    let (Ok(backend), Ok(device_name)) = (CString::new(backend), CString::new(device_name)) else {
        return r#"{"ok":false,"error":"name contains a NUL byte"}"#.to_string();
    };
    let ptr = unsafe { lt_audio_probe_device_channels(backend.as_ptr(), device_name.as_ptr()) };
    if ptr.is_null() {
        return r#"{"ok":false,"error":"probe returned null"}"#.to_string();
    }
    unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
}

/// Show an ASIO driver's settings window; returns when it is closed. Blocks
/// and runs a message loop: only the panel child process calls it. Answers
/// `{"ok":true}` or `{"ok":false,"error":"..."}`.
pub fn show_driver_control_panel(device_name: &str) -> String {
    let Ok(device_name) = CString::new(device_name) else {
        return r#"{"ok":false,"error":"name contains a NUL byte"}"#.to_string();
    };
    let ptr = unsafe { lt_audio_show_driver_control_panel(device_name.as_ptr()) };
    if ptr.is_null() {
        return r#"{"ok":false,"error":"control panel returned null"}"#.to_string();
    }
    unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The probe is process-wide: tests that install one must not overlap.
    static PROBE_TESTS: Mutex<()> = Mutex::new(());

    #[test]
    fn write_answer_terminates_and_cuts_at_char_boundary() {
        let mut out = [0xffu8; 5];
        write_answer("ab\u{e9}cd", &mut out); // 'é' is 2 bytes at 2..4
        // 4 bytes fit; byte 4 would split nothing, so "abé" is kept.
        assert_eq!(&out[..5], b"ab\xc3\xa9\0");

        let mut out = [0xffu8; 4];
        write_answer("ab\u{e9}cd", &mut out); // only 3 fit: drop the half 'é'
        assert_eq!(&out[..3], b"ab\0");
    }

    #[test]
    fn trampoline_reports_not_handled_without_a_probe() {
        let _serial = PROBE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        set_channel_probe(None);
        let mut buf = [0u8; 64];
        let handled = unsafe {
            trampoline(
                std::ptr::null_mut(),
                c"ASIO".as_ptr(),
                c"Some driver".as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len() as i32,
            )
        };
        assert_eq!(handled, 0);
    }

    #[test]
    fn trampoline_passes_names_and_copies_the_answer() {
        let _serial = PROBE_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        set_channel_probe(Some(Box::new(|backend, name| {
            ChannelProbeAnswer::Json(format!(r#"{{"ok":false,"error":"{backend}/{name}"}}"#))
        })));
        let mut buf = [0u8; 128];
        let handled = unsafe {
            trampoline(
                std::ptr::null_mut(),
                c"ASIO".as_ptr(),
                c"Bad Driver".as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len() as i32,
            )
        };
        set_channel_probe(None);
        assert_eq!(handled, 1);
        let text = CStr::from_bytes_until_nul(&buf).unwrap().to_str().unwrap();
        assert_eq!(text, r#"{"ok":false,"error":"ASIO/Bad Driver"}"#);
    }
}
