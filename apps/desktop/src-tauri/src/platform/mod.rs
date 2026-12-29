//! Platform / OS integration shims: the synchronous native file dialog
//! (`file_dialog`), on-demand OS resource sampling (`resource_monitor`), the
//! Linux WebKitGTK white-screen mitigation (`linux_webkit`), the macOS
//! security-scoped bookmarks that keep session-folder access across reopens and
//! updates (`macos_bookmarks`), the SAF document-id parsing that turns a picked
//! `content://` URI into a name a person recognises (`document_name`), and the
//! Android-only Storage Access Framework
//! file flows (`mobile_files`), JNI output-device enumeration
//! (`android_audio_devices`), the JNI memory-pressure handler
//! (`android_memory`) and the external-storage lookup that decides where
//! sessions live (`android_storage`).
//!
//! [`windows_firewall`] es el que mira si el cortafuegos deja pasar a
//! LibreTracks Remote y, si no, crea la regla con una sola elevacion.
//!
//! The two mobile credential stores (`android_token_store`, `ios_token_store`)
//! sit here for the same reason: they hold the cloud refresh token, and the
//! `keyring` crate that covers every desktop OS has no backend for either.
//!
//! [`append_platform_output_devices`] is the one seam the audio layer uses to
//! fold the Android-only endpoint enumeration into an engine device list.

pub mod document_name;
pub mod file_dialog;
pub mod linux_webkit;
pub mod macos_bookmarks;
pub mod resource_monitor;
pub mod thread_priority;

// Compilado en todos los sistemas por el mismo motivo que `windows_firewall`:
// es la logica de "que volumen toca" del paso 05, la unica parte que puede
// equivocarse, y detras de un `cfg(target_os = "android")` no la mira ningun
// `cargo check` ni ningun test de escritorio.
pub mod storage_volumes;

// Misma razon que el anterior: reconocer la FORMA de una ruta de asset (un
// `content://` de Android frente a una ruta de fichero) decide si borrar un
// asset le borra bytes al usuario, y detras de un `cfg` no lo mira ningun test.
pub mod content_uri;

// Igual: decide qué carpeta borra «Borrar sesión» en iOS.
pub mod ios_container;

// Cuándo recargar la UI de iOS/macOS si muere el proceso de WebKit; el
// presupuesto se prueba en todos los sistemas.
pub mod web_content_guard;

// Compilado en todos los sistemas a proposito: solo el lanzamiento del proceso
// es de Windows, y dejar el modulo entero tras un `cfg` significaria que ningun
// `cargo check` de macOS/Linux mira su logica. Ver la cabecera del modulo.
pub mod windows_firewall;

// El modo del comando `set_screen_orientation`; lo nativo va en
// `android_orientation` e `ios_orientation`.
pub mod screen_orientation;

#[cfg(target_os = "ios")]
pub mod ios_link;
#[cfg(target_os = "ios")]
pub mod ios_token_store;
#[cfg(target_os = "ios")]
pub mod ios_video;
#[cfg(target_os = "ios")]
pub mod ios_orientation;
#[cfg(target_os = "ios")]
pub mod ios_webview;

#[cfg(target_os = "android")]
pub mod android_audio_devices;
#[cfg(target_os = "android")]
pub mod android_content_uri;
#[cfg(target_os = "android")]
pub mod android_create_document;
#[cfg(target_os = "android")]
pub mod android_library_tree;
#[cfg(target_os = "android")]
pub mod android_external_project;
#[cfg(target_os = "android")]
pub mod android_memory;
#[cfg(target_os = "android")]
pub mod android_device_name;
#[cfg(target_os = "android")]
pub mod android_multicast;
#[cfg(target_os = "android")]
pub mod android_wifi_latency;
#[cfg(target_os = "android")]
pub mod android_orientation;
#[cfg(target_os = "android")]
pub mod android_store_review;
#[cfg(target_os = "android")]
pub mod android_persistable_pick;
#[cfg(target_os = "android")]
pub mod android_visibility;
#[cfg(target_os = "android")]
pub mod android_storage;
#[cfg(target_os = "android")]
pub mod android_storage_events;
#[cfg(target_os = "android")]
pub mod android_token_store;
#[cfg(target_os = "android")]
pub mod android_video;
#[cfg(target_os = "android")]
pub mod mobile_files;

