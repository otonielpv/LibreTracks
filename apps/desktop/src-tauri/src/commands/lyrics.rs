//! Letra en proyección (plan lyrics-sync): ajustes, prueba de conexión,
//! vínculo de cada canción y estado. Todo el HTTP sale de Rust: el WebView no
//! habla nunca con el programa de letras (en Android release el cleartext del
//! WebView está bloqueado).

use libretracks_core::lyrics_config::{uses_token, LyricsConfig};
use libretracks_core::{LyricsSoftware, RegionLyrics};
use libretracks_lyrics::clients::{client_for, Connection, LyricsClient, Presentation, ProbeInfo};
use libretracks_lyrics::report::{region_report, RegionReport};
use libretracks_lyrics::scan::{self, FoundProgram};
use libretracks_lyrics::thumbs::ThumbCache;
use libretracks_lyrics::worker::{LyricsStatus, WorkerInput};
use libretracks_lyrics::LyricsError;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::infra::error::DesktopError;
use crate::lyrics::{config, connection_for, load_token, save_token, LyricsService};
use crate::models::TransportSnapshot;
use crate::state::DesktopState;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsConfigView {
    pub config: LyricsConfig,
    /// Whether a token is stored for the selected program (never the token).
    pub has_token: bool,
}

fn current_config(service: &LyricsService) -> LyricsConfig {
    service
        .config
        .lock()
        .map(|config| config.clone())
        .unwrap_or_default()
}

fn config_view(app: &AppHandle, service: &LyricsService) -> LyricsConfigView {
    let config = current_config(service);
    let has_token = config
        .software
        .filter(|software| uses_token(*software))
        .and_then(|software| load_token(app, software))
        .is_some();
    LyricsConfigView { config, has_token }
}

#[tauri::command(async)]
pub fn lyrics_get_config(app: AppHandle, service: State<'_, LyricsService>) -> LyricsConfigView {
    config_view(&app, &service)
}

/// Guarda los ajustes. `token`: `None` deja el guardado; `Some("")` lo borra.
#[tauri::command(async)]
pub fn lyrics_save_config(
    app: AppHandle,
    service: State<'_, LyricsService>,
    config: LyricsConfig,
    token: Option<String>,
) -> Result<LyricsConfigView, String> {
    if let (Some(software), Some(token)) = (config.software, token.as_deref()) {
        if uses_token(software) {
            save_token(&app, software, token)?;
        }
    }
    let resumed = {
        let mut slot = service
            .config
            .lock()
            .map_err(|_| "lyrics config poisoned".to_string())?;
        let resumed = slot.paused && !config.paused;
        *slot = config;
        config::save(&app, &slot);
        resumed
    };
    service.apply(&app);
    if resumed {
        take_over(&app);
    }
    Ok(config_view(&app, &service))
}

fn take_over(app: &AppHandle) {
    let state = app.state::<DesktopState>();
    let locked = state.session.lock();
    if let Ok(mut session) = locked {
        session.lyrics_take_over();
    }
}

/// «Probar conexión» con lo que hay en el formulario, sin guardarlo.
/// `token: None` usa el guardado.
#[tauri::command(async)]
pub async fn lyrics_probe(
    app: AppHandle,
    software: LyricsSoftware,
    host: String,
    port: u16,
    token: Option<String>,
) -> Result<ProbeInfo, LyricsError> {
    let token = match token {
        Some(token) if !token.trim().is_empty() => Some(token.trim().to_string()),
        _ if uses_token(software) => load_token(&app, software),
        _ => None,
    };
    let client = client_for(
        software,
        Connection {
            host: host.trim().to_string(),
            port,
            token,
        },
    )?;
    client.probe().await
}

/// Bonjour type ProPresenter advertises for ProPresenter Remote; the network
/// API answers on the same port. Not verified on a real install: whatever it
/// finds is checked with `GET /version` before it is listed. iOS only browses
/// types listed in `NSBonjourServices` (Info.ios.plist): keep both in step.
const PROPRESENTER_SERVICE: &str = "_pro7proremote._tcp";
/// Long enough for a LAN mDNS answer and its resolve; runs alongside nothing
/// else the user waits for, the sweep comes right after.
const MDNS_WAIT: std::time::Duration = std::time::Duration::from_millis(1_500);

