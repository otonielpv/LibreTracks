//! Every command in this file is `(async)`. Going back to a plain
//! `#[tauri::command]` is a regression, not a style choice.
//!
//! Tauri runs a plain command inline in the IPC handler, i.e. on the main
//! thread: the GTK main loop that also drives WebKitGTK's rendering on Linux,
//! and the loop that owns the WebView2 host window on Windows. `(async)` only
//! picks the threadpool; the bodies stay synchronous.
//!
//! Why it matters here: `update_audio_settings` reopens the audio device
//! (measured at 2.5-7s), and the metronome / voice-guide / pad realtime
//! commands reach the engine under its lock.
//!
//! The realtime ones are streamed from sliders, so two can now be in flight
//! at once. The Settings handlers serialize them (newest value wins); see
//! `apps/desktop/src/features/transport/latestWinsStream.ts`.

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::infra::error::DesktopError;
use crate::infra::settings::{
    apply_decoding_cache_env, effective_decoding_cache_dir, legacy_decoding_cache_dirs,
    save_app_settings, AppSettings, AppSettingsStore,
};
use crate::state::DesktopState;
#[tauri::command(async)]
pub fn get_settings(settings_store: State<'_, AppSettingsStore>) -> Result<AppSettings, String> {
    settings_store.current().map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn save_settings(
    app: AppHandle,
    settings: AppSettings,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<AppSettings, String> {
    let previous_settings = settings_store
        .current()
        .map_err(|error| error.to_string())?;
    settings_store
        .set(settings.clone())
        .map_err(|error| error.to_string())?;
    save_app_settings(&app, &settings).map_err(|error| error.to_string())?;
    if previous_settings != settings {
        app.emit("settings:updated", settings.clone())
            .map_err(|error| error.to_string())?;
    }
    Ok(settings)
}

#[tauri::command(async)]
pub fn update_audio_settings(
    app: AppHandle,
    settings: AppSettings,
    settings_store: State<'_, AppSettingsStore>,
    state: State<'_, DesktopState>,
) -> Result<AppSettings, String> {
    let previous_settings = state
        .audio
        .current_settings()
        .map_err(|error| error.to_string())?;
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let next_settings = session
        .update_audio_settings(settings, &state.audio)
        .map_err(|error| crate::infra::error_log::log_command_err("update_audio_settings", error))?;
    drop(session);

    settings_store
        .set(next_settings.clone())
        .map_err(|error| error.to_string())?;

    // Before the port restarts: selecting "LibreTracks In" in the same save
    // that turns publishing on needs the port to exist already.
    if previous_settings.midi_virtual_port != next_settings.midi_virtual_port
        || previous_settings.midi_network_session != next_settings.midi_network_session
    {
        crate::midi::apply_platform_settings(&next_settings);
    }

    if previous_settings.selected_midi_device != next_settings.selected_midi_device {
        state
            .midi
            .restart(
                app.clone(),
                state.audio.command_sender(),
                next_settings.selected_midi_device.clone(),
            )
            .map_err(|error| error.to_string())?;
    }

    if previous_settings.selected_midi_output_device != next_settings.selected_midi_output_device {
        state
            .midi_output
            .restart(next_settings.selected_midi_output_device.clone())
            .map_err(|error| error.to_string())?;
    }

    if previous_settings != next_settings {
        app.emit("settings:updated", next_settings.clone())
            .map_err(|error| error.to_string())?;
    }

    Ok(next_settings)
}

/// Store + persist settings applied by a realtime command, and emit
/// `settings:updated` when they changed. Without the event a network guest,
/// the web remote and a redundancy backup never saw the host's own changes
/// made through these commands (voice-guide or pad routing, say), because
/// they follow the session through that event.
pub(crate) fn store_settings_and_notify(
    app: &AppHandle,
    settings_store: &AppSettingsStore,
    settings: &AppSettings,
) -> Result<(), String> {
    let previous = settings_store.current().map_err(|error| error.to_string())?;
    settings_store
        .set(settings.clone())
        .map_err(|error| error.to_string())?;
    save_app_settings(app, settings).map_err(|error| error.to_string())?;
    if &previous != settings {
        app.emit("settings:updated", settings.clone())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Save what one panel changed, over the settings as they are NOW. `copy` is
/// one of `AppSettings::copy_*_from`; the rest of `from` may be out of date.
pub(crate) fn store_panel_settings(
    app: &AppHandle,
    settings_store: &AppSettingsStore,
    audio: &crate::audio::engine::AudioController,
    from: &AppSettings,
    copy: fn(&mut AppSettings, &AppSettings),
) -> Result<AppSettings, String> {
    audio
        .patch_settings(|settings| copy(settings, from))
        .map_err(|error| error.to_string())?;
    let changed = settings_store
        .update(|settings| copy(settings, from))
        .map_err(|error| error.to_string())?;
    let settings = settings_store.current().map_err(|error| error.to_string())?;
    save_app_settings(app, &settings).map_err(|error| error.to_string())?;
    if changed {
        app.emit("settings:updated", settings.clone())
            .map_err(|error| error.to_string())?;
    }
    Ok(settings)
}

#[tauri::command(async)]
pub fn set_metronome_enabled_realtime(
    enabled: bool,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    state
        .audio
        .set_metronome_enabled_realtime(enabled)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn set_metronome_volume_realtime(
    volume: f64,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    state
        .audio
        .set_metronome_volume_realtime(volume)
        .map_err(|error| error.to_string())
}

/// Fader hot path: engine-only, with no voice-bank reload or settings write.
#[tauri::command(async)]
pub fn set_voice_guide_volume_realtime(
    volume: f64,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    state
        .audio
        .set_voice_guide_volume_realtime(volume)
        .map_err(|error| error.to_string())
}

/// Apply metronome sound settings (presets, pitch, subdivision) live without
/// reopening the audio device, and persist them. Used so tweaking the click
/// sound never pauses playback.
#[tauri::command(async)]
pub fn set_metronome_sound_realtime(
    app: AppHandle,
    settings: AppSettings,
    settings_store: State<'_, AppSettingsStore>,
    state: State<'_, DesktopState>,
) -> Result<AppSettings, String> {
    state
        .audio
        .set_metronome_sound_realtime(&settings)
        .map_err(|error| error.to_string())?;
    // Keep the in-memory engine settings in sync so a later device change
    // rebuilds with the right metronome config.
    store_panel_settings(
        &app,
        &settings_store,
        &state.audio,
        &settings,
        AppSettings::copy_metronome_from,
    )
}

/// Resolve the bundled voice-guide assets directory. In release the `voices`
/// folder ships under the Tauri resource dir; in dev it lives in the crate's
/// `resources/voices` source tree.
pub(crate) fn voice_guide_voices_dir(app: &AppHandle) -> Option<String> {
    use tauri::Manager;
    // Android: the WAV bank ships as Android assets and MainActivity copies it
    // to filesDir/voices on first run (Tauri's resource bundler doesn't ship
    // `resources` on Android, and the native decoder needs fopen-able paths).
    // filesDir maps to Tauri's app_local_data_dir.
    #[cfg(target_os = "android")]
    {
        // app_local_data_dir() is the app's data BASE (/data/data/<pkg>);
        // MainActivity copies to filesDir = <base>/files/voices.
        if let Ok(data_dir) = app.path().app_local_data_dir() {
            let copied = data_dir.join("files").join("voices");
            if copied.exists() {
                return copied.to_str().map(|s| s.to_string());
            }
        }
        return None;
    }

    #[cfg(not(target_os = "android"))]
    {
        if let Ok(resource_dir) = app.path().resource_dir() {
            let bundled = resource_dir.join("voices");
            if bundled.exists() {
                return bundled.to_str().map(|s| s.to_string());
            }
        }
        // Dev fallback: source tree relative to the crate manifest.
        let dev = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/voices");
        dev.to_str().map(|s| s.to_string())
    }
}

/// La carpeta de anuncios personalizados del usuario (`custom-cues` en los
/// datos de la app). Se crea si falta, para poder abrirla y meter WAV.
pub(crate) fn custom_cues_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    use tauri::Manager;
    let base = app
        .path()
        .app_local_data_dir()
        .or_else(|_| app.path().app_data_dir())
        .ok()?;
    let dir = base.join(libretracks_core::custom_cues::CUSTOM_CUES_DIR_NAME);
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

/// Apply voice-guide settings live (enabled/volume/lead bars/count-in/language)
/// and (re)load the clip bank for the selected language. Persists settings.
#[tauri::command(async)]
pub fn set_voice_guide_config_realtime(
    app: AppHandle,
    settings: AppSettings,
    settings_store: State<'_, AppSettingsStore>,
    state: State<'_, DesktopState>,
) -> Result<AppSettings, String> {
    // Load the bank first so the renderer has clips before it is enabled.
    let banks = super::languages::VoiceBanks::for_app(&app);
    if let Some((voices_dir, lang)) = banks.resolve(&settings.voice_guide_language) {
        state
            .audio
            .load_voice_guide_bank(&voices_dir, &lang)
            .map_err(|error| error.to_string())?;
    }
    state
        .audio
        .set_voice_guide_config_realtime(&settings)
        .map_err(|error| error.to_string())?;
    store_panel_settings(
        &app,
        &settings_store,
        &state.audio,
        &settings,
        AppSettings::copy_voice_guide_from,
    )
}

/// Un anuncio personalizado para el menú de tipos de marca.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomVoiceCueSummary {
    /// Nombre del WAV sin extensión: lo que guarda la marca (`cueName`).
    pub name: String,
    /// Cómo se enseña: «subir_intensidad_fuerte» → «Subir intensidad fuerte».
    pub label: String,
    /// Está en la carpeta del usuario (se puede borrar) y no en el paquete de
    /// voces del idioma.
    pub removable: bool,
}

/// Los anuncios personalizados (carpeta del usuario y WAV desconocidos de la
/// carpeta de cues del idioma). Si los archivos han cambiado recarga además el
/// banco de la voz guía, para que un WAV recién metido suene sin reiniciar.
#[tauri::command(async)]
pub fn list_custom_voice_cues(
    app: AppHandle,
    settings_store: State<'_, AppSettingsStore>,
    state: State<'_, DesktopState>,
) -> Result<Vec<CustomVoiceCueSummary>, String> {
    let settings = settings_store.current().map_err(|error| error.to_string())?;
    let (voices_dir, lang) = super::languages::VoiceBanks::for_app(&app)
        .resolve(&settings.voice_guide_language)
        .map_or((None, settings.voice_guide_language.clone()), |(dir, lang)| (Some(dir), lang));
    let user_dir = custom_cues_dir(&app);
    let cues = libretracks_core::custom_cues::scan_custom_cues(
        user_dir.as_deref(),
        voices_dir.as_deref().map(std::path::Path::new),
        &lang,
    );
    if let Some(voices_dir) = voices_dir {
        // Un banco que no carga no impide ver la lista.
        let _ = state
            .audio
            .load_voice_guide_bank(&voices_dir, &lang);
    }
    Ok(cues
        .into_iter()
        .map(|cue| CustomVoiceCueSummary {
            removable: user_dir.as_deref().is_some_and(|dir| cue.path.starts_with(dir)),
            name: cue.name,
            label: cue.label,
        })
        .collect())
}

/// Abre la carpeta de anuncios personalizados en el explorador de archivos.
#[tauri::command(async)]
pub fn open_custom_cues_folder(app: AppHandle) -> Result<String, String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = custom_cues_dir(&app).ok_or("no custom cues folder")?;
    let path = dir.to_string_lossy().into_owned();
    app.opener()
        .open_path(path.clone(), None::<&str>)
        .map_err(|error| error.to_string())?;
    Ok(path)
}

/// El nombre de un anuncio a partir del archivo elegido: sin extensión, sin
/// carpetas y sin los puntos iniciales que lo esconderían de la lista.
fn custom_cue_file_stem(file_name: &str) -> Option<String> {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let stem = base.rsplit_once('.').map_or(base, |(stem, _)| stem);
    let stem: String = stem
        .chars()
        .filter(|c| !c.is_control() && !r#"<>:"|?*"#.contains(*c))
        .collect();
    let stem = stem.trim().trim_start_matches('.').trim();
    (!stem.is_empty()).then(|| stem.to_string())
}

/// Un nombre libre en la carpeta: el de otro anuncio nunca se pisa, porque
/// puede ser la única copia de su grabación («intro» → «intro 2»).
fn free_cue_path(dir: &std::path::Path, stem: &str) -> std::path::PathBuf {
    (1..)
        .map(|n| match n {
            1 => dir.join(format!("{stem}.wav")),
            n => dir.join(format!("{stem} {n}.wav")),
        })
        .find(|path| !path.exists())
        .expect("an unused number")
}

fn import_custom_cue_files(
    dir: &std::path::Path,
    files: &[super::project::PickedImportFile],
) -> Result<(), String> {
    for file in files {
        let stem = custom_cue_file_stem(&file.name)
            .ok_or_else(|| format!("invalid file name: {}", file.name))?;
        super::pads::write_audio_as_wav(
            std::path::Path::new(&file.path),
            &free_cue_path(dir, &stem),
        )?;
    }
    Ok(())
}

/// Copia los audios elegidos a la carpeta de anuncios (en móvil, los de
/// [`pick_files_for_import`]). Lo que no es WAV (una nota de voz en M4A, un
/// MP3) se convierte.
///
/// [`pick_files_for_import`]: super::project::pick_files_for_import
#[tauri::command(async)]
pub fn import_custom_voice_cues(
    app: AppHandle,
    files: Vec<super::project::PickedImportFile>,
) -> Result<(), String> {
    let dir = custom_cues_dir(&app).ok_or("no custom cues folder")?;
    import_custom_cue_files(&dir, &files)
        .map_err(|error| crate::infra::error_log::log_command_err("import_custom_voice_cues", error))
}

fn delete_custom_cue_file(dir: &std::path::Path, name: &str) -> Result<(), String> {
    // El nombre sale de la lista, no se construye una ruta con él.
    let cue = libretracks_core::custom_cues::scan_custom_cues(Some(dir), None, "")
        .into_iter()
        .find(|cue| cue.name == name)
        .ok_or_else(|| format!("no custom cue named {name}"))?;
    std::fs::remove_file(&cue.path).map_err(|error| error.to_string())?;
    // Otro audio que llegue con ese nombre no hereda el que se le puso a este.
    libretracks_core::custom_cues::set_custom_cue_label(dir, name, "")
        .map_err(|error| error.to_string())
}

/// Cambia el nombre con el que se enseña un anuncio del usuario. El archivo se
/// queda como está: las marcas lo buscan por él.
#[tauri::command(async)]
pub fn rename_custom_voice_cue(app: AppHandle, name: String, label: String) -> Result<(), String> {
    let dir = custom_cues_dir(&app).ok_or("no custom cues folder")?;
    libretracks_core::custom_cues::set_custom_cue_label(&dir, &name, &label)
        .map_err(|error| error.to_string())
}

/// Hace sonar un anuncio por la salida de la voz guía, con o sin reproducción;
/// sin nombre, lo para. Devuelve cuántos segundos dura.
#[tauri::command(async)]
pub fn preview_custom_voice_cue(
    app: AppHandle,
    name: Option<String>,
    settings_store: State<'_, AppSettingsStore>,
    state: State<'_, DesktopState>,
) -> Result<f64, String> {
    let path = match name {
        None => None,
        Some(name) => {
            let settings = settings_store.current().map_err(|error| error.to_string())?;
            let bank = super::languages::VoiceBanks::for_app(&app)
                .resolve(&settings.voice_guide_language);
            let (voices_dir, lang) = bank.unwrap_or_default();
            let cue = libretracks_core::custom_cues::scan_custom_cues(
                custom_cues_dir(&app).as_deref(),
                (!voices_dir.is_empty()).then(|| std::path::Path::new(&voices_dir)),
                &lang,
            )
            .into_iter()
            .find(|cue| cue.name == name)
            .ok_or_else(|| format!("no custom cue named {name}"))?;
            Some(cue.path)
        }
    };
    state
        .audio
        .preview_voice_cue(path.as_deref())
        .map_err(|error| error.to_string())?;
    let seconds = path
        .and_then(|path| hound::WavReader::open(path).ok())
        .map(|wav| f64::from(wav.duration()) / f64::from(wav.spec().sample_rate.max(1)));
    Ok(seconds.unwrap_or(0.0))
}

/// Borra un anuncio de la carpeta del usuario.
#[tauri::command(async)]
pub fn delete_custom_voice_cue(app: AppHandle, name: String) -> Result<(), String> {
    let dir = custom_cues_dir(&app).ok_or("no custom cues folder")?;
    delete_custom_cue_file(&dir, &name)
}

#[cfg(test)]
mod custom_cue_import_tests {
    use super::*;
    use crate::commands::project::PickedImportFile;

    fn write_wav(path: &std::path::Path) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..4_800 {
            writer.write_sample((i % 100) as i16).unwrap();
        }
        writer.finalize().unwrap();
    }

    #[test]
    fn the_picked_file_name_becomes_a_safe_cue_name() {
        assert_eq!(custom_cue_file_stem("subir.v2.M4A").as_deref(), Some("subir.v2"));
        assert_eq!(custom_cue_file_stem("../../otra: cosa?.wav").as_deref(), Some("otra cosa"));
        assert_eq!(custom_cue_file_stem("..\\x.wav").as_deref(), Some("x"));
        assert_eq!(custom_cue_file_stem("sin_extension").as_deref(), Some("sin_extension"));
        assert_eq!(custom_cue_file_stem("...wav"), None);
    }

    #[test]
    fn imported_files_are_listed_and_can_be_deleted() {
        let root = std::env::temp_dir().join(format!("lt-cue-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("custom-cues");
        std::fs::create_dir_all(&dir).unwrap();
        // La copia del selector no tiene por qué llamarse como el documento.
        let picked = root.join("0.WAV");
        write_wav(&picked);
        let file = |name: &str, path: &std::path::Path| PickedImportFile {
            name: name.into(),
            path: path.to_string_lossy().into_owned(),
        };
        import_custom_cue_files(&dir, &[file("todos_arriba.WAV", &picked)]).unwrap();
        assert!(hound::WavReader::open(dir.join("todos_arriba.wav")).is_ok());

        let not_audio = root.join("nota.wav");
        std::fs::write(&not_audio, b"hola").unwrap();
        assert!(import_custom_cue_files(&dir, &[file("nota.wav", &not_audio)]).is_err());

        // Otro audio con el mismo nombre no pisa al primero.
        let original = std::fs::read(dir.join("todos_arriba.wav")).unwrap();
        import_custom_cue_files(&dir, &[file("todos_arriba.wav", &picked)]).unwrap();
        assert_eq!(std::fs::read(dir.join("todos_arriba.wav")).unwrap(), original);
        delete_custom_cue_file(&dir, "todos_arriba 2").unwrap();

        let names = || -> Vec<String> {
            libretracks_core::custom_cues::scan_custom_cues(Some(&dir), None, "")
                .into_iter()
                .map(|cue| cue.name)
                .collect()
        };
        assert_eq!(names(), ["todos_arriba"]);
        assert!(delete_custom_cue_file(&dir, "../0").is_err());
        delete_custom_cue_file(&dir, "todos_arriba").unwrap();
        assert!(names().is_empty());

        // El nombre puesto a mano se va con el archivo.
        import_custom_cue_files(&dir, &[file("ya.wav", &picked)]).unwrap();
        libretracks_core::custom_cues::set_custom_cue_label(&dir, "ya", "Ahora").unwrap();
        delete_custom_cue_file(&dir, "ya").unwrap();
        import_custom_cue_files(&dir, &[file("ya.wav", &picked)]).unwrap();
        let cues = libretracks_core::custom_cues::scan_custom_cues(Some(&dir), None, "");
        assert_eq!(cues[0].label, "Ya");
        let _ = std::fs::remove_dir_all(&root);
    }
}

// ---------------------------------------------------------------------------
// Storage volumes (Android: internal storage vs. the microSD card)
// ---------------------------------------------------------------------------

/// One app-specific external volume the user can send new sessions to.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageVolume {
    /// Absolute path of the app's directory on that volume. It is also the
    /// value stored in `session_storage_volume`.
    pub path: String,
    /// Android's own order: 0 is the built-in storage, the rest are removable
    /// (that is the documented contract of `getExternalFilesDirs`). The UI
    /// calls index 0 "Memoria interna".
    pub index: usize,
    /// Android's own name for the volume ("Tarjeta SD SanDisk", "Unidad
    /// USB…"), already localised. The index alone cannot tell a microSD card
    /// from a USB stick on OTG — both are just "removable" — so a fixed
    /// "Tarjeta SD" label mislabelled pen drives. `None` when Android does not
    /// say; the UI then uses a generic name.
    pub label: Option<String>,
    /// Free and total bytes, or `None` when the platform cannot answer.
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

/// What the Settings panel needs to draw the "dónde guardar las sesiones"
/// control — and to decide whether to draw it at all.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageVolumesInfo {
    /// Empty on every platform but Android, and on an Android device with no
    /// removable storage it holds a single entry. The UI hides the control
    /// unless there is a real choice to make.
    pub volumes: Vec<StorageVolume>,
    /// The volume the user picked, whether or not it is plugged in right now.
    pub selected: Option<String>,
    /// Where sessions are ACTUALLY being written. Differs from `selected` when
    /// the card has been pulled out — that is the case the UI has to explain
    /// instead of quietly writing somewhere else.
    pub effective: Option<String>,
    /// False when `selected` names a volume that is not available now.
    pub selected_available: bool,
}

#[tauri::command(async)]
#[allow(unused_variables)]
pub fn get_storage_volumes(
    app: AppHandle,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<StorageVolumesInfo, String> {
    let settings = settings_store.current().map_err(|e| e.to_string())?;
    let selected = settings.session_storage_volume.clone();

    #[cfg(target_os = "android")]
    {
        use crate::platform::android_storage;

        // Fresca, no la del arranque: un pendrive por OTG se enchufa y se quita
        // con la app abierta, y este es el momento en que el usuario mira.
        let volumes = android_storage::refresh_external_files_dirs()
            .iter()
            .enumerate()
            .map(|(index, dir)| {
                let space = android_storage::volume_space(dir);
                StorageVolume {
                    path: dir.to_string_lossy().into_owned(),
                    index,
                    label: android_storage::volume_description(dir),
                    free_bytes: space.map(|(free, _)| free),
                    total_bytes: space.map(|(_, total)| total),
                }
            })
            .collect();
        return Ok(StorageVolumesInfo {
            volumes,
            selected_available: android_storage::selected_volume_is_available(
                selected.as_deref(),
            ),
            effective: android_storage::selected_external_files_dir(selected.as_deref())
                .map(|dir| dir.to_string_lossy().into_owned()),
            selected,
        });
    }

    // Desktop and iOS have one place for their data and a real file dialog for
    // everything else; there is no choice to offer.
    #[cfg(not(target_os = "android"))]
    Ok(StorageVolumesInfo {
        volumes: Vec::new(),
        selected,
        effective: None,
        selected_available: true,
    })
}

/// Choose the volume NEW sessions are created on (`None` = primary).
///
/// Deliberately does not move anything: a session is gigabytes of audio, and
/// copying those between volumes behind the user's back on a modest phone is
/// not a setting change. The sessions already made keep opening because
/// `state::legacy_project_roots` lists every volume.
#[tauri::command(async)]
pub fn set_session_storage_volume(
    app: AppHandle,
    volume: Option<String>,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<AppSettings, String> {
    let mut next = settings_store.current().map_err(|e| e.to_string())?;
    next.session_storage_volume = volume.filter(|value| !value.is_empty());
    persist_settings(&app, &settings_store, next)
}

// ---------------------------------------------------------------------------
// Decoding cache (Ableton-style "Decoding Cache" preferences)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodingCacheInfo {
    /// Effective cache root. The engine writes `.rf64` files under
    /// `<dir>/source-cache`; waveform peaks live under `<dir>/waveform-cache`.
    pub dir: String,
    /// Bytes currently occupied by cache files on disk.
    pub size_bytes: u64,
    /// Configured maximum in GiB, or `None` for the automatic policy.
    pub max_gb: Option<u32>,
}

/// Persist one mutation to the settings store + disk and re-apply the cache env
/// so the change takes effect live. Emits `settings:updated` when changed.
fn persist_settings(
    app: &AppHandle,
    settings_store: &AppSettingsStore,
    next: AppSettings,
) -> Result<AppSettings, String> {
    let previous = settings_store.current().map_err(|e| e.to_string())?;
    settings_store
        .set(next.clone())
        .map_err(|e| e.to_string())?;
    save_app_settings(app, &next).map_err(|e| e.to_string())?;
    apply_decoding_cache_env(app, &next);
    if previous != next {
        app.emit("settings:updated", next.clone())
            .map_err(|e| e.to_string())?;
    }
    Ok(next)
}

#[tauri::command(async)]
pub fn get_decoding_cache_info(
    app: AppHandle,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<DecodingCacheInfo, String> {
    let settings = settings_store.current().map_err(|e| e.to_string())?;
    let dir = effective_decoding_cache_dir(&app, &settings);
    Ok(DecodingCacheInfo {
        dir: dir.to_string_lossy().replace('\\', "/"),
        // Cache sitting in a root we no longer write to counts too, or the
        // user is shown "0 B" over gigabytes they have no way to reach.
        size_bytes: lt_audio_engine_v2::decoding_cache_size_bytes()
            + waveform_cache_size_bytes()
            + crate::audio::pitch_prerender::cache_dir()
                .map(|dir| files_size_bytes(&dir))
                .unwrap_or(0)
            + cache_roots_size_bytes(&legacy_decoding_cache_dirs(&app, &dir)),
        max_gb: settings.decoding_cache_max_gb,
    })
}

/// Set (or clear, with `None`) the decoding-cache folder. Existing files in the
/// old folder are left untouched (matches Ableton Live) — they are reclaimed by
/// LRU eviction or a manual purge.
#[tauri::command(async)]
pub fn set_decoding_cache_dir(
    app: AppHandle,
    dir: Option<String>,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<AppSettings, String> {
    let dir = dir.filter(|d| !d.trim().is_empty());
    if let Some(ref path) = dir {
        let meta =
            std::fs::metadata(path).map_err(|e| format!("cache folder is not accessible: {e}"))?;
        if !meta.is_dir() {
            return Err("selected path is not a directory".into());
        }
    }
    let mut next = settings_store.current().map_err(|e| e.to_string())?;
    next.decoding_cache_dir = dir;
    persist_settings(&app, &settings_store, next)
}

/// Set (or clear, with `None` = automatic) the decoding-cache size cap in GiB.
#[tauri::command(async)]
pub fn set_decoding_cache_max_gb(
    app: AppHandle,
    max_gb: Option<u32>,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<AppSettings, String> {
    // 0 is meaningless as a cap here (the engine treats env=0 as "disabled",
    // which we don't expose); normalise it to the automatic policy instead.
    let max_gb = max_gb.filter(|gb| *gb > 0);
    let mut next = settings_store.current().map_err(|e| e.to_string())?;
    next.decoding_cache_max_gb = max_gb;
    persist_settings(&app, &settings_store, next)
}

/// The per-file waveform cache directory, alongside the engine's PCM cache under
/// the same configurable root (`<cache_root>/waveform-cache`). Returns None when
/// the engine reports no path (e.g. the no-link test build).
fn waveform_cache_dir() -> Option<std::path::PathBuf> {
    let engine_dir = lt_audio_engine_v2::decoding_cache_dir();
    if engine_dir.is_empty() {
        return None;
    }
    // engine_dir is `<root>/source-cache`; the waveform cache is a sibling.
    let root = std::path::Path::new(&engine_dir).parent()?;
    Some(root.join("waveform-cache"))
}

/// Total bytes occupied by the per-file waveform cache on disk.
fn waveform_cache_size_bytes() -> u64 {
    let Some(dir) = waveform_cache_dir() else {
        return 0;
    };
    files_size_bytes(&dir)
}

/// Bytes held by whole cache ROOTS — used for the ones this build no longer
/// writes to (Android's old internal-storage location). Both subfolders count:
/// the engine's PCM cache and the waveform peaks sit side by side under a root.
fn cache_roots_size_bytes(roots: &[std::path::PathBuf]) -> u64 {
    roots
        .iter()
        .flat_map(cache_subdirs)
        .map(|dir| files_size_bytes(&dir))
        .sum()
}

/// The two folders a cache root holds. Named here rather than spelled out at
/// each call site so the size readout and the purge can never disagree about
/// what a root contains.
fn cache_subdirs(root: &std::path::PathBuf) -> [std::path::PathBuf; 2] {
    [root.join("source-cache"), root.join("waveform-cache")]
}

/// Bytes of the FILES directly inside `dir`. Missing folder → 0.
fn files_size_bytes(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum()
}

/// Delete every file in the waveform cache directory.
/// Returns `(bytes_freed, files_that_could_not_be_deleted)`.
fn purge_waveform_cache() -> (u64, u32) {
    let Some(dir) = waveform_cache_dir() else {
        return (0, 0);
    };
    purge_files_in(&dir)
}

/// Same for whole roots — see [`cache_roots_size_bytes`].
fn purge_cache_roots(roots: &[std::path::PathBuf]) -> (u64, u32) {
    let mut freed = 0u64;
    let mut failed = 0u32;
    for dir in roots.iter().flat_map(cache_subdirs) {
        let (dir_freed, dir_failed) = purge_files_in(&dir);
        freed += dir_freed;
        failed += dir_failed;
    }
    (freed, failed)
}

/// Delete the files directly inside `dir`.
/// Returns `(bytes_freed, files_that_could_not_be_deleted)`.
fn purge_files_in(dir: &std::path::Path) -> (u64, u32) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut freed = 0u64;
    let mut failed = 0u32;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            freed += meta.len();
        } else {
            failed += 1;
        }
    }
    (freed, failed)
}

/// Outcome of a cache purge. `files_in_use` is what makes a blocked purge
/// distinguishable from an already-empty cache.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeCacheResult {
    /// Bytes actually reclaimed.
    pub freed_bytes: u64,
    /// Files that could not be deleted because something holds them open.
    pub files_in_use: u32,
}

/// Delete all on-disk caches the decoding-cache setting governs: the engine's
/// PCM cache files plus the per-file waveform `.ltpeaks`.
///
/// Reports `files_in_use` rather than silently returning 0: while a session is
/// loaded the engine streams audio straight out of the PCM cache files, and on
/// Windows an open file cannot be deleted. Every file then fails to unlink and
/// the old signature reported "0 bytes freed", which reads as "nothing to
/// clean" — the user clicks Clear cache, sees no change, and concludes the
/// button is broken. It isn't; the files are in use.
#[tauri::command(async)]
pub fn purge_decoding_cache(
    app: AppHandle,
    settings_store: State<'_, AppSettingsStore>,
) -> Result<PurgeCacheResult, String> {
    let settings = settings_store.current().map_err(|e| e.to_string())?;
    let effective = effective_decoding_cache_dir(&app, &settings);

    let (pcm_freed, pcm_failed) = lt_audio_engine_v2::purge_decoding_cache_detailed();
    let (wave_freed, wave_failed) = purge_waveform_cache();
    // Audio de «cambio de tono preparado»: el que esté sonando sigue abierto
    // y cuenta como en uso, como la caché PCM.
    let (pitch_freed, pitch_failed) = crate::audio::pitch_prerender::cache_dir()
        .map(|dir| purge_files_in(&dir))
        .unwrap_or((0, 0));
    // Nothing holds the legacy files open (we stopped writing there), so this
    // is the one route by which they can ever be reclaimed.
    let (legacy_freed, legacy_failed) =
        purge_cache_roots(&legacy_decoding_cache_dirs(&app, &effective));
    Ok(PurgeCacheResult {
        freed_bytes: pcm_freed + wave_freed + pitch_freed + legacy_freed,
        files_in_use: pcm_failed + wave_failed + pitch_failed + legacy_failed,
    })
}

#[cfg(test)]
mod cache_root_tests {
    use super::{cache_roots_size_bytes, purge_cache_roots};
    use std::fs;
    use std::path::PathBuf;

    /// A cache root as it looks on disk: the engine's PCM files and the
    /// waveform peaks side by side.
    fn populated_root(root: &PathBuf) {
        fs::create_dir_all(root.join("source-cache")).unwrap();
        fs::create_dir_all(root.join("waveform-cache")).unwrap();
        fs::write(root.join("source-cache").join("a.rf64"), vec![0u8; 300]).unwrap();
        fs::write(root.join("waveform-cache").join("a.ltpeaks"), vec![0u8; 200]).unwrap();
        // Not ours to count or delete: only the two known subfolders are.
        fs::write(root.join("unrelated.txt"), vec![0u8; 999]).unwrap();
    }

    /// Android moved the cache off internal storage. What the old builds left
    /// there has to keep showing up in the size readout, or the user is told
    /// "0 B" over gigabytes they cannot reach any other way.
    #[test]
    fn a_root_we_no_longer_write_to_still_counts_towards_the_size() {
        let temp = tempfile::tempdir().unwrap();
        let legacy = temp.path().join("legacy-cache");
        populated_root(&legacy);

        assert_eq!(cache_roots_size_bytes(&[legacy]), 500);
    }

    #[test]
    fn clearing_the_cache_reclaims_those_roots_too() {
        let temp = tempfile::tempdir().unwrap();
        let legacy = temp.path().join("legacy-cache");
        populated_root(&legacy);

        let (freed, in_use) = purge_cache_roots(std::slice::from_ref(&legacy));

        assert_eq!((freed, in_use), (500, 0));
        assert_eq!(cache_roots_size_bytes(std::slice::from_ref(&legacy)), 0);
        // The folders stay (the engine recreates files in them); anything that
        // is not one of the two cache subfolders is left alone.
        assert!(legacy.join("unrelated.txt").is_file());
    }

    /// No legacy root (every platform but a migrated Android) must cost
    /// nothing and report nothing.
    #[test]
    fn no_legacy_roots_is_not_an_error() {
        assert_eq!(cache_roots_size_bytes(&[]), 0);
        assert_eq!(purge_cache_roots(&[]), (0, 0));
    }

    /// A root that was never created (fresh install, or the fallback path was
    /// never used) must not look like a failure.
    #[test]
    fn a_missing_root_is_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("never-existed");

        assert_eq!(cache_roots_size_bytes(std::slice::from_ref(&missing)), 0);
        assert_eq!(purge_cache_roots(&[missing]), (0, 0));
    }
}