/// Append the output endpoints the audio engine's own backend cannot see.
///
/// Only Android has any. Its Oboe backend knows the AAudio *default route* and
/// nothing else (see `audio_device_manager_oboe.cpp::list_devices`), so a
/// plugged-in USB interface / Bluetooth headset exists only behind
/// `AudioManager.getDevices()` — the JNI enumeration in
/// [`android_audio_devices`]. Everywhere else the engine enumerates the
/// hardware itself and this is a no-op.
///
/// Call this on EVERY engine device list that feeds a decision — the Settings
/// list AND the "is my saved device still there?" probe in `apply_settings`.
/// Merging it into only one of them is exactly how a USB interface stayed
/// invisible on Android while the enumeration itself worked fine.
pub fn append_platform_output_devices(devices: &mut Vec<lt_audio_engine_v2::DeviceInfo>) {
    #[cfg(target_os = "android")]
    let extra = android_audio_devices::enumerate_output_devices();
    #[cfg(not(target_os = "android"))]
    let extra: Vec<lt_audio_engine_v2::DeviceInfo> = Vec::new();
    merge_output_devices(devices, extra);
}

/// The merge itself, split from the `cfg`-gated enumeration above so it is
/// exercised on every host. Android-only code is compiled by nothing in the
/// desktop test run (`cargo check` on Windows/macOS/Linux skips the whole
/// module), so anything testable has to live outside the `cfg`.
fn merge_output_devices(
    devices: &mut Vec<lt_audio_engine_v2::DeviceInfo>,
    extra: Vec<lt_audio_engine_v2::DeviceInfo>,
) {
    for device in extra {
        // Engine entries stay authoritative on an id collision: the engine
        // knows the negotiated rate/buffer of an endpoint it actually opened,
        // the enumeration only ever knows the name and channel count.
        if !devices.iter().any(|d| d.device_id == device.device_id) {
            devices.push(device);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lt_audio_engine_v2::DeviceInfo;

    fn device(id: &str, name: &str) -> DeviceInfo {
        DeviceInfo {
            device_id: id.to_string(),
            device_name: name.to_string(),
            backend: "oboe".to_string(),
            sample_rate: 0,
            buffer_size: 0,
            output_channel_count: 2,
            output_channel_names: Vec::new(),
            supported_sample_rates: Vec::new(),
            last_error: String::new(),
            fallback_active: false,
            output_suspended: false,
            output_latency_samples: 0,
            output_latency_seconds: 0.0,
            latency_reported: false,
            pilot_tone_active: false,
            pilot_tone_error: String::new(),
        }
    }

    #[test]
    fn platform_endpoints_are_appended_after_the_engine_entry() {
        // The engine's own entry is the empty-id "system default" and must stay
        // first: the Settings UI renders index 0 as the default option.
        let mut devices = vec![device("", "Salida de audio del sistema (AAudio)")];
        merge_output_devices(
            &mut devices,
            vec![device("2", "Altavoz"), device("27", "USB - Scarlett 2i2")],
        );

        let ids: Vec<&str> = devices.iter().map(|d| d.device_id.as_str()).collect();
        assert_eq!(ids, ["", "2", "27"]);
    }

    #[test]
    fn a_colliding_id_keeps_the_engine_entry() {
        let mut devices = vec![device("27", "engine view of the interface")];
        merge_output_devices(&mut devices, vec![device("27", "enumerated view")]);

        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].device_name, "engine view of the interface");
    }
}