/// ProPresenter instances seen over mDNS: mdns-sd on desktop and Android
/// (Android holding the multicast lock meanwhile), the system's Bonjour on
/// iOS, where raw multicast needs an entitlement.
fn propresenter_by_mdns() -> Vec<(std::net::IpAddr, u16)> {
    #[cfg(target_os = "ios")]
    {
        crate::platform::ios_link::lyrics_browse_once(PROPRESENTER_SERVICE, MDNS_WAIT)
    }
    #[cfg(not(target_os = "ios"))]
    {
        crate::link::discovery::hold_multicast_for_scan(true);
        let found = libretracks_link::discovery::browse_once(
            &format!("{PROPRESENTER_SERVICE}.local."),
            MDNS_WAIT,
        );
        crate::link::discovery::hold_multicast_for_scan(false);
        found
    }
}

/// «Buscar en la red»: the program on this device or the local /24 (same
/// idea as the network sessions' probe sweep, over TCP on the program's
/// port). `port`: the one in the form, swept as well as the default. The
/// same on desktop, Android and iOS (plain unicast; iOS asks for the Local
/// Network permission the first time).
#[tauri::command(async)]
pub async fn lyrics_scan(software: LyricsSoftware, port: Option<u16>) -> Vec<FoundProgram> {
    let own = libretracks_link::net::local_ip();
    let own_v4 = match own {
        Some(std::net::IpAddr::V4(v4)) => Some(v4),
        _ => None,
    };
    let hosts = scan::sweep_hosts(own_v4);
    let ports = scan::sweep_ports(software, port);
    let extra = if software == LyricsSoftware::ProPresenter {
        tauri::async_runtime::spawn_blocking(propresenter_by_mdns)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    scan::scan(software, hosts, ports, extra, own).await
}

fn configured_client(
    app: &AppHandle,
    service: &LyricsService,
) -> Result<(LyricsSoftware, Box<dyn LyricsClient>), LyricsError> {
    let config = current_config(service);
    let (software, connection) =
        connection_for(app, &config).ok_or_else(|| LyricsError::Unexpected {
            detail: "elige el programa de letras y su puerto".into(),
        })?;
    Ok((software, client_for(software, connection)?))
}

#[tauri::command(async)]
pub async fn lyrics_list_presentations(
    app: AppHandle,
    service: State<'_, LyricsService>,
) -> Result<Vec<Presentation>, LyricsError> {
    let (_, client) = configured_client(&app, &service)?;
    client.list_presentations().await
}

/// Crea en el programa una presentación NUEVA con la letra de la canción
/// (solo FreeShow). Nunca modifica una que ya exista.
#[tauri::command(async)]
pub async fn lyrics_create_presentation(
    app: AppHandle,
    service: State<'_, LyricsService>,
    name: String,
    text: String,
) -> Result<Presentation, LyricsError> {
    let (_, client) = configured_client(&app, &service)?;
    client.create_presentation(&name, &text).await
}

/// A song's lyrics as a file for the program to import.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsFile {
    pub name: String,
    /// "xml" (OpenLyrics), "txt" or "pro" (ProPresenter).
    pub extension: String,
    #[serde(default)]
    pub text: String,
    /// Instead of `text`, for a file that is not text ("pro").
    #[serde(default)]
    pub bytes: Option<Vec<u8>>,
}

impl LyricsFile {
    fn file_name(&self) -> String {
        format!(
            "{}.{}",
            crate::commands::render::sanitize_file_name(&self.name),
            self.extension
        )
    }

    fn contents(&self) -> &[u8] {
        self.bytes.as_deref().unwrap_or(self.text.as_bytes())
    }
}

/// Guarda la letra de una canción donde elija el usuario. `false` si cancela.
#[tauri::command]
pub async fn lyrics_save_file(app: AppHandle, file: LyricsFile) -> Result<bool, String> {
    let Some(target) = crate::commands::project::pick_export_target_async(
        &app,
        &crate::infra::ui_text::ui_text("nativeDialogs.saveLyrics"),
        &file.extension.to_uppercase(),
        &[&file.extension],
        &file.file_name(),
    )
    .await?
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::write(target.write_path(), file.contents()).map_err(|error| error.to_string())?;
        target.finish(&app)
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(true)
}

/// Guarda varias canciones en la carpeta que elija el usuario (escritorio).
/// Devuelve cuántas; `None` si cancela. No pisa ningún archivo que ya esté.
#[tauri::command(async)]
pub fn lyrics_save_files(files: Vec<LyricsFile>) -> Result<Option<usize>, String> {
    let Some(folder) = crate::platform::file_dialog::FileDialog::new()
        .set_title(crate::infra::ui_text::ui_text("nativeDialogs.saveLyricsFolder"))
        .pick_folder()
    else {
        return Ok(None);
    };
    write_lyrics_files(&folder, &files).map_err(|error| error.to_string())?;
    Ok(Some(files.len()))
}

