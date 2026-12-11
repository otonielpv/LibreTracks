//! Biblioteca comunitaria de cues (plan `reference-mode`, paso 06).
//!
//! Todo el HTTP vive aquí y va a **un solo dominio** fijo (`CUE_COMMUNITY_BASE`):
//! ninguna URL que devuelva el servidor se sigue, y las redirecciones están
//! desactivadas. Instalar solo guarda el pack en la biblioteca local; nunca lo
//! aplica a una canción. Son comandos `local`: hablan de este dispositivo.
//!
//! Los errores salen como `community:<codigo>:<mensaje>` para que la interfaz
//! los traduzca por `codigo` (`offline`, `rate_limited`, `blocked_word`...).

use std::path::PathBuf;
use std::time::Duration;

use libretracks_core::cue_library::{CueBody, CuePack, PortableAction};
use libretracks_project::cue_library::CueLibrary;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager};

/// El único dominio con el que habla esta función.
pub const CUE_COMMUNITY_BASE: &str = "https://libretracks.com/api/cues";
const MAX_PACK_BYTES: usize = 256 * 1024;
const MAX_LIST_BYTES: usize = 512 * 1024;
const UPLOADS_FILE: &str = "community-uploads.json";

fn error(code: &str, message: impl std::fmt::Display) -> String {
    format!("community:{code}:{message}")
}

fn library_root(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_local_data_dir()
        .or_else(|_| app.path().app_data_dir())
        .map_err(|e| error("internal", format!("no app data dir: {e}")))?;
    Ok(base.join("cue-library"))
}

