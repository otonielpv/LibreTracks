//! Biblioteca de cues (plan `cue-library`, paso 02).
//!
//! Biblioteca de cada máquina en `<app_local_data>/cue-library/` (comandos
//! `local` en sesiones de red, D15). `capture_cue_items` lee la sesión abierta
//! y por eso viaja al anfitrión como una lectura (`view`).

use libretracks_core::cue_library::{CueItem, CuePack};
use libretracks_project::cue_library::{CueEntryKind, CueLibrary, CueLibraryData};
use tauri::{AppHandle, Manager, State};

use crate::infra::error::DesktopError;
use crate::state::DesktopState;

fn library(app: &AppHandle) -> Result<CueLibrary, String> {
    let base = app
        .path()
        .app_local_data_dir()
        .or_else(|_| app.path().app_data_dir())
        .map_err(|error| format!("no app data dir: {error}"))?;
    Ok(CueLibrary::new(base.join("cue-library")))
}

/// Items sueltos y packs. Un JSON roto se salta.
#[tauri::command(async)]
pub fn list_cue_library(app: AppHandle) -> Result<CueLibraryData, String> {
    library(&app)?.list().map_err(|e| e.to_string())
}

/// Sin `id` crea; con él sustituye. Devuelve la biblioteca ya actualizada.
#[tauri::command(async)]
pub fn save_cue_item(item: CueItem, app: AppHandle) -> Result<CueLibraryData, String> {
    let library = library(&app)?;
    library.save_item(item).map_err(|e| e.to_string())?;
    library.list().map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn save_cue_pack(pack: CuePack, app: AppHandle) -> Result<CueLibraryData, String> {
    let library = library(&app)?;
    library.save_pack(pack).map_err(|e| e.to_string())?;
    library.list().map_err(|e| e.to_string())
}

/// Nombre, grupo y color; `None` deja el campo como está.
#[tauri::command(async)]
pub fn update_cue_item_meta(
    entry_kind: CueEntryKind,
    entry_id: String,
    name: Option<String>,
    group: Option<String>,
    color: Option<String>,
    app: AppHandle,
) -> Result<CueLibraryData, String> {
    let library = library(&app)?;
    library
        .update_meta(
            entry_kind,
            &entry_id,
            name.as_deref(),
            group.as_deref(),
            color.as_deref(),
        )
        .map_err(|e| e.to_string())?;
    library.list().map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn duplicate_cue_entry(
    entry_kind: CueEntryKind,
    entry_id: String,
    app: AppHandle,
) -> Result<CueLibraryData, String> {
    let library = library(&app)?;
    library
        .duplicate(entry_kind, &entry_id)
        .map_err(|e| e.to_string())?;
    library.list().map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn delete_cue_entry(
    entry_kind: CueEntryKind,
    entry_id: String,
    app: AppHandle,
) -> Result<CueLibraryData, String> {
    let library = library(&app)?;
    library
        .delete(entry_kind, &entry_id)
        .map_err(|e| e.to_string())?;
    library.list().map_err(|e| e.to_string())
}

/// Los clips MIDI y cues de la sesión abierta como elementos portables, sin
/// guardarlos (guardar es `save_cue_item`).
#[tauri::command(async)]
pub fn capture_cue_items(
    clip_ids: Vec<String>,
    cue_ids: Vec<String>,
    state: State<'_, DesktopState>,
) -> Result<Vec<CueItem>, String> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .capture_cue_items(&clip_ids, &cue_ids)
        .map_err(|error| error.to_string())
}

/// Coloca elementos de la biblioteca en la sesión como **un** paso de deshacer.
/// Muta la sesión, así que en sesiones de red va al host (D15).
#[tauri::command(async)]
pub fn place_cue_items(
    requests: Vec<crate::state::CuePlacementRequest>,
    target_track_id: Option<String>,
    assignments: Option<Vec<crate::state::CueAssignment>>,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<crate::state::PlaceCueResult, String> {
    let pads = super::pads::installed_pad_refs(&app);
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    let (snapshot, outcome) = session
        .place_cue_items(
            &requests,
            target_track_id.as_deref(),
            &assignments.unwrap_or_default(),
            Some(&pads),
            &state.audio,
        )
        .map_err(|error| error.to_string())?;
    drop(session);
    state.notify_midi_runtime();
    Ok(crate::state::PlaceCueResult { snapshot, outcome })
}

/// Qué haría aplicar el pack a esas canciones, sin tocar nada.
#[tauri::command(async)]
pub fn preview_cue_pack(
    pack: libretracks_core::cue_library::CuePack,
    region_ids: Vec<String>,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<crate::state::PackPreview, String> {
    let pads = super::pads::installed_pad_refs(&app);
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .preview_cue_pack(&pack, &region_ids, Some(&pads))
        .map_err(|error| error.to_string())
}

/// Aplica el pack a las canciones pedidas en **un** paso de deshacer.
#[tauri::command(async)]
pub fn apply_cue_pack(
    pack: libretracks_core::cue_library::CuePack,
    region_ids: Vec<String>,
    assignments: Option<Vec<crate::state::CueAssignment>>,
    target_track_id: Option<String>,
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<crate::state::ApplyPackResult, String> {
    let pads = super::pads::installed_pad_refs(&app);
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    let result = session
        .apply_cue_pack(&pack, &region_ids, &assignments.unwrap_or_default(), Some(&pads), target_track_id.as_deref(), &state.audio)
        .map_err(|error| error.to_string())?;
    drop(session);
    state.notify_midi_runtime();
    Ok(result)
}

/// Un pack con lo montado en una canción (items, reglas y escenas), sin
/// guardarlo. Sin ids, todo lo de la canción.
#[tauri::command(async)]
pub fn capture_cue_pack(
    region_id: String,
    clip_ids: Option<Vec<String>>,
    cue_ids: Option<Vec<String>>,
    state: State<'_, DesktopState>,
) -> Result<libretracks_core::cue_library::CuePack, String> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .capture_cue_pack(&region_id, clip_ids.as_deref(), cue_ids.as_deref())
        .map_err(|error| error.to_string())
}

/// Lee `.mid`, `.alc` y `.als` (los `.alp` dan un error claro) y devuelve la vista
/// previa de items y reglas **sin guardar nada**. Lee ficheros de esta máquina,
/// así que en sesiones de red es `local`.
#[tauri::command(async)]
pub fn read_cue_files(paths: Vec<String>) -> Result<crate::cue_import::CueImportPreview, String> {
    crate::cue_import::read_cue_files(&paths)
}

/// `export_cue_pack` directo a un fichero, sin diálogo. Para el asistente de IA.
#[tauri::command(async)]
pub fn export_cue_pack_at(pack: CuePack, write_path: String) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(&pack).map_err(|error| error.to_string())?;
    std::fs::write(write_path, bytes).map_err(|error| error.to_string())
}

/// Exporta un pack como `.ltcues` (D14) con el diálogo de guardar de la
/// plataforma. `false` si el usuario cancela. Escribe en esta máquina, así que
/// en sesiones de red es `local`.
#[tauri::command]
pub async fn export_cue_pack(app: AppHandle, pack: CuePack) -> Result<bool, String> {
    let suggested = format!("{}.ltcues", crate::state::slugify(&pack.name));
    let Some(target) = crate::commands::project::pick_export_target_async(
        &app,
        &crate::infra::ui_text::ui_text("nativeDialogs.exportCues"),
        "LibreTracks Cues",
        &["ltcues"],
        &suggested,
    )
    .await?
    else {
        return Ok(false);
    };
    let bytes = serde_json::to_vec_pretty(&pack).map_err(|error| error.to_string())?;
    let write_path = target.write_path().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::write(&write_path, &bytes).map_err(|error| error.to_string())?;
        target.finish(&app)
    })
    .await
    .map_err(|error| error.to_string())??;
    Ok(true)
}