/// One file per song; a name already there gets " (2)", " (3)"…
fn write_lyrics_files(folder: &std::path::Path, files: &[LyricsFile]) -> std::io::Result<()> {
    use std::io::Write;
    for file in files {
        let name = file.file_name();
        let stem = name.strip_suffix(&format!(".{}", file.extension)).unwrap_or(&name);
        let mut copy = 1;
        let mut output = loop {
            let candidate = match copy {
                1 => name.clone(),
                _ => format!("{stem} ({copy}).{}", file.extension),
            };
            match std::fs::File::create_new(folder.join(candidate)) {
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => copy += 1,
                opened => break opened?,
            }
        };
        output.write_all(file.contents())?;
    }
    Ok(())
}

fn session_song(state: &DesktopState) -> Result<libretracks_core::Song, LyricsError> {
    let session = state.session.lock().map_err(|_| LyricsError::Unexpected {
        detail: "estado bloqueado".into(),
    })?;
    session
        .engine
        .song()
        .cloned()
        .ok_or_else(|| LyricsError::Unexpected {
            detail: "no hay sesión abierta".into(),
        })
}

/// Lo que muestra el panel de letra de una canción.
#[tauri::command(async)]
pub async fn lyrics_region_report(
    app: AppHandle,
    service: State<'_, LyricsService>,
    state: State<'_, DesktopState>,
    region_id: String,
) -> Result<RegionReport, LyricsError> {
    let (software, client) = configured_client(&app, &service)?;
    let song = session_song(&state)?;
    let catalog = client.list_presentations().await?;
    region_report(client.as_ref(), software, &song, &region_id, &catalog).await
}

/// Miniaturas de diapositivas para el editor de sección (`data:` URL, o
/// `None` si el programa no las da). Las de FreeShow cuestan ~6 s cada una
/// (las renderiza con esperas fijas), así que se guardan en disco por versión
/// de la presentación. `cached_only`: solo las ya guardadas, al momento.
#[tauri::command(async)]
pub async fn lyrics_slide_thumbnails(
    app: AppHandle,
    service: State<'_, LyricsService>,
    presentation_id: String,
    indexes: Vec<u32>,
    cached_only: Option<bool>,
) -> Result<Vec<Option<String>>, LyricsError> {
    let (software, client) = configured_client(&app, &service)?;
    let cache = match (client.thumbnail_version(&presentation_id).await, app.path().app_cache_dir()) {
        (Some(version), Ok(base)) => Some(ThumbCache::open(
            &base.join("lyrics-thumbnails"),
            software,
            &presentation_id,
            &version,
        )),
        _ => None,
    };
    let mut pictures: Vec<Option<String>> = indexes
        .iter()
        .map(|index| cache.as_ref().and_then(|cache| cache.get(*index)))
        .collect();
    if cached_only.unwrap_or(false) {
        return Ok(pictures);
    }
    let missing: Vec<u32> = indexes
        .iter()
        .zip(&pictures)
        .filter(|(_, picture)| picture.is_none())
        .map(|(index, _)| *index)
        .collect();
    if missing.is_empty() {
        return Ok(pictures);
    }
    let made = client.thumbnails(&presentation_id, &missing).await?;
    for (index, picture) in missing.iter().zip(made) {
        if let Some(url) = picture {
            if let Some(cache) = &cache {
                cache.put(*index, &url);
            }
            if let Some(slot) = indexes.iter().position(|wanted| wanted == index) {
                pictures[slot] = Some(url);
            }
        }
    }
    Ok(pictures)
}

/// Lo que muestra «Vincular canciones»: un informe por canción.
#[tauri::command(async)]
pub async fn lyrics_setlist_report(
    app: AppHandle,
    service: State<'_, LyricsService>,
    state: State<'_, DesktopState>,
) -> Result<Vec<RegionReport>, LyricsError> {
    let (software, client) = configured_client(&app, &service)?;
    let song = session_song(&state)?;
    let catalog = client.list_presentations().await?;
    let mut reports = Vec::with_capacity(song.regions.len());
    for region in &song.regions {
        reports.push(region_report(client.as_ref(), software, &song, &region.id, &catalog).await?);
    }
    Ok(reports)
}