/// Ids de pack del servidor: UUID en minúsculas. Nada más entra en una URL.
pub(crate) fn is_valid_remote_id(id: &str) -> bool {
    (8..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommunityPackSummary {
    pub cue_count: usize,
    pub rule_count: usize,
    pub midi_cues: usize,
    pub automation_cues: usize,
    /// Tipos de acción de automatización que usa, sin repetir.
    pub action_types: Vec<String>,
}

fn action_type(action: &PortableAction) -> &'static str {
    match action {
        PortableAction::Jump { .. } => "jump",
        PortableAction::SetTrackMute { .. } => "setTrackMute",
        PortableAction::SetTrackSolo { .. } => "setTrackSolo",
        PortableAction::SetTrackMix { .. } => "setTrackMix",
        PortableAction::SetTrackEq { .. } => "setTrackEq",
        PortableAction::SetTrackEqEnabled { .. } => "setTrackEqEnabled",
        PortableAction::ApplyScene { .. } => "applyScene",
        PortableAction::SetPad { .. } => "setPad",
        PortableAction::Plain { .. } => "plain",
    }
}

pub(crate) fn summarize(pack: &CuePack) -> CommunityPackSummary {
    let mut midi = 0;
    let mut automation = 0;
    let mut types: Vec<String> = Vec::new();
    for item in &pack.items {
        match &item.body {
            CueBody::Midi { .. } => midi += 1,
            CueBody::Automation { actions, .. } => {
                automation += 1;
                for action in actions {
                    let kind = action_type(action).to_string();
                    if !types.contains(&kind) {
                        types.push(kind);
                    }
                }
            }
        }
    }
    CommunityPackSummary {
        cue_count: pack.items.len(),
        rule_count: pack.rules.len(),
        midi_cues: midi,
        automation_cues: automation,
        action_types: types,
    }
}

const FORBIDDEN_KEYS: [&str; 10] = [
    "path", "filepath", "file", "filename", "uri", "url", "sessionid", "trackid", "regionid",
    "clipid",
];

fn looks_like_path(text: &str) -> bool {
    let lower = text.to_lowercase();
    let bytes = lower.as_bytes();
    let drive = bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/');
    drive
        || lower.starts_with("\\\\")
        || ["/users/", "/home/", "/var/", "/volumes/", "/mnt/"].iter().any(|p| lower.starts_with(p))
        || lower.contains("\\users\\")
        || lower.contains("http://")
        || lower.contains("https://")
}

fn scan_for_private_data(value: &Value) -> Result<(), String> {
    match value {
        Value::String(text) if looks_like_path(text) => Err(error(
            "private_data",
            "the pack contains a path or a link and cannot be shared",
        )),
        Value::Array(list) => list.iter().try_for_each(scan_for_private_data),
        Value::Object(map) => map.iter().try_for_each(|(key, entry)| {
            if FORBIDDEN_KEYS.contains(&key.to_lowercase().as_str()) {
                Err(error("private_data", format!("the field \"{key}\" cannot be shared")))
            } else {
                scan_for_private_data(entry)
            }
        }),
        _ => Ok(()),
    }
}

/// El texto que sale de esta máquina: el pack reserializado desde la
/// biblioteca, sin `fromReference` (es el título de una canción del usuario) y
/// comprobado sin rutas ni ids antes de enviarlo (C5).
pub(crate) fn prepare_upload(pack: &CuePack) -> Result<String, String> {
    let mut clean = pack.clone();
    clean.from_reference = None;
    let value = serde_json::to_value(&clean).map_err(|e| error("internal", e))?;
    scan_for_private_data(&value)?;
    let text = serde_json::to_string(&clean).map_err(|e| error("internal", e))?;
    if text.len() > MAX_PACK_BYTES {
        return Err(error("too_large", "the pack is larger than 256 KB"));
    }
    Ok(text)
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("LibreTracks")
        .build()
        .map_err(|e| error("internal", e))
}

/// Convierte la respuesta del servidor en texto, con tope de tamaño, o en el
/// error `{error, message}` que trae.
async fn read_response(response: reqwest::Response, max: usize) -> Result<String, String> {
    let status = response.status();
    if response.content_length().is_some_and(|len| len as usize > max) {
        return Err(error("too_large", "the answer is too large"));
    }
    let bytes = response.bytes().await.map_err(|e| error("offline", e))?;
    if bytes.len() > max {
        return Err(error("too_large", "the answer is too large"));
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if status.is_success() {
        return Ok(text);
    }
    let parsed: Option<Value> = serde_json::from_str(&text).ok();
    let code = parsed
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(Value::as_str)
        .unwrap_or("server_error")
        .to_string();
    let message = parsed
        .as_ref()
        .and_then(|v| v.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("the service answered with an error")
        .to_string();
    Err(error(&code, message))
}

fn network_error(e: reqwest::Error) -> String {
    error("offline", e)
}

/// Un pack publicado, tal como lo lista el servidor.
#[tauri::command]
pub async fn cue_community_list(query: String, tag: String, page: u32) -> Result<Value, String> {
    let response = client()?
        .get(format!("{CUE_COMMUNITY_BASE}/list"))
        .query(&[("q", query.as_str()), ("tag", tag.as_str()), ("page", &page.min(1000).to_string())])
        .send()
        .await
        .map_err(network_error)?;
    let text = read_response(response, MAX_LIST_BYTES).await?;
    serde_json::from_str(&text).map_err(|e| error("server_error", e))
}

async fn download(id: &str) -> Result<CuePack, String> {
    if !is_valid_remote_id(id) {
        return Err(error("not_found", "that pack does not exist"));
    }
    let response = client()?
        .get(format!("{CUE_COMMUNITY_BASE}/pack/{id}"))
        .send()
        .await
        .map_err(network_error)?;
    let text = read_response(response, MAX_PACK_BYTES + 1024).await?;
    let pack: CuePack = serde_json::from_str(&text).map_err(|e| error("invalid_pack", e))?;
    if pack.format != libretracks_core::cue_library::CUE_PACK_FORMAT
        || pack.version > libretracks_core::cue_library::CUE_PACK_VERSION
    {
        return Err(error("invalid_pack", "unknown pack format"));
    }
    Ok(pack)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommunityPackDetail {
    pub pack: CuePack,
    pub summary: CommunityPackSummary,
}

/// Descarga y valida un pack **sin guardarlo**: lo que se enseña antes de instalar.
#[tauri::command]
pub async fn cue_community_get(id: String) -> Result<CommunityPackDetail, String> {
    let pack = download(&id).await?;
    let summary = summarize(&pack);
    Ok(CommunityPackDetail { pack, summary })
}

/// Guarda el pack en la biblioteca local con un id nuevo. No toca ninguna sesión.
#[tauri::command]
pub async fn cue_community_install(id: String, app: AppHandle) -> Result<CommunityPackSummary, String> {
    let mut pack = download(&id).await?;
    pack.id = libretracks_project::cue_library::new_entry_id("pack");
    pack.from_reference = None;
    let summary = summarize(&pack);
    let library = CueLibrary::new(library_root(&app)?);
    library.save_pack(pack).map_err(|e| error("internal", e))?;
    Ok(summary)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommunityUploadMeta {
    pub name: String,
    pub description: String,
    pub author: String,
    pub license: String,
    pub tags: Vec<String>,
    pub lang: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CommunityUpload {
    pub remote_id: String,
    pub name: String,
    pub status: String,
    pub uploaded_at: u64,
}

fn uploads_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(library_root(app)?.join(UPLOADS_FILE))
}

fn read_uploads(app: &AppHandle) -> Vec<CommunityUpload> {
    uploads_path(app)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_uploads(app: &AppHandle, uploads: &[CommunityUpload]) -> Result<(), String> {
    let path = uploads_path(app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| error("internal", e))?;
    }
    let text = serde_json::to_string_pretty(uploads).map_err(|e| error("internal", e))?;
    std::fs::write(path, text).map_err(|e| error("internal", e))
}

/// Sube un pack de la biblioteca local. `token` es el token diario anónimo.
#[tauri::command]
pub async fn cue_community_upload(
    pack_id: String,
    meta: CommunityUploadMeta,
    token: String,
    app: AppHandle,
) -> Result<CommunityUpload, String> {
    let data = CueLibrary::new(library_root(&app)?)
        .list()
        .map_err(|e| error("internal", e))?;
    let pack = data
        .packs
        .into_iter()
        .find(|pack| pack.id == pack_id)
        .ok_or_else(|| error("not_found", "that pack is not in your library"))?;
    let text = prepare_upload(&pack)?;
    let body = serde_json::json!({
        "token": token,
        "metadata": {
            "name": meta.name, "description": meta.description, "author": meta.author,
            "license": meta.license, "tags": meta.tags, "lang": meta.lang,
        },
        "pack": text,
    });
    let response = client()?
        .post(format!("{CUE_COMMUNITY_BASE}/upload"))
        .json(&body)
        .send()
        .await
        .map_err(network_error)?;
    let answer: Value = serde_json::from_str(&read_response(response, MAX_LIST_BYTES).await?)
        .map_err(|e| error("server_error", e))?;
    let remote_id = answer
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| is_valid_remote_id(id))
        .ok_or_else(|| error("server_error", "the service did not return an id"))?
        .to_string();
    let status = answer.get("status").and_then(Value::as_str).unwrap_or("published").to_string();
    let upload = CommunityUpload {
        remote_id,
        name: meta.name,
        status,
        uploaded_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
    };
    let mut uploads = read_uploads(&app);
    uploads.insert(0, upload.clone());
    write_uploads(&app, &uploads)?;
    Ok(upload)
}

/// Mis packs subidos, con el último estado conocido; si hay red, lo refresca.
#[tauri::command]
pub async fn cue_community_uploads(app: AppHandle) -> Result<Vec<CommunityUpload>, String> {
    let mut uploads = read_uploads(&app);
    let Ok(http) = client() else { return Ok(uploads) };
    let mut changed = false;
    for upload in uploads.iter_mut().filter(|u| u.status != "removed") {
        let Ok(response) = http
            .get(format!("{CUE_COMMUNITY_BASE}/status/{}", upload.remote_id))
            .send()
            .await
        else {
            break; // sin red: se queda lo guardado
        };
        if let Ok(text) = read_response(response, 4096).await {
            if let Some(status) = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("status").and_then(Value::as_str).map(String::from))
            {
                if status != upload.status {
                    upload.status = status;
                    changed = true;
                }
            }
        }
    }
    if changed {
        write_uploads(&app, &uploads)?;
    }
    Ok(uploads)
}

#[tauri::command]
pub async fn cue_community_report(id: String, token: String) -> Result<(), String> {
    if !is_valid_remote_id(&id) {
        return Err(error("not_found", "that pack does not exist"));
    }
    let response = client()?
        .post(format!("{CUE_COMMUNITY_BASE}/report"))
        .json(&serde_json::json!({ "token": token, "packId": id }))
        .send()
        .await
        .map_err(network_error)?;
    read_response(response, 4096).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::cue_library::{CueItem, MidiDestination};

    fn pack_with(name: &str) -> CuePack {
        let mut pack = CuePack::new("pack-1", "Luces");
        pack.items.push(CueItem {
            id: "i1".into(),
            name: name.into(),
            group: String::new(),
            color: None,
            body: CueBody::Midi { events: vec![], lead: None },
            destination: Some(MidiDestination { track_name: "Luces".into(), port: None, channel: None }),
        });
        pack
    }

    #[test]
    fn only_server_style_ids_reach_a_url() {
        assert!(is_valid_remote_id("3f2b8c1e-aaaa-4bbb-8ccc-0123456789ab"));
        for bad in ["", "short", "../../etc/passwd", "A".repeat(20).as_str(), "id with space", "a/b/c/d/e/f/g/h"] {
            assert!(!is_valid_remote_id(bad), "{bad}");
        }
    }

    #[test]
    fn upload_text_drops_from_reference_and_keeps_the_pack() {
        let mut pack = pack_with("Luces coro");
        pack.from_reference = Some("Mi cancion privada".into());
        let text = prepare_upload(&pack).unwrap();
        assert!(!text.contains("fromReference") && !text.contains("privada"));
        assert!(text.contains("Luces coro"));
    }

    #[test]
    fn paths_and_links_never_leave_the_machine() {
        for name in ["C:\\Users\\eri\\x.wav", "/Users/eri/x", "https://x.com"] {
            let error = prepare_upload(&pack_with(name)).unwrap_err();
            assert!(error.starts_with("community:private_data:"), "{name}: {error}");
        }
    }

    #[test]
    fn summary_counts_cues_and_action_types_once() {
        let mut pack = pack_with("a");
        pack.items.push(CueItem {
            id: "i2".into(),
            name: "b".into(),
            group: String::new(),
            color: None,
            body: CueBody::Automation {
                actions: vec![
                    PortableAction::SetTrackMute { track: libretracks_core::cue_library::TrackRef { name: "x".into(), kind: libretracks_core::model::TrackKind::Audio, aliases: vec![] }, muted: true },
                    PortableAction::SetTrackMute { track: libretracks_core::cue_library::TrackRef { name: "y".into(), kind: libretracks_core::model::TrackKind::Audio, aliases: vec![] }, muted: false },
                ],
                max_runs: None,
                lead: None,
            },
            destination: None,
        });
        let summary = summarize(&pack);
        assert_eq!((summary.cue_count, summary.midi_cues, summary.automation_cues), (2, 1, 1));
        assert_eq!(summary.action_types, vec!["setTrackMute".to_string()]);
    }
}
