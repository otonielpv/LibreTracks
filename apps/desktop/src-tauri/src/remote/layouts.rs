//! The remote's layout library on this machine (`remote-layouts.json`, next to
//! the settings): the rules live in `libretracks_remote::layouts`; here they
//! meet the running server, the Remote panel and the backup.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use libretracks_link::redundancy::RedundancyMessage;
use libretracks_remote::layouts::{LayoutError, LayoutLibrary, LibraryLayout};
use libretracks_remote::RemoteServerHandle;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

const LAYOUTS_FILE_NAME: &str = "remote-layouts.json";
/// The Remote panel follows the library: a tablet may save while it is open.
const LAYOUTS_UPDATED_EVENT: &str = "remote-layouts:updated";

pub struct RemoteLayoutsState {
    library: Mutex<LayoutLibrary>,
    /// Held while telling everyone, so the last thing said is the latest
    /// library. Not the library's own lock: the server starts holding the
    /// service lock and reads the library, and publishing needs both.
    publishing: Mutex<()>,
    /// Bumped on every change, so the backup is only sent what is new.
    version: AtomicU64,
}

impl RemoteLayoutsState {
    pub fn load(app: &AppHandle) -> Self {
        let dir = app
            .path()
            .app_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("LibreTracks"));
        Self {
            library: Mutex::new(LayoutLibrary::load(dir.join(LAYOUTS_FILE_NAME))),
            publishing: Mutex::new(()),
            version: AtomicU64::new(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, LayoutLibrary> {
        self.library.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub fn list(app: &AppHandle) -> Vec<LibraryLayout> {
    app.try_state::<RemoteLayoutsState>()
        .map(|state| state.lock().layouts().to_vec())
        .unwrap_or_default()
}

pub fn publish_to_remote(app: &AppHandle, handle: &RemoteServerHandle) {
    handle.publish_layouts(&list(app));
}

/// Apply a change and tell everyone who shows the library.
fn change(
    app: &AppHandle,
    apply: impl FnOnce(&mut LayoutLibrary) -> Result<bool, LayoutError>,
) -> Result<Vec<LibraryLayout>, LayoutError> {
    let state = app.try_state::<RemoteLayoutsState>().ok_or(LayoutError::Storage)?;
    let changed = {
        let mut library = state.lock();
        let changed = apply(&mut library)?;
        if changed {
            state.version.fetch_add(1, Ordering::Relaxed);
        }
        changed
    };
    let _publishing = state.publishing.lock().unwrap_or_else(|e| e.into_inner());
    let layouts = list(app);
    if changed {
        if let Some(handle) = super::remote_handle(app) {
            handle.publish_layouts(&layouts);
        }
        let _ = app.emit(LAYOUTS_UPDATED_EVENT, &layouts);
    }
    Ok(layouts)
}

pub fn save(app: &AppHandle, id: &str, name: &str, layout: Value) -> Result<Vec<LibraryLayout>, LayoutError> {
    change(app, |library| library.save(id, name, layout).map(|()| true))
}

pub fn rename(app: &AppHandle, id: &str, name: &str) -> Result<Vec<LibraryLayout>, LayoutError> {
    change(app, |library| library.rename(id, name).map(|()| true))
}

pub fn delete(app: &AppHandle, id: &str) -> Result<Vec<LibraryLayout>, LayoutError> {
    change(app, |library| library.delete(id).map(|()| true))
}

// --- backup ---

/// The library for the backup, unless `sent` is already this version.
pub fn backup_message(app: &AppHandle, sent: &mut Option<u64>) -> Option<RedundancyMessage> {
    let state = app.try_state::<RemoteLayoutsState>()?;
    let library = state.lock();
    let version = state.version.load(Ordering::Relaxed);
    if *sent == Some(version) {
        return None;
    }
    let layouts = serde_json::to_value(library.layouts()).ok()?;
    *sent = Some(version);
    Some(RedundancyMessage::RemoteLayouts { layouts })
}

/// On the backup: the main's library arrived.
pub fn merge_from_main(app: &AppHandle, layouts: Value) {
    let Ok(incoming) = serde_json::from_value::<Vec<LibraryLayout>>(layouts) else {
        return;
    };
    if let Err(error) = change(app, |library| library.merge(incoming)) {
        crate::infra::error_log::write_error(&format!("remote layouts from the main: {error}"));
    }
}