/// Guarda la letra en proyección de una canción (con deshacer).
#[tauri::command(async)]
pub fn lyrics_set_region_lyrics(
    state: State<'_, DesktopState>,
    region_id: String,
    lyrics: Option<RegionLyrics>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .set_region_lyrics(&region_id, lyrics, &state.audio)
        .map_err(|error| error.to_string())
}

/// «Probar»: manda ya esa sección (y su diapositiva `k`).
#[tauri::command(async)]
pub fn lyrics_test_send(
    service: State<'_, LyricsService>,
    region_id: String,
    marker_id: String,
    k: u32,
) {
    service.send(WorkerInput::TestSend {
        region_id,
        marker_id,
        k,
    });
}

#[tauri::command(async)]
pub fn lyrics_set_paused(
    app: AppHandle,
    service: State<'_, LyricsService>,
    paused: bool,
) -> Result<(), String> {
    {
        let mut slot = service
            .config
            .lock()
            .map_err(|_| "lyrics config poisoned".to_string())?;
        if slot.paused == paused {
            return Ok(());
        }
        slot.paused = paused;
        config::save(&app, &slot);
    }
    service.apply(&app);
    if !paused {
        take_over(&app);
    }
    Ok(())
}

#[tauri::command(async)]
pub fn lyrics_refresh(app: AppHandle, service: State<'_, LyricsService>) {
    service.send(WorkerInput::Refresh);
    service.apply(&app);
}

#[tauri::command(async)]
pub fn lyrics_status(service: State<'_, LyricsService>) -> LyricsStatus {
    service
        .status
        .lock()
        .map(|status| status.clone())
        .unwrap_or_default()
}

/// Los toques grabados en el editor de una sección, como pulsos desde el
/// inicio de esa marca y guardados contra su id exacto (solo esa repetición).
#[tauri::command(async)]
pub fn lyrics_section_steps_from_taps(
    state: State<'_, DesktopState>,
    region_id: String,
    marker_id: String,
    taps: Vec<f64>,
) -> Result<Vec<libretracks_core::LyricsStep>, String> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    let song = session.engine.song().ok_or("no hay sesión abierta")?;
    Ok(libretracks_core::lyrics_schedule::section_steps_from_taps(
        song, &region_id, &marker_id, &taps,
    ))
}

/// El grabador de cambios está abierto en esta canción (`None`: cerrado):
/// mientras tanto la reproducción no manda sus cambios de diapositiva.
#[tauri::command(async)]
pub fn lyrics_set_recording(service: State<'_, LyricsService>, region_id: Option<String>) {
    service.send(WorkerInput::Recording(region_id));
}

/// Dónde está el cursor ahora, en segundos de fuente (los de las marcas),
/// para un toque del grabador de cambios.
#[tauri::command(async)]
pub fn lyrics_tap_position(state: State<'_, DesktopState>) -> Result<f64, String> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    Ok(session.lyrics_tap_position())
}

/// Marca el tutorial de configuración de un programa como visto (o saltado).
#[tauri::command(async)]
pub fn lyrics_tutorial_done(
    app: AppHandle,
    service: State<'_, LyricsService>,
    software: LyricsSoftware,
) -> Result<LyricsConfigView, String> {
    {
        let mut slot = service
            .config
            .lock()
            .map_err(|_| "lyrics config poisoned".to_string())?;
        if !slot.tutorial_done.contains(&software) {
            slot.tutorial_done.push(software);
            config::save(&app, &slot);
        }
    }
    Ok(config_view(&app, &service))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_lyrics_never_replace_a_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| LyricsFile {
            name: name.into(),
            extension: "xml".into(),
            text: text.into(),
            bytes: None,
        };
        std::fs::write(folder.path().join("Señor.xml"), "mine").unwrap();
        write_lyrics_files(folder.path(), &[file("Señor", "a"), file("Señor", "b"), file("¿Quién? 1/2", "c")]).unwrap();
        let read = |name: &str| std::fs::read_to_string(folder.path().join(name)).unwrap();
        assert_eq!(read("Señor.xml"), "mine");
        assert_eq!(read("Señor (2).xml"), "a");
        assert_eq!(read("Señor (3).xml"), "b");
        assert_eq!(read("¿Quién- 1-2.xml"), "c");

        let pro: LyricsFile =
            serde_json::from_str(r#"{"name":"Señor","extension":"pro","bytes":[10,0,255]}"#).unwrap();
        write_lyrics_files(folder.path(), &[pro]).unwrap();
        assert_eq!(std::fs::read(folder.path().join("Señor.pro")).unwrap(), [10, 0, 255]);
    }
}
