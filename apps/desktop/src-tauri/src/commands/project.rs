//! Commands in this file are `(async)` unless the note below names them as
//! an exception. Turning one back into a plain `#[tauri::command]` is a
//! regression, not a style choice.
//!
//! Tauri runs a plain command inline in the IPC handler, i.e. on the main
//! thread: the GTK main loop that also drives WebKitGTK's rendering on Linux,
//! and the loop that owns the WebView2 host window on Windows. `(async)` only
//! picks the threadpool; the bodies stay synchronous.
//!
//! Why it matters here: import, export, save and template flows are file I/O
//! measured in seconds.
//!
//! The commands kept inline all open a native modal dialog (rfd) and then
//! hand the heavy work to `spawn_project_work`, so the threadpool would buy
//! them nothing. The one whose tail was NOT offloaded
//! (`pick_and_import_external_project_from_dialog`) is `(async)`; its note
//! says why opening rfd off the main thread is safe here.

use std::thread;

// Only the mobile pickers' return type derives it.
#[cfg(any(target_os = "android", target_os = "ios"))]
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::events::{
    emit_library_import_complete_event, emit_project_load_complete_event,
    emit_ready_library_waveforms, emit_transport_lifecycle_event,
    LibraryImportCompleteEventPayload, ProjectLoadCompleteEventPayload,
};
use crate::infra::error::DesktopError;
use crate::models::{
    LibraryAssetSummary, LibraryImportResult, SkippedImport, SongPackageImportResponse, SongView,
    TransportSnapshot,
};
use crate::state::{
    AudioFileImportPayload, AudioFilePathImportPayload, CreateAudioTrackWithClipRequest,
    CreateClipRequest, CreateClipWithAutoTrackRequest, DesktopSession, DesktopState,
    ProjectLoadProgressEvent,
};
use crate::platform::file_dialog::FileDialog;

/// Where an export should be written, chosen by the platform's "save as".
///
/// Desktop picks a real filesystem path and the export writes straight to it.
/// Android's SAF returns a `content://` URI which `std::fs` can't open, so the
/// export writes to a private temp file and `finish()` copies it into the URI
/// through the content resolver (then deletes the temp).
/// iOS writes to a private temp too and `finish()` hands it to the system
/// export picker ("Save to…"), which is the only destination picker there that
/// reaches every Files provider (Documents, Drive…): the folder picker greys
/// out the providers that cannot grant a whole folder.
pub(crate) enum ExportTarget {
    Path(std::path::PathBuf),
    #[cfg(target_os = "android")]
    Saf {
        temp: std::path::PathBuf,
        target: tauri_plugin_fs::FilePath,
    },
    #[cfg(target_os = "ios")]
    IosExport { temp: std::path::PathBuf },
}

impl ExportTarget {
    /// The path the export routine should write to.
    pub(crate) fn write_path(&self) -> &std::path::Path {
        match self {
            ExportTarget::Path(path) => path,
            #[cfg(target_os = "android")]
            ExportTarget::Saf { temp, .. } => temp,
            #[cfg(target_os = "ios")]
            ExportTarget::IosExport { temp } => temp,
        }
    }

    /// The name the file actually got, when the destination says. On Android
    /// the provider may have renamed it to avoid a clash ("mix (1).wav"); a
    /// document id that is not a name ("msf:42") answers None.
    pub(crate) fn display_name(&self) -> Option<String> {
        let name = match self {
            ExportTarget::Path(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())?,
            #[cfg(target_os = "android")]
            ExportTarget::Saf { target, .. } => {
                crate::platform::mobile_files::picked_file_name(target)
            }
            #[cfg(target_os = "ios")]
            ExportTarget::IosExport { temp } => temp
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())?,
        };
        (name.contains('.') && !name.contains(':')).then_some(name)
    }

    /// Deliver the finished file to its real destination (no-op on desktop).
    /// Runs on the export's worker thread, never the main thread: on iOS it
    /// blocks until the user has picked where the file goes.
    pub(crate) fn finish(&self, app: &AppHandle) -> Result<(), String> {
        let _ = app;
        match self {
            ExportTarget::Path(_) => Ok(()),
            #[cfg(target_os = "android")]
            ExportTarget::Saf { temp, target } => {
                ensure_space_for_mobile_copy(temp)?;
                let result = crate::platform::mobile_files::copy_path_to_picked_target(app, temp, target);
                let _ = std::fs::remove_file(temp);
                result
            }
            #[cfg(target_os = "ios")]
            ExportTarget::IosExport { temp } => {
                ensure_space_for_mobile_copy(temp)?;
                let result = libretracks_ios_folder_picker::export_file_blocking(
                    app,
                    &temp.to_string_lossy(),
                );
                let _ = std::fs::remove_file(temp);
                match result? {
                    true => Ok(()),
                    false => Err("Exportación cancelada: el archivo no se guardó.".to_string()),
                }
            }
        }
    }
}

/// On a phone the export is written to a temp file and then COPIED to where
/// the user picked, on the same storage: the peak is twice the file. Check the
/// copy fits before starting it, now that the exact size is known; on refusal
/// the temp goes too, so a retry starts from the space it had.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn ensure_space_for_mobile_copy(temp: &std::path::Path) -> Result<(), String> {
    let size = std::fs::metadata(temp).map(|metadata| metadata.len()).unwrap_or(0);
    libretracks_project::ensure_free_space(temp, size, 64 * 1024 * 1024).map_err(|error| {
        let _ = std::fs::remove_file(temp);
        error.to_string()
    })
}

/// Platform "save as" dialog for exports. Returns None if the user cancels.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn pick_export_target(
    app: &AppHandle,
    title: &str,
    filter_name: &str,
    extensions: &[&str],
    suggested_name: &str,
) -> Result<Option<ExportTarget>, String> {
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(FileDialog::new()
            .add_filter(filter_name, extensions)
            .set_title(title)
            .set_file_name(suggested_name)
            .save_file()
            .map(ExportTarget::Path))
    }
    #[cfg(target_os = "android")]
    {
        let _ = (filter_name, extensions);
        let Some(target) = crate::platform::mobile_files::save_file(app, title, suggested_name) else {
            return Ok(None);
        };
        let temp = crate::platform::mobile_files::export_temp_path(app, suggested_name)?;
        Ok(Some(ExportTarget::Saf { temp, target }))
    }
}

/// [`pick_export_target`] for the commands that can await, which is what iOS
/// needs. iOS has no save dialog (the rfd shim answers "cancelled") and its
/// folder picker greys out providers like Documents or Drive, so nothing is
/// asked up front: the export is written to a private temp and
/// [`ExportTarget::finish`] offers it through the system export picker, which
/// reaches every provider. Every other platform gets the ordinary save dialog.
pub(crate) async fn pick_export_target_async(
    app: &AppHandle,
    title: &str,
    filter_name: &str,
    extensions: &[&str],
    suggested_name: &str,
) -> Result<Option<ExportTarget>, String> {
    #[cfg(target_os = "ios")]
    {
        let _ = (title, filter_name, extensions);
        // The temp carries the final name: the export picker saves the file
        // under the source's own name.
        let dir = app
            .path()
            .app_cache_dir()
            .map_err(|error| error.to_string())?
            .join("exports");
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let temp = dir.join(suggested_name);
        let _ = std::fs::remove_file(&temp);
        return Ok(Some(ExportTarget::IosExport { temp }));
    }
    #[cfg(not(target_os = "ios"))]
    {
        pick_export_target(app, title, filter_name, extensions, suggested_name)
    }
}

#[tauri::command(async)]
pub fn get_song_view(
    state: State<'_, DesktopState>,
    include_waveforms: Option<bool>,
) -> Result<Option<SongView>, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    // Peaks only when asked for: a whole session's worth in one message (base64,
    // ~1.2 MB per 5-minute stem) killed the Android WebView with 120 stems.
    // The UI never asks; it uses get_waveform_summaries in batches.
    session
        .song_view_with_options(include_waveforms.unwrap_or(false))
        .map_err(|error| error.to_string())
}

/// Where a picked `.ltpkg` lands: the caller's offset when it computed one (the
/// compact and setlist views append after the last song), else the playhead
/// (the file menu). Read under a brief lock; the heavy work runs unlocked.
fn resolve_pick_insert_at(
    state: &DesktopState,
    insert_at_seconds: Option<f64>,
) -> Result<f64, String> {
    if let Some(seconds) = insert_at_seconds {
        return Ok(seconds);
    }
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    Ok(session.current_position())
}

/// Pick a `.ltpkg` and import it.
///
/// Split by platform because the picker has different threading needs. Only iOS
/// awaits (its document picker is async), and only iOS is therefore a
/// `#[tauri::command(async)]`: rfd's native dialog on desktop MUST open on the
/// main thread — macOS requires it — which is why the desktop/Android arm stays
/// a plain synchronous command. See `tauriCommandsOffMainThread.test.ts`.
#[cfg(not(target_os = "ios"))]
#[tauri::command]
pub fn start_pick_and_import_song_from_dialog(
    app: AppHandle,
    insert_at_seconds: Option<f64>,
) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    {
        // SAF picker → content:// URI, read STRAIGHT from the descriptor.
        //
        // This used to copy the whole package into private storage first, only
        // so `File::open` had a path to accept. On the phone this work started
        // from, that copy ran at ~7 MB/s and a 2 GiB package spent ~4.7 minutes
        // on it before the progress bar left 0%. tauri-plugin-fs hands back a
        // real std::fs::File over the content:// fd, and a fd is seekable, so
        // the zip reader can work on it directly — the same fix `.ltset` got in
        // docs/plans/completed/android-low-end/04-import-sin-staging.md.
        let Some(picked) = crate::platform::mobile_files::pick_file(&app, &crate::infra::ui_text::ui_text("nativeDialogs.selectPackage"))
        else {
            return Ok(false);
        };
        // No extension check: SAF document URIs from providers like Downloads
        // end in an opaque id ("msf:28"), not the display name. The package
        // reader validates the zip structure and reports a clear error.
        spawn_project_work_with_audio_prep(&app, move |worker_app, state| {
            let insert_at = resolve_pick_insert_at(state, insert_at_seconds)?;
            let handle =
                crate::platform::mobile_files::open_picked_file_for_read(worker_app, &picked)?;
            // Dropped by the end of this closure rather than left to the JVM
            // finalizer — an outlived ParcelFileDescriptor is what produced the
            // `finalize() timed out` crash on the .ltset path.
            import_package_from_reader_off_lock(worker_app, state, handle, insert_at)
        });
        return Ok(true);
    }

    #[cfg(not(target_os = "android"))]
    {
        let package_file = FileDialog::new()
            .add_filter("LibreTracks Package", &["ltpkg"])
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.selectPackage"))
            .pick_file();

        let Some(package_file) = package_file else {
            return Ok(false);
        };

        spawn_project_work_with_audio_prep(&app, move |worker_app, state| {
            // The file-menu import inserts at the current playhead. Read it under a
            // brief lock, then do the heavy decompression unlocked.
            let insert_at = resolve_pick_insert_at(state, insert_at_seconds)?;
            import_package_off_lock(worker_app, state, package_file, insert_at)
        });

        Ok(true)
    }
}

/// iOS has no rfd dialog, which is why the frontend used to route every mobile
/// pick through the WebView chooser and its base64 bridge. The document picker
/// hands back a real sandbox path here (the same call the `.ltset` import
/// already uses), so the package takes the ordinary path-based route.
#[cfg(target_os = "ios")]
#[tauri::command]
pub async fn start_pick_and_import_song_from_dialog(
    app: AppHandle,
    insert_at_seconds: Option<f64>,
) -> Result<bool, String> {
    {
        let Some(picked) = libretracks_ios_folder_picker::pick_file(app.clone()).await? else {
            return Ok(false);
        };
        let package_file = std::path::PathBuf::from(picked);
        // No extension check. Files providers routinely publish a custom
        // package type as generic data, so the document that comes back can
        // carry no `.ltpkg` at all — rejecting on the name would refuse valid
        // packages. The zip reader validates the structure and says so clearly,
        // the same reasoning the Android branch above spells out.
        spawn_project_work_with_audio_prep(&app, move |worker_app, state| {
            let insert_at = resolve_pick_insert_at(state, insert_at_seconds)?;
            import_package_off_lock(worker_app, state, package_file.clone(), insert_at)
        });
        Ok(true)
    }
}

/// Path-based sibling of [`start_pick_and_import_song_from_dialog`] for the
/// compact view, which resolves the `.ltpkg` path itself (its own picker or an
/// OS drag) and computes the insert offset. Runs the SAME progress-emitting
/// import flow on a worker thread so the compact import shows real progress
/// (percent + source readiness) instead of a frozen "Aplicando cambios"
/// overlay — the old `import_song_package` command emitted nothing.
#[tauri::command(async)]
pub fn start_import_song_package_from_path(
    app: AppHandle,
    package_path: String,
    insert_at_seconds: f64,
) -> Result<bool, String> {
    let package_file = std::path::PathBuf::from(package_path);
    spawn_project_work_with_audio_prep(&app, move |worker_app, state| {
        import_package_off_lock(worker_app, state, package_file, insert_at_seconds)
    });

    Ok(true)
}

/// Shared import body: decompress the `.ltpkg` WITHOUT the session lock (the
/// slow part — a multitrack package can hold tens of MB of audio), emitting
/// per-entry progress so the UI stays responsive, then take the lock only for
/// the fast merge/persist. Previously the whole import (decompression included)
/// ran under the session lock, freezing every other frontend command — the user
/// saw the window go "not responding" for the duration of a large import.
fn import_package_off_lock(
    app: &AppHandle,
    state: &DesktopState,
    package_file: std::path::PathBuf,
    insert_at_seconds: f64,
) -> Result<TransportSnapshot, String> {
    let file = std::fs::File::open(&package_file).map_err(|error| error.to_string())?;
    import_package_from_reader_off_lock(app, state, file, insert_at_seconds)
}

/// Same import, from any seekable reader.
///
/// Android picks a `content://` document, which is a file descriptor and not a
/// path. Reading it directly is what lets the import skip copying the whole
/// package into private storage first.
fn import_package_from_reader_off_lock<R: std::io::Read + std::io::Seek>(
    app: &AppHandle,
    state: &DesktopState,
    mut reader: R,
    insert_at_seconds: f64,
) -> Result<TransportSnapshot, String> {
    use libretracks_project::extract_song_package_from_reader_with_options;

    // Resolve the destination dir under a brief lock; release it before the
    // expensive extraction.
    let song_dir = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .package_import_song_dir()
            .map_err(|error| error.to_string())?
    };

    crate::state::emit_project_load_message(app, 5, "Leyendo paquete...".into());
    // Decompress off-lock, mapping per-entry progress onto the 7..40% band so
    // the bar moves for large packages (the merge/decode phases own 40..100%).
    // A phone asks before writing the package's videos (plan video-mobile,
    // paso 08); the desktop always brings them.
    let options = crate::state::package_extract_options(app, &mut reader, &song_dir);
    crate::rhythm::install_package_samples_from(app, &mut reader);
    let extracted = extract_song_package_from_reader_with_options(&song_dir, reader, options, |done, total| {
        let percent = if total == 0 {
            7
        } else {
            7 + ((done as u64 * 33) / total as u64) as u8
        };
        crate::state::emit_project_load_message(app, percent, "Descomprimiendo paquete...".into());
    })
    .map_err(|error| error.to_string())?;
    if extracted.videos_left_out {
        let _ = crate::state::mark_videos_left_out(&song_dir);
    }

    // Fast, session-bound half: merge + persist under the lock.
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .import_song_from_extracted(app, &state.audio, extracted, insert_at_seconds)
        .map_err(|error| error.to_string())
}

/// Path-based external-project import for the timeline OS-drag (sibling of
/// [`start_import_song_package_from_path`]). The frontend resolves the `.rpp`/
/// `.als` path and the drop position; we run the same progress-emitting worker
/// flow so the import shows real progress instead of a frozen overlay. The
/// dropped project lands at `insert_at_seconds` (the drop X) UNLESS that would
/// overlap an existing song, in which case it appends after the setlist (a
/// whole project becomes song region(s), and the engine rejects overlap).
#[tauri::command(async)]
pub fn start_import_external_project_from_path(
    app: AppHandle,
    project_path: String,
    insert_at_seconds: f64,
) -> Result<bool, String> {
    spawn_project_work_with_audio_prep(&app, move |worker_app, state| {
        import_external_project_off_lock(worker_app, state, &project_path, insert_at_seconds)
    });

    Ok(true)
}

/// A picked project copied into the session; what the import did not move into
/// `audio/` goes away with this.
#[cfg(target_os = "android")]
struct StagedExternalProject {
    root: std::path::PathBuf,
    project: String,
}

#[cfg(target_os = "android")]
impl Drop for StagedExternalProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `None` when `project_path` is an ordinary path.
#[cfg(target_os = "android")]
fn stage_picked_external_project(
    app: &AppHandle,
    state: &DesktopState,
    project_path: &str,
) -> Result<Option<StagedExternalProject>, String> {
    let song_dir = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?
        .song_dir
        .clone()
        .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
    // Inside the session: the audio then moves to `audio/` with a rename.
    let mut staged = StagedExternalProject {
        root: song_dir.join("cache").join("external-import"),
        project: String::new(),
    };
    let copied = crate::platform::android_external_project::stage_picked_project(
        project_path,
        &staged.root,
        |done, total| {
            let percent = 5 + ((done as u64 * 35) / total.max(1) as u64) as u8;
            crate::state::emit_project_load_message(
                app,
                percent,
                format!("Copiando {done}/{total}..."),
            );
        },
    );
    match copied {
        None => Ok(None),
        Some(project) => {
            staged.project = project?.to_string_lossy().into_owned();
            Ok(Some(staged))
        }
    }
}

fn import_external_project_off_lock(
    app: &AppHandle,
    state: &DesktopState,
    project_path: &str,
    insert_at_seconds: f64,
) -> Result<TransportSnapshot, String> {
    crate::state::emit_project_load_message(app, 5, "Leyendo proyecto externo...".into());

    // Android: the "path" is a folder the user picked, not one we can read.
    // Copy the project into the open session first and import from there.
    #[cfg(target_os = "android")]
    let staged = stage_picked_external_project(app, state, project_path)?;
    #[cfg(target_os = "android")]
    let (project_path, external_audio) = match &staged {
        Some(staged) => (staged.project.as_str(), crate::state::ExternalAudio::Staged),
        None => (project_path, crate::state::ExternalAudio::InPlace),
    };
    #[cfg(not(target_os = "android"))]
    let external_audio = crate::state::ExternalAudio::InPlace;

    // Parse and validate BEFORE the bootstrap below: a project that cannot be
    // imported must not leave an empty `import-session-…` open behind the
    // error. Also keeps the parse off the session lock.
    let parsed =
        crate::state::parse_external_project(project_path).map_err(|error| error.to_string())?;

    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    // Make sure there is a song to append into (the timeline drop can happen on
    // an empty session too — same bootstrap the wizard import uses).
    session
        .ensure_song_loaded_for_external_import(app, &state.audio)
        .map_err(|error| error.to_string())?;

    // The drop X is the DESIRED position; the import resolves it against
    // existing songs (falling back to the setlist end if it would overlap),
    // since a whole project becomes song region(s) that may not overlap.
    let response = session
        .import_parsed_external_project_at(
            parsed,
            insert_at_seconds,
            true,
            external_audio,
            &state.audio,
        )
        .map_err(|error| error.to_string())?;
    // Return as soon as the model is ready; `spawn_project_work` emits
    // project:load-complete and THEN drains the decode in the background (see
    // its doc comment). Waiting here would also hold the session lock for the
    // whole decode — `session` is still borrowed — so a big Reaper/Ableton
    // project froze the UI exactly the way the .ltset import used to.
    Ok(response.snapshot)
}

// Two dialogs, then the WHOLE import inline: parse the .rpp/.als, decode
// every source, wait for preparation and save-as. `(async)` because that
// tail is seconds to minutes of work and it ran on the main thread. The
// rfd pickers above run off the main thread too, which is already how
// export_region_as_package (an `async fn` command) has always opened them.
#[tauri::command(async)]
pub fn pick_and_import_external_project_from_dialog(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<Option<SongPackageImportResponse>, String> {
    eprintln!("[libretracks-import] command wizard import start");
    // Mirror the .ltset import flow: pick the source FIRST, then choose where to
    // save. Choosing the file before the destination reads more naturally and
    // lets us default the new session name to the imported project's name.
    let picked_file = FileDialog::new()
        .add_filter(&crate::infra::ui_text::ui_text("nativeDialogs.filterReaperAbleton"), &["rpp", "als"])
        .add_filter(&crate::infra::ui_text::ui_text("nativeDialogs.filterReaper"), &["rpp"])
        .add_filter(&crate::infra::ui_text::ui_text("nativeDialogs.filterAbleton"), &["als"])
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.selectExternalProject"))
        .pick_file();

    let Some(project_file) = picked_file else {
        eprintln!("[libretracks-import] command wizard import cancelled at external project picker");
        return Ok(None);
    };
    eprintln!(
        "[libretracks-import] wizard source selected={} ",
        project_file.to_string_lossy()
    );

    // Default the new project to <app_data>/songs/<source-name>, matching the
    // .ltset import and Create/Save-As. The user can still place it anywhere.
    let default_directory = crate::state::create_song_default_directory(&app);
    let default_name = project_file
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("Proyecto importado")
        .to_string();
    let target_pick = FileDialog::new()
        .add_filter("LibreTracks Session", &["ltsession"])
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.saveImportedProject"))
        .set_directory(&default_directory)
        .set_file_name(&crate::state::default_project_file_name(&default_name))
        .save_file();

    let Some(target_pick) = target_pick else {
        eprintln!("[libretracks-import] command wizard import cancelled at save target picker");
        return Ok(None);
    };
    eprintln!(
        "[libretracks-import] wizard target selected={} ",
        target_pick.to_string_lossy()
    );

    // Parse and validate before the bootstrap session exists (see
    // `import_external_project_off_lock`).
    let parsed = crate::state::parse_external_project(project_file.to_string_lossy().as_ref())
        .map_err(|error| error.to_string())?;

    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .ensure_song_loaded_for_external_import(&app, &state.audio)
        .map_err(|error| error.to_string())?;
    let insert_at_seconds = session.transport_position_seconds();
    session
        .import_parsed_external_project_at(
            parsed,
            insert_at_seconds,
            false,
            crate::state::ExternalAudio::InPlace,
            &state.audio,
        )
        .map_err(|error| error.to_string())?;
    eprintln!("[libretracks-import] wizard waiting for post-import audio preparation");
    session
        .finalize_project_audio_preparation(&app, &state.audio)
        .map_err(|error| error.to_string())?;
    eprintln!("[libretracks-import] wizard post-import audio preparation completed");
    eprintln!("[libretracks-import] wizard import_external_project finished; saving-as target");
    let snapshot = session
        .save_project_as_to_path(target_pick)
        .map_err(|error| error.to_string())?;
    eprintln!(
        "[libretracks-import] wizard save_project_as_to_path finished revision={}",
        snapshot.project_revision
    );
    let library_assets = session
        .get_library_assets()
        .map_err(|error| error.to_string())?;
    eprintln!(
        "[libretracks-import] command wizard import done assets={}",
        library_assets.len()
    );

    Ok(Some(SongPackageImportResponse {
        snapshot,
        library_assets,
    }))
}

#[tauri::command]
pub fn pick_and_import_external_project_into_session_from_dialog(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<Option<SongPackageImportResponse>, String> {
    eprintln!("[libretracks-import] command session import start");
    let picked_file = FileDialog::new()
        .add_filter(&crate::infra::ui_text::ui_text("nativeDialogs.filterReaperAbleton"), &["rpp", "als"])
        .add_filter(&crate::infra::ui_text::ui_text("nativeDialogs.filterReaper"), &["rpp"])
        .add_filter(&crate::infra::ui_text::ui_text("nativeDialogs.filterAbleton"), &["als"])
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.selectExternalProject"))
        .pick_file();

    let Some(project_file) = picked_file else {
        eprintln!("[libretracks-import] command session import cancelled at external project picker");
        return Ok(None);
    };
    eprintln!(
        "[libretracks-import] session source selected={} ",
        project_file.to_string_lossy()
    );

    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    // Append the imported project AFTER the current setlist. Its region (a whole
    // song) must not overlap the existing ones, so we insert at the end of the
    // last region rather than at the playhead (which is usually 0 and overlapped
    // the first song → "regions out of order or overlap").
    let insert_at_seconds = session.setlist_end_seconds();
    eprintln!(
        "[libretracks-import] session import appending at setlist end={insert_at_seconds:.3}s"
    );
    let response = session
        .import_external_project(
            project_file.to_string_lossy().as_ref(),
            insert_at_seconds,
            &state.audio,
        )
        .map_err(|error| error.to_string())?;
    eprintln!("[libretracks-import] session waiting for post-import audio preparation");
    session
        .finalize_project_audio_preparation(&app, &state.audio)
        .map_err(|error| error.to_string())?;
    eprintln!("[libretracks-import] session post-import audio preparation completed");
    eprintln!(
        "[libretracks-import] command session import done revision={} assets={}",
        response.snapshot.project_revision,
        response.library_assets.len()
    );

    Ok(Some(response))
}

/// Mobile: let the user pick a Reaper/Ableton project and return the path of
/// its `.als`/`.rpp`, for [`start_import_external_project_from_path`] (the same
/// worker flow the desktop timeline drop uses, so the parser and the importer
/// are shared with the desktop).
///
/// The audio lives NEXT to the project file and the sandbox only opens what
/// the picker handed over, so on iOS the user picks the project FOLDER: the
/// plugin keeps a security-scoped bookmark on the whole tree and the parser's
/// search for stems relative to the project works as it does on a PC. Android
/// also picks the folder, but gives no path to it: what comes back is a handle
/// the import turns into a copy (see `platform::android_external_project`).
#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command(async)]
pub async fn pick_external_project_path(app: AppHandle) -> Result<Option<String>, String> {
    #[cfg(target_os = "ios")]
    {
        let Some(folder) = libretracks_ios_folder_picker::pick_folder(app).await? else {
            return Ok(None);
        };
        let project = crate::external_project_folder::find_external_project_in_folder(
            std::path::Path::new(&folder),
        )?;
        Ok(Some(project.to_string_lossy().into_owned()))
    }

    #[cfg(target_os = "android")]
    {
        let _ = app;
        // The picker blocks until the user answers.
        tauri::async_runtime::spawn_blocking(crate::platform::android_external_project::pick_project)
            .await
            .map_err(|error| format!("folder picker worker failed: {error}"))?
    }
}

/// Spawn the heavy half of a dialog-driven project operation on a worker
/// thread, emitting `project:load-complete` when it finishes. The native rfd
/// dialog must run on the calling (main) thread on macOS, but the lock + engine
/// work must NOT run there: running it on the main thread freezes the macOS run loop and
/// hangs the window on the "Applying changes" overlay. The frontend awaits the
/// completion event (see `openProject`/`createSong` in desktopApi.ts).
fn spawn_project_work<F>(app: &AppHandle, work: F)
where
    F: FnOnce(&AppHandle, &DesktopState) -> Result<TransportSnapshot, String> + Send + 'static,
{
    spawn_project_work_inner(app, work, false);
}

/// Like [`spawn_project_work`], but after publishing the result it keeps
/// draining `wait_for_project_audio_preparation_unlocked` in the background so
/// the loading progress events — and the "Preparando audio…" indicator they
/// feed — flow until every source is decoded. For flows that BRING IN AUDIO
/// (imports) and return as soon as the model is ready.
///
/// Deliberately NOT the default: that drain ends in
/// `finish_project_audio_preparation`, which takes the session lock and does
/// real waveform/prearm work. Running it after every project command (create,
/// save-as, from-template — flows with no new audio) put that work in the
/// background of whatever the user did next. Measured: it broke 6 tests in
/// `session.e2e.ts`, starting with a wheel-scroll that could no longer align
/// the camera. Only attach it where new audio actually needs decoding.
fn spawn_project_work_with_audio_prep<F>(app: &AppHandle, work: F)
where
    F: FnOnce(&AppHandle, &DesktopState) -> Result<TransportSnapshot, String> + Send + 'static,
{
    spawn_project_work_inner(app, work, true);
}

fn spawn_project_work_inner<F>(app: &AppHandle, work: F, drain_audio_prep: bool)
where
    F: FnOnce(&AppHandle, &DesktopState) -> Result<TransportSnapshot, String> + Send + 'static,
{
    let worker_app = app.clone();
    thread::spawn(move || {
        let state = worker_app.state::<DesktopState>();
        let result = work(&worker_app, &state);

        match result {
            Ok(snapshot) => {
                emit_transport_lifecycle_event(&worker_app, "sync", &snapshot);
                emit_project_load_complete_event(
                    &worker_app,
                    ProjectLoadCompleteEventPayload {
                        snapshot: Some(snapshot),
                        error: None,
                    },
                );
                if drain_audio_prep {
                    if let Err(error) = DesktopSession::wait_for_project_audio_preparation_unlocked(
                        &worker_app,
                        &state,
                        &state.audio,
                    ) {
                        crate::infra::error_log::write_error(&format!(
                            "background audio preparation failed: {error}"
                        ));
                    }
                }
            }
            Err(error) => {
                crate::infra::error_log::write_error(&format!("project load/save failed: {error}"));
                emit_project_load_complete_event(
                    &worker_app,
                    ProjectLoadCompleteEventPayload {
                        snapshot: None,
                        error: Some(error),
                    },
                );
            }
        }
    });
}

#[tauri::command]
pub fn start_create_song(app: AppHandle) -> Result<bool, String> {
    // project_root() needs the AppHandle; build the default dir here so the
    // dialog still opens in <app_data>/songs as before.
    let default_directory = crate::state::create_song_default_directory(&app);
    let target_pick = FileDialog::new()
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.createProject"))
        .set_directory(&default_directory)
        .add_filter("LibreTracks Session", &["ltsession"])
        .set_file_name(&crate::state::default_new_session_file_name(&app.state::<DesktopState>().audio))
        .save_file();

    let Some(target_pick) = target_pick else {
        return Ok(false);
    };

    spawn_project_work(&app, move |_worker_app, state| {
        let mut session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .create_song_at_path(
                target_pick,
                crate::state::ExistingProjectDir::Refuse,
                &state.audio,
            )
            .map_err(|error| error.to_string())
    });

    Ok(true)
}

/// Sanitize a user-typed session name into a safe folder/file stem: path
/// separators and characters Windows rejects become spaces, and leading or
/// trailing dots/spaces are trimmed so the result is a valid directory name
/// on every platform.
fn sanitize_session_name(raw: &str) -> Result<String, String> {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let cleaned = cleaned
        .trim()
        .trim_matches('.')
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return Err("El nombre del proyecto está vacío".to_string());
    }
    Ok(cleaned)
}

/// Create a session by name directly in the default songs folder, without a
/// native save dialog. This is the Android landing flow (`rfd` has no Android
/// backend), but it works on any platform. Same worker + progress events as
/// `start_create_song`.
#[tauri::command(async)]
pub fn start_create_song_named(app: AppHandle, name: String) -> Result<bool, String> {
    start_create_song_named_at(app, name, None)
}

/// Create a session by name inside a caller-chosen parent folder — the Android
/// "choose where to save" flow, mirroring the desktop save dialog. When
/// `parent_dir` is `None` this behaves exactly like the default-folder create;
/// when `Some`, the session folder is placed under that directory (collisions
/// get a `-2`, `-3`… suffix so we never clobber an existing session). Same
/// worker + progress events as `start_create_song`.
#[tauri::command(async)]
pub fn start_create_song_named_at(
    app: AppHandle,
    name: String,
    parent_dir: Option<String>,
) -> Result<bool, String> {
    let name = sanitize_session_name(&name)?;
    let target_pick = named_session_target(&app, &name, parent_dir)?;

    spawn_project_work(&app, move |_worker_app, state| {
        let mut session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .create_song_at_path(
                target_pick,
                crate::state::ExistingProjectDir::ReuseIfNoSession,
                &state.audio,
            )
            .map_err(|error| error.to_string())
    });

    Ok(true)
}

/// Resolve the pseudo save-file path consumed by `create_song_at_path_with`
/// for the Android name + parent-folder flow. Shared by empty sessions and
/// sessions seeded from a template so both handle collisions identically.
fn named_session_target(
    app: &AppHandle,
    name: &str,
    parent_dir: Option<String>,
) -> Result<std::path::PathBuf, String> {
    match parent_dir {
        Some(parent) => {
            let parent = std::path::PathBuf::from(parent);
            if !parent.is_dir() {
                return Err(format!(
                    "La carpeta destino no existe: {}",
                    parent.display()
                ));
            }
            Ok(session_target_in_parent(&parent, name))
        }
        None => {
            let default_directory = crate::state::create_song_default_directory(&app);
            if default_directory.join(&name).exists() {
                return Err(format!("Ya existe un proyecto llamado \"{name}\""));
            }
            let _ = std::fs::create_dir_all(&default_directory);
            Ok(default_directory.join(crate::state::default_project_file_name(&name)))
        }
    }
}

/// Pseudo save-file path for a new session named `name` inside the user-chosen
/// `parent`. `create_song_at_path_with` inflates `<pick parent>/<pick stem>/`,
/// so this returns `<dir parent>/<dir name>.ltsession` — NOT a path inside the
/// session folder, which would nest it twice (`…/Name/Name/Name.ltsession`).
fn session_target_in_parent(parent: &std::path::Path, name: &str) -> std::path::PathBuf {
    // When the user navigated into (or created) a folder already named like the
    // session, nesting another `<name>/` under it would produce `…/Test/Test/`.
    // If that folder holds no session of its own, inflate directly there.
    let parent_is_named_like_session = parent
        .file_name()
        .and_then(|value| value.to_str())
        .map(|dir_name| dir_name.eq_ignore_ascii_case(name))
        .unwrap_or(false);
    let song_dir = if parent_is_named_like_session && !dir_holds_session(parent) {
        parent.to_path_buf()
    } else {
        // A chosen folder may already hold a same-named session; pick a fresh
        // `<name>`, `<name>-2`… folder instead of failing so the user isn't
        // forced to rename.
        unique_session_dir(parent, name)
    };
    let dir_name = song_dir
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or(name)
        .to_string();
    let base = song_dir
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| parent.to_path_buf());
    base.join(crate::state::default_project_file_name(&dir_name))
}

/// Let the user choose where a new session should be saved and return the
/// picked PARENT directory as a real filesystem path — the frontend then calls
/// `start_create_song_named_at` with it, so the session lands in
/// `<chosen>/<name>/`. Returns `None` when the user cancels. iOS uses a native
/// directory picker and persists the resulting security-scoped bookmark.
///
/// Android has no folder chooser in the dialog plugin, so this reuses the SAF
/// create-document dialog (the system "save as" UI): we suggest
/// `<name>.ltsession` and derive the chosen folder from where the user places
/// it. Errors when the pick is a provider-virtualized location that doesn't map
/// to a real path (Drive, the Downloads shortcut…), since the engine streams
/// audio by path and can't use those.
#[tauri::command]
pub async fn pick_session_folder(app: AppHandle, name: String) -> Result<Option<String>, String> {
    let name = sanitize_session_name(&name)?;

    #[cfg(target_os = "android")]
    {
        let suggested = crate::state::default_project_file_name(&name);
        let Some(picked) =
            crate::platform::mobile_files::save_file(&app, &crate::infra::ui_text::ui_text("nativeDialogs.saveSession"), &suggested)
        else {
            return Ok(None);
        };
        match crate::platform::mobile_files::resolve_picked_document_parent(&picked) {
            Some(path) => Ok(Some(path.to_string_lossy().into_owned())),
            None => Err(
                "No se puede crear la sesión en esa ubicación. Navega al almacenamiento \
                 del dispositivo (por ejemplo Música o Documentos) en vez de a un acceso \
                 directo como 'Descargas' o una unidad en la nube, que no tienen una ruta \
                 real. Si es la primera vez, concede a LibreTracks el permiso de acceso a \
                 archivos."
                    .to_string(),
            ),
        }
    }

    #[cfg(target_os = "ios")]
    {
        let _ = &name;
        crate::commands::system::write_picker_diagnostic(
            &app,
            "rust",
            "pick_session_folder entered; calling Swift plugin",
        );
        let result = libretracks_ios_folder_picker::pick_folder(app.clone()).await;
        crate::commands::system::write_picker_diagnostic(
            &app,
            "rust",
            match &result {
                Ok(Some(_)) => "Swift plugin returned a selected folder",
                Ok(None) => "Swift plugin returned cancellation",
                Err(_) => "Swift plugin returned an error",
            },
        );
        result
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = (&app, &name);
        let picked = FileDialog::new()
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.saveSession"))
            .pick_folder();
        Ok(picked.map(|path| path.to_string_lossy().into_owned()))
    }
}

/// List the sessions living in the default songs folder (most recently
/// modified first) so the Android landing screen can offer them without a
/// native "open file" dialog.
#[tauri::command(async)]
pub fn list_default_sessions(app: AppHandle) -> Result<Vec<crate::state::SessionSummary>, String> {
    Ok(crate::state::list_default_sessions(&app))
}

/// Delete a session — its project file, audio and caches — from the device.
///
/// The mobile landing screen is the only way in: a phone has no file manager
/// worth the name, so a session imported by mistake (or one that filled the
/// device) could not be got rid of at all. The UI confirms first; this is the
/// destructive half and it validates everything itself
/// ([`crate::state::resolve_session_dir_to_delete`]), because what it runs is
/// a recursive remove.
///
/// Refuses the session that is currently open: unloading it mid-delete would
/// leave the engine streaming files that no longer exist. The caller is told
/// to open another session first.
#[tauri::command(async)]
pub fn delete_session_at(
    app: AppHandle,
    song_file: String,
    state: State<'_, DesktopState>,
) -> Result<bool, String> {
    // Recientes guarda rutas absolutas, y en iOS el contenedor de la app cambia
    // de ruta al actualizar: la sesion sigue ahi, bajo otro UUID.
    let song_file =
        crate::platform::ios_container::current_location(std::path::Path::new(&song_file));

    // Android keeps every session inside its own songs folders, so the delete
    // is fenced to those. Elsewhere sessions live wherever the user saved
    // them and there is no such fence to apply.
    #[cfg(target_os = "android")]
    let allowed_roots = crate::state::default_session_dirs(&app);
    #[cfg(not(target_os = "android"))]
    let allowed_roots: Vec<std::path::PathBuf> = {
        let _ = &app;
        Vec::new()
    };

    // `None` = la sesion ya no esta en el dispositivo. Borrar lo que no existe
    // es justo lo que se ha pedido, asi que se sale bien y quien llamo puede
    // quitar su entrada de recientes.
    let Some(song_dir) = crate::state::resolve_session_dir_to_delete(&song_file, &allowed_roots)?
    else {
        // Nada borrado: quien llama lo dice, en vez de dar por eliminado un
        // proyecto que no estaba.
        return Ok(false);
    };

    // Read the open session's folder under a brief lock and release it before
    // the delete: removing gigabytes of audio under the session lock is what
    // freezes the UI (see the .ltset import).
    let open_song_dir = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session.song_dir.clone()
    };
    if open_song_dir
        .as_deref()
        .is_some_and(|open| crate::state::same_dir(open, &song_dir))
    {
        return Err(
            "Esa sesion esta abierta. Abre o crea otra sesion antes de borrarla.".to_string(),
        );
    }

    std::fs::remove_dir_all(&song_dir)
        .map(|()| true)
        .map_err(|error| format!("No se pudo borrar la sesion: {error}"))
}

/// List the reusable `.lttemplate` files in the default templates folder so the
/// landing screen can offer them when creating a new session.
#[tauri::command(async)]
pub fn list_session_templates(app: AppHandle) -> Result<Vec<crate::state::TemplateSummary>, String> {
    Ok(crate::state::list_default_templates(&app))
}

/// Save the currently loaded session as a portable `.lttemplate` file. Opens a
/// save dialog seeded to the default templates folder; the user may pick any
/// location so templates can be carried between machines.
#[tauri::command]
pub fn start_save_session_as_template(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<bool, String> {
    let song_title = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .engine
            .song()
            .map(|song| song.title.clone())
            .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?
    };

    #[cfg(target_os = "android")]
    {
        let template_name = sanitize_session_name(&song_title)?;
        let file_name = format!("{template_name}.lttemplate");
        let Some(target) = crate::platform::mobile_files::save_file(
            &app,
            &crate::infra::ui_text::ui_text("nativeDialogs.saveAsTemplate"),
            &file_name,
        ) else {
            return Ok(false);
        };
        let temporary = crate::platform::mobile_files::export_temp_path(&app, &file_name)?;
        {
            let session = state
                .session
                .lock()
                .map_err(|_| DesktopError::StatePoisoned.to_string())?;
            session
                .save_current_as_template(temporary.clone())
                .map_err(|error| {
                    crate::infra::error_log::log_command_err("start_save_session_as_template", error)
                })?;
        }
        let export_result = crate::platform::mobile_files::copy_path_to_picked_target(
            &app,
            &temporary,
            &target,
        );
        if export_result.is_ok() {
            let catalog_dir = crate::state::templates_default_directory(&app);
            std::fs::create_dir_all(&catalog_dir).map_err(|error| error.to_string())?;
            std::fs::copy(&temporary, catalog_dir.join(&file_name))
                .map_err(|error| error.to_string())?;
        }
        let _ = std::fs::remove_file(&temporary);
        export_result?;
        return Ok(true);
    }

    // iOS has no save dialog wired here (the shim answers every pick as a
    // cancel, so this used to do nothing at all). Templates are kilobytes and
    // only ever used from the templates folder, so it saves straight there,
    // under the session's name; carrying them to another device is what the
    // cloud is for.
    #[cfg(target_os = "ios")]
    {
        let template_name = sanitize_session_name(&song_title)?;
        let catalog_dir = crate::state::templates_default_directory(&app);
        std::fs::create_dir_all(&catalog_dir).map_err(|error| error.to_string())?;
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        return session
            .save_current_as_template(catalog_dir.join(format!("{template_name}.lttemplate")))
            .map(|_| true)
            .map_err(|error| {
                crate::infra::error_log::log_command_err("start_save_session_as_template", error)
            });
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let default_directory = crate::state::templates_default_directory(&app);
        // Ensure the suggested folder exists so the dialog can open there.
        let _ = std::fs::create_dir_all(&default_directory);
        let target_pick = FileDialog::new()
            .add_filter("LibreTracks Template", &["lttemplate"])
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.saveAsTemplate"))
            .set_directory(&default_directory)
            .set_file_name(&format!("{song_title}.lttemplate"))
            .save_file();

        let Some(target_pick) = target_pick else {
            return Ok(false);
        };

        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .save_current_as_template(target_pick)
            .map(|_| true)
            .map_err(|error| {
                crate::infra::error_log::log_command_err("start_save_session_as_template", error)
            })
    }
}

/// Save the current session as a `.lttemplate` at an explicit path, bypassing
/// the native save dialog. Mirrors `start_save_session_as_template` but takes
/// the target path directly — used by the E2E automation seam, which cannot
/// pilot the native file dialog. Not wired into any production UI.
#[tauri::command(async)]
pub fn save_session_as_template_at(
    state: State<'_, DesktopState>,
    template_path: String,
) -> Result<bool, String> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .save_current_as_template(std::path::PathBuf::from(template_path))
        .map(|_| true)
        .map_err(|error| {
            crate::infra::error_log::log_command_err("save_session_as_template_at", error)
        })
}

/// Create a named session from a known template without a desktop save dialog.
#[tauri::command(async)]
pub fn start_create_song_from_template_named_at(
    app: AppHandle,
    template_path: String,
    name: String,
    parent_dir: Option<String>,
) -> Result<bool, String> {
    let name = sanitize_session_name(&name)?;
    let target_pick = named_session_target(&app, &name, parent_dir)?;
    let template_path = std::path::PathBuf::from(template_path);

    spawn_project_work(&app, move |_worker_app, state| {
        let mut session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .create_song_from_template_path(
                template_path,
                target_pick,
                crate::state::ExistingProjectDir::ReuseIfNoSession,
                &state.audio,
            )
            .map_err(|error| error.to_string())
    });

    Ok(true)
}

/// Create a new session from a template file already known by path (a template
/// listed on the landing screen). Opens a save dialog for the new project
/// location, then builds it off the template on a worker thread.
#[tauri::command]
pub fn start_create_song_from_template_path(
    app: AppHandle,
    template_path: String,
) -> Result<bool, String> {
    let template_path = std::path::PathBuf::from(template_path);
    let default_directory = crate::state::create_song_default_directory(&app);
    let target_pick = FileDialog::new()
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.createFromTemplate"))
        .set_directory(&default_directory)
        .add_filter("LibreTracks Session", &["ltsession"])
        .set_file_name(&crate::state::default_new_session_file_name(&app.state::<DesktopState>().audio))
        .save_file();

    let Some(target_pick) = target_pick else {
        return Ok(false);
    };

    spawn_project_work(&app, move |_worker_app, state| {
        let mut session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .create_song_from_template_path(
                template_path,
                target_pick,
                crate::state::ExistingProjectDir::Refuse,
                &state.audio,
            )
            .map_err(|error| error.to_string())
    });

    Ok(true)
}

/// Create a new session from a template chosen via an open dialog (e.g. a
/// `.lttemplate` brought from another machine). Prompts first for the template
/// file, then for the new project location.
#[tauri::command]
pub fn start_create_song_from_template_file(app: AppHandle) -> Result<bool, String> {
    let default_directory = crate::state::templates_default_directory(&app);
    let template_pick = FileDialog::new()
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.chooseTemplate"))
        .set_directory(&default_directory)
        .add_filter("LibreTracks Template", &["lttemplate"])
        .pick_file();

    let Some(template_path) = template_pick else {
        return Ok(false);
    };

    let target_directory = crate::state::create_song_default_directory(&app);
    let target_pick = FileDialog::new()
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.createFromTemplate"))
        .set_directory(&target_directory)
        .add_filter("LibreTracks Session", &["ltsession"])
        .set_file_name(&crate::state::default_new_session_file_name(&app.state::<DesktopState>().audio))
        .save_file();

    let Some(target_pick) = target_pick else {
        return Ok(false);
    };

    spawn_project_work(&app, move |_worker_app, state| {
        let mut session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .create_song_from_template_path(
                template_path,
                target_pick,
                crate::state::ExistingProjectDir::Refuse,
                &state.audio,
            )
            .map_err(|error| error.to_string())
    });

    Ok(true)
}

/// Bring a `.lttemplate` already on disk into the templates folder (a cloud
/// download staged by the frontend, or a file the user dropped). `name_hint`
/// is the name the user knows it by, used when the staged file's own name is
/// not that.
#[tauri::command(async)]
pub fn import_session_template_from(
    app: AppHandle,
    source_path: String,
    name_hint: Option<String>,
) -> Result<crate::state::TemplateSummary, String> {
    crate::state::import_template_into_catalog(
        std::path::Path::new(&source_path),
        &crate::state::templates_default_directory(&app),
        name_hint.as_deref(),
    )
    .map_err(|error| {
        crate::infra::error_log::log_command_err("import_session_template_from", error)
    })
}

/// «Importar plantilla…» from this device: pick a `.lttemplate` and copy it
/// into the templates folder. `None` when the user cancels the picker.
///
/// Synchronous because the desktop picker (rfd) must open on the main thread.
/// The copy afterwards is a few kilobytes, nothing worth a worker.
#[cfg(not(target_os = "ios"))]
#[tauri::command]
pub fn pick_and_import_session_template(
    app: AppHandle,
) -> Result<Option<crate::state::TemplateSummary>, String> {
    let catalog_dir = crate::state::templates_default_directory(&app);

    #[cfg(target_os = "android")]
    {
        let Some(picked) =
            crate::platform::mobile_files::pick_file(&app, "Importar plantilla (.lttemplate)")
        else {
            return Ok(None);
        };
        let name = crate::platform::mobile_files::picked_file_name(&picked);
        let staged =
            crate::platform::mobile_files::stage_picked_file_to_temp(&app, &picked, &name)?;
        let result =
            crate::state::import_template_into_catalog(&staged, &catalog_dir, Some(&name));
        let _ = std::fs::remove_file(&staged);
        return result.map(Some).map_err(|error| {
            crate::infra::error_log::log_command_err("pick_and_import_session_template", error)
        });
    }

    #[cfg(not(target_os = "android"))]
    {
        let Some(source) = FileDialog::new()
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.importTemplate"))
            .add_filter("LibreTracks Template", &["lttemplate"])
            .pick_file()
        else {
            return Ok(None);
        };
        crate::state::import_template_into_catalog(&source, &catalog_dir, None)
            .map(Some)
            .map_err(|error| {
                crate::infra::error_log::log_command_err("pick_and_import_session_template", error)
            })
    }
}

/// iOS has no rfd dialog: the document picker hands back a sandbox path, as in
/// [`start_pick_and_import_song_from_dialog`].
#[cfg(target_os = "ios")]
#[tauri::command]
pub async fn pick_and_import_session_template(
    app: AppHandle,
) -> Result<Option<crate::state::TemplateSummary>, String> {
    let Some(picked) = libretracks_ios_folder_picker::pick_file(app.clone()).await? else {
        return Ok(None);
    };
    crate::state::import_template_into_catalog(
        std::path::Path::new(&picked),
        &crate::state::templates_default_directory(&app),
        None,
    )
    .map(Some)
    .map_err(|error| {
        crate::infra::error_log::log_command_err("pick_and_import_session_template", error)
    })
}

#[tauri::command(async)]
pub fn save_project(state: State<'_, DesktopState>) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .save_project()
        .map_err(|error| crate::infra::error_log::log_command_err("save_project", error))
}

/// Qué audio de la sesión no está, quién lo usa y dónde podría estar.
///
/// Lo pide la pantalla de ficheros que faltan, y también el aviso del
/// escenario para saber si hay que enseñarlo. Barato: recorre los clips y mira
/// el disco, sin abrir un solo fichero de audio.
#[tauri::command(async)]
pub fn get_missing_media(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::state::MissingMediaEntry>, String> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .missing_media()
        .map_err(|error| crate::infra::error_log::log_command_err("get_missing_media", error))
}

#[tauri::command(async)]
pub fn resolve_missing_file(
    old_path: String,
    new_path: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .resolve_missing_file(&old_path, &new_path, &state.audio)
        .map_err(|error| crate::infra::error_log::log_command_err("resolve_missing_file", error))
}

/// Lo que hizo «Buscar en una carpeta» en la pantalla de archivos que faltan.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderRelinkResult {
    /// La sesión tras volver a enlazar; `None` si no se encontró nada.
    pub snapshot: Option<TransportSnapshot>,
    pub relinked: usize,
    /// Con más de un candidato igual de bueno: siguen en la lista.
    pub ambiguous: usize,
    /// Los que seguían faltando antes de buscar.
    pub missing_before: usize,
}

/// Volver a enlazar de una vez todo lo que falta buscándolo dentro de
/// `folder` y sus subcarpetas (LIB-14: mover la carpeta de los multitracks
/// obligaba a enlazar 170 stems uno a uno). Con `song_id`, solo lo que falta
/// en esa canción: elegir la carpeta de una canción desempata los nombres que
/// se repiten en todo el repertorio (Click.wav, Guia.wav...).
///
/// El barrido del disco corre con el lock de la sesión SUELTO: una carpeta
/// grande tarda, y bajo el lock congela el transporte. Se aplica con
/// `relink_file_paths`, así que es una sola edición que se deshace de golpe.
#[tauri::command(async)]
pub fn relink_missing_from_folder(
    folder: String,
    song_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<FolderRelinkResult, String> {
    let missing = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .missing_media()
            .map_err(|error| crate::infra::error_log::log_command_err("relink_missing_from_folder", error))?
    };
    let missing = crate::state::missing_for_song(missing, song_id.as_deref());
    let missing_before = missing.len();
    if missing.is_empty() {
        return Ok(FolderRelinkResult { snapshot: None, relinked: 0, ambiguous: 0, missing_before });
    }

    let files = crate::state::list_files_under(std::path::Path::new(&folder));
    let plan = crate::state::plan_folder_relink(&missing, &files);
    if plan.mapping.is_empty() {
        return Ok(FolderRelinkResult {
            snapshot: None,
            relinked: 0,
            ambiguous: plan.ambiguous,
            missing_before,
        });
    }

    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    let snapshot = session
        .relink_file_paths(&plan.mapping, &state.audio)
        .map_err(|error| crate::infra::error_log::log_command_err("relink_missing_from_folder", error))?;
    Ok(FolderRelinkResult {
        snapshot: Some(snapshot),
        relinked: plan.mapping.len(),
        ambiguous: plan.ambiguous,
        missing_before,
    })
}

/// Quitar de la sesión un fichero que falta (clips y biblioteca). Ver
/// `DesktopSession::remove_missing_file`.
#[tauri::command(async)]
pub fn remove_missing_file(
    file_path: String,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .remove_missing_file(&file_path, &state.audio)
        .map_err(|error| crate::infra::error_log::log_command_err("remove_missing_file", error))
}

#[tauri::command]
pub fn start_save_project_as(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<bool, String> {
    // Read the current title under a short lock so we can seed the dialog's
    // default file name, then drop the lock before opening the (blocking)
    // dialog and spawning the heavy save onto a worker thread.
    let song_title = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .engine
            .song()
            .map(|song| song.title.clone())
            .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?
    };

    let target_pick = FileDialog::new()
        .add_filter("LibreTracks Session", &["ltsession"])
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.saveProjectAs"))
        .set_file_name(&crate::state::default_project_file_name(&song_title))
        .save_file();

    let Some(target_pick) = target_pick else {
        return Ok(false);
    };

    spawn_project_work(&app, move |_worker_app, state| {
        let mut session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .save_project_as_to_path(target_pick)
            .map_err(|error| error.to_string())
    });

    Ok(true)
}

#[tauri::command]
pub fn open_project_from_dialog(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<Option<TransportSnapshot>, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .open_project_from_dialog(&app, &state.audio)
        .map_err(|error| error.to_string())
}

#[tauri::command(async)]
pub fn get_project_load_progress_snapshot(
    state: State<'_, DesktopState>,
) -> Result<Option<ProjectLoadProgressEvent>, String> {
    state
        .project_load_progress
        .lock()
        .map(|progress| progress.clone())
        .map_err(|_| DesktopError::StatePoisoned.to_string())
}

#[tauri::command]
pub async fn start_open_project_from_dialog(app: AppHandle) -> Result<bool, String> {
    // Android: the system picker (which remembers the app's last folder on
    // its own) returns a content:// URI; opening IN PLACE needs the real
    // path — a session is a folder the engine streams by path — so resolve
    // it and fall out with a clear message when the location can't map to
    // one (cloud providers, the virtual Downloads shortcut).
    #[cfg(target_os = "android")]
    let song_file = {
        let Some(picked) =
            crate::platform::mobile_files::pick_file(&app, &crate::infra::ui_text::ui_text("nativeDialogs.selectSessionFile"))
        else {
            return Ok(false);
        };
        let Some(path) = crate::platform::mobile_files::resolve_picked_file_to_path(&picked) else {
            return Err(
                "No se puede abrir una sesión desde esa ubicación. Navega al \
                 almacenamiento del dispositivo (no a accesos directos como \
                 'Descargas' o unidades en la nube), o usa Importar sesión \
                 (.ltset). Si es la primera vez, concede a LibreTracks el \
                 permiso de acceso a archivos."
                    .into(),
            );
        };
        if path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| !ext.eq_ignore_ascii_case("ltsession"))
            .unwrap_or(true)
        {
            return Err("Selecciona un archivo .ltsession".into());
        }
        path
    };

    // A LibreTracks session is a directory, not just its manifest. Selecting
    // the folder gives iOS recursive security-scoped access to the manifest,
    // audio and sidecars, and the native plugin bookmarks that grant so recent
    // sessions remain openable after relaunch.
    #[cfg(target_os = "ios")]
    let song_file = {
        crate::commands::system::write_picker_diagnostic(
            &app,
            "rust",
            "start_open_project_from_dialog entered; calling Swift plugin",
        );
        let picked_folder = libretracks_ios_folder_picker::pick_folder(app.clone()).await;
        crate::commands::system::write_picker_diagnostic(
            &app,
            "rust",
            match &picked_folder {
                Ok(Some(_)) => "Swift plugin returned a selected folder for open",
                Ok(None) => "Swift plugin returned cancellation for open",
                Err(_) => "Swift plugin returned an error for open",
            },
        );
        let Some(folder) = picked_folder? else {
            return Ok(false);
        };
        let folder = std::path::PathBuf::from(folder);
        session_file_in_dir(&folder).ok_or_else(|| {
            format!(
                "La carpeta seleccionada no contiene una sesión de LibreTracks (.ltsession): {}",
                folder.display()
            )
        })?
    };

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let song_file = {
        let song_file = FileDialog::new()
            .add_filter("LibreTracks Session", &["ltsession"])
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.selectSessionFile"))
            .pick_file();

        let Some(song_file) = song_file else {
            return Ok(false);
        };
        song_file
    };

    // The native panel just granted access to the picked `.ltsession`; capture
    // a security-scoped bookmark of its containing folder now, while the grant
    // is fresh, so future reopens (and the audio reads inside) don't prompt.
    //
    // `begin_open_project_from_path` also bookmarks the folder, but only this
    // call site runs with the panel's grant still in hand — the deciding moment
    // for a folder the app has never been given access to before.
    if let Some(folder) = song_file.parent() {
        crate::platform::macos_bookmarks::remember_folder(&app, folder);
    }

    spawn_open_project_worker(&app, song_file);
    Ok(true)
}

/// Open a session whose `.ltsession` path is already known — the Android
/// landing screen picks from `list_default_sessions` instead of a native
/// file dialog. Same worker + progress events as the dialog flow.
#[tauri::command(async)]
pub fn start_open_project_from_path(app: AppHandle, song_file: String) -> Result<bool, String> {
    let song_file =
        crate::platform::ios_container::current_location(std::path::Path::new(&song_file));
    if !song_file.is_file() {
        return Err(format!(
            "No se encontró el archivo de sesión: {}",
            song_file.display()
        ));
    }

    spawn_open_project_worker(&app, song_file);
    Ok(true)
}

fn spawn_open_project_worker(app: &AppHandle, song_file: std::path::PathBuf) {
    let worker_app = app.clone();
    thread::spawn(move || {
        let state = worker_app.state::<DesktopState>();

        // macOS folder access is acquired inside `begin_open_project_from_path`
        // and held by the session itself, not by this worker: it has to survive
        // past the load so the streaming reads during playback stay clear of
        // TCC. Holding it in a local here would release it the moment this
        // thread ends, which is the mid-playback prompt bug from 1.10.

        // Open the session as soon as the MODEL is ready and let the audio
        // decode finish in the background — the "deferred preparation" model
        // the .ltpkg import already uses.
        //
        // Waiting for every source before showing anything meant a big session
        // (39 stems / ~2 GB in the report that motivated this) left the user
        // staring at a frozen-looking screen for minutes. Now the timeline
        // appears immediately and the existing non-modal "Preparando audio…"
        // indicator (driven by the transport snapshot's SourceReadinessSummary,
        // see sourcesPrepare.ts) reports real progress until every source is
        // ready — so it is always visible that the audio is NOT ready yet.
        //
        // Playback is progressive: decoded blocks sound, the rest is silent.
        //
        // A panic inside the load must still end in a load-complete event:
        // without it the frontend never leaves "Cargando sesion de audio..."
        // and the only trace is a PANIC line in errors.log.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || -> Result<TransportSnapshot, String> {
                let mut session = state
                    .session
                    .lock()
                    .map_err(|_| DesktopError::StatePoisoned.to_string())?;
                let snapshot = session
                    .begin_open_project_from_path(&worker_app, &state.audio, song_file)
                    .map_err(|error| error.to_string())?;
                Ok(snapshot)
            },
        ))
        .unwrap_or_else(|payload| {
            let message = payload
                .downcast_ref::<&str>()
                .map(|message| (*message).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "error interno".to_string());
            Err(format!("No se pudo abrir la sesion: {message}"))
        });

        match result {
            Ok(snapshot) => {
                emit_transport_lifecycle_event(&worker_app, "sync", &snapshot);
                emit_project_load_complete_event(
                    &worker_app,
                    ProjectLoadCompleteEventPayload {
                        snapshot: Some(snapshot),
                        error: None,
                    },
                );
                // The session is open and interactive; keep draining source
                // readiness on THIS worker thread so the loading progress
                // events (and the "Preparando audio…" indicator they feed)
                // keep flowing until every source is decoded. Nothing waits on
                // it — the result is only used to log a failure.
                if let Err(error) = DesktopSession::wait_for_project_audio_preparation_unlocked(
                    &worker_app,
                    &state,
                    &state.audio,
                ) {
                    crate::infra::error_log::write_error(&format!(
                        "background audio preparation failed: {error}"
                    ));
                }
            }
            Err(error) => {
                crate::infra::error_log::write_error(&format!("project load/save failed: {error}"));
                emit_project_load_complete_event(
                    &worker_app,
                    ProjectLoadCompleteEventPayload {
                        snapshot: None,
                        error: Some(error),
                    },
                );
            }
        }
    });
}

#[tauri::command(async)]
pub fn create_clip(
    app: AppHandle,
    track_id: String,
    file_path: String,
    timeline_start_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let snapshot = session
        .create_clip(&track_id, &file_path, timeline_start_seconds, &state.audio)
        .map_err(|error| error.to_string())?;

    if let Some(song_dir) = snapshot.song_dir.as_deref() {
        emit_ready_library_waveforms(&app, &state, &mut session, song_dir, &[file_path])?;
    }

    Ok(snapshot)
}

#[tauri::command(async)]
pub fn create_clips_batch(
    app: AppHandle,
    requests: Vec<CreateClipRequest>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let snapshot = session
        .create_clips_batch(&requests, &state.audio)
        .map_err(|error| error.to_string())?;

    if let Some(song_dir) = snapshot.song_dir.as_deref() {
        let requested_paths = requests
            .iter()
            .map(|request| request.file_path.clone())
            .collect::<Vec<_>>();
        emit_ready_library_waveforms(&app, &state, &mut session, song_dir, &requested_paths)?;
    }

    Ok(snapshot)
}

/// Evento con lo que la plantilla organizó en el último drop de stems
/// (`{ matched, unmatched }`), para el toast «12 stems organizados».
pub const TEMPLATE_DROP_SUMMARY_EVENT: &str = "song-template:drop-summary";

fn emit_template_drop_summary(app: &AppHandle, session: &mut crate::state::DesktopSession) {
    if let Some(summary) = session.last_template_drop.take() {
        if let Err(error) = app.emit(TEMPLATE_DROP_SUMMARY_EVENT, summary) {
            eprintln!("[song-templates] failed to emit drop summary: {error}");
        }
    }
}

/// Drop one or more audio files into a compact-view song column. The
/// state layer creates an auto track per file; the file stem becomes
/// the track name. Used by the compact view's drop handler.
#[tauri::command(async)]
pub fn create_clips_with_auto_tracks(
    app: AppHandle,
    requests: Vec<CreateClipWithAutoTrackRequest>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let snapshot = session
        .create_clips_with_auto_tracks(&requests, &state.audio)
        .map_err(|error| error.to_string())?;
    emit_template_drop_summary(&app, &mut session);

    if let Some(song_dir) = snapshot.song_dir.as_deref() {
        let requested_paths = requests
            .iter()
            .map(|request| request.file_path.clone())
            .collect::<Vec<_>>();
        emit_ready_library_waveforms(&app, &state, &mut session, song_dir, &requested_paths)?;
    }

    Ok(snapshot)
}

/// Drop one or more library assets onto the timeline. The state layer creates
/// one persistent audio track per asset (named `track_name`) plus a clip, all
/// in a single song update — so a batch drop onto an already-populated song
/// costs one rebuild instead of one per asset.
#[tauri::command(async)]
pub fn create_audio_tracks_with_clips(
    app: AppHandle,
    requests: Vec<CreateAudioTrackWithClipRequest>,
    state: State<'_, DesktopState>,
) -> Result<TransportSnapshot, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    let snapshot = session
        .create_audio_tracks_with_clips(&requests, &state.audio)
        .map_err(|error| error.to_string())?;
    emit_template_drop_summary(&app, &mut session);

    if let Some(song_dir) = snapshot.song_dir.as_deref() {
        let requested_paths = requests
            .iter()
            .map(|request| request.file_path.clone())
            .collect::<Vec<_>>();
        emit_ready_library_waveforms(&app, &state, &mut session, song_dir, &requested_paths)?;
    }

    Ok(snapshot)
}

/// Open the native "import audio" dialog on the main thread, then hand the
/// picked files to a worker thread for the heavy decode/persist work, reporting
/// the result via the `library:import-complete` event. Running the import on
/// the main thread froze the macOS run loop and hung the window (same failure
/// mode the project load/save commands fixed). Returns `false` if the user
/// cancels the dialog. No event fires in that case, so the frontend resolves
/// to null without waiting (see `importLibraryAssetsFromDialog` in desktopApi.ts).
/// Open the native "import audio" dialog and return the picked file paths
/// WITHOUT importing them. The frontend uses this to create per-file pending
/// placeholders ("analyzing…") before kicking off the shared import pipeline via
/// `import_audio_files_from_paths`, so the library dialog gets the same live
/// feedback as drag-and-drop. Returns an empty vec if the user cancels.
#[tauri::command]
pub fn pick_library_files() -> Vec<String> {
    const AUDIO: &[&str] = &["wav", "mp3", "flac", "m4a", "aac", "ogg"];
    // Videos go to the video library (the frontend splits them off).
    let media: Vec<&str> = AUDIO
        .iter()
        .chain(libretracks_core::VIDEO_FILE_EXTENSIONS)
        .copied()
        .collect();
    FileDialog::new()
        .add_filter(&crate::infra::ui_text::ui_text("nativeDialogs.filterAudioAndVideo"), &media)
        .add_filter("Audio", AUDIO)
        .add_filter(&crate::infra::ui_text::ui_text("nativeDialogs.filterVideo"), libretracks_core::VIDEO_FILE_EXTENSIONS)
        .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.importToLibrary"))
        .pick_files()
        .unwrap_or_default()
        .into_iter()
        .map(|path| path.to_string_lossy().to_string())
        .collect()
}

/// What the Android picker hands the frontend: the display names it needs for
/// the placeholders, plus the id that claims the parked documents. Empty
/// `file_names` means the user cancelled.
#[cfg(any(target_os = "android", target_os = "ios"))]
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedAudioBatch {
    pub batch_id: String,
    pub file_names: Vec<String>,
}

/// Android: pick audio documents WITHOUT importing them.
///
/// First half of a two-step import. Returning the display names lets the
/// library show a placeholder per file while the copy runs — with the
/// single-command version the frontend learned the names only once everything
/// had finished, so the panel showed nothing at all until the end.
///
/// The documents stay in the backend (see `park_picked_audio`); only names and
/// a batch id cross to the frontend.
#[cfg(target_os = "android")]
#[tauri::command]
pub fn pick_library_audio_documents(app: AppHandle) -> PickedAudioBatch {
    let picked = pick_audio_documents_for_import(&app);
    if picked.is_empty() {
        return PickedAudioBatch::default();
    }
    let documents: Vec<_> = picked
        .into_iter()
        .map(crate::platform::mobile_files::PickedAudioDocument::new)
        .collect();
    let file_names = documents
        .iter()
        .map(|document| document.file_name().to_string())
        .collect();
    let batch_id = crate::platform::mobile_files::park_picked_audio(documents);
    PickedAudioBatch {
        batch_id,
        file_names,
    }
}

/// ¿Referenciar el original al importar, o copiarlo dentro de la sesión?
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn reference_imported_audio(app: &AppHandle) -> bool {
    use tauri::Manager;
    app.try_state::<crate::infra::settings::AppSettingsStore>()
        .and_then(|store| store.current().ok())
        .map(|settings| settings.reference_imported_audio)
        .unwrap_or(true)
}

/// Abre el selector que corresponde al modo de import.
///
/// **Referenciando**, el selector tiene que ser el nuestro: el de
/// `tauri-plugin-dialog` abre con `ACTION_GET_CONTENT`, cuyo permiso es
/// temporal, así que la sesión dejaría de sonar al reiniciar el proceso. Ver
/// `platform/android_persistable_pick`.
///
/// **Copiando**, sirve el de siempre: los bytes se traen en el acto y el
/// permiso no tiene que durar.
///
/// Si el nuestro falla por lo que sea, se cae al de siempre: mejor importar
/// copiando que no poder importar.
#[cfg(target_os = "android")]
fn pick_audio_documents_for_import(
    app: &AppHandle,
) -> Vec<tauri_plugin_fs::FilePath> {
    if reference_imported_audio(app) {
        match crate::platform::android_persistable_pick::pick_persistable_audio_documents() {
            Ok(uris) if !uris.is_empty() => {
                return uris
                    .into_iter()
                    // `FromStr` de FilePath entiende el `content://` y lo deja
                    // como Url; parsearlo a mano ataria este fichero al crate
                    // `url`, que aqui es una dependencia transitiva.
                    .filter_map(|uri| uri.parse::<tauri_plugin_fs::FilePath>().ok())
                    .collect();
            }
            Ok(_) => return Vec::new(), // canceló
            Err(error) => {
                crate::infra::error_log::write_error(&format!(
                    "selector persistible no disponible ({error}); importando por copia"
                ));
            }
        }
    }
    crate::platform::mobile_files::pick_files(app, &crate::infra::ui_text::ui_text("nativeDialogs.importAudioToLibrary"))
}

/// Android: import a batch parked by [`pick_library_audio_documents`].
///
/// Returns the result directly instead of emitting a completion event, so this
/// slots into the same `runAudioImportPipeline` the iOS route uses and the
/// per-file placeholders behave identically on both. Progress events still fire
/// as each document is copied.
#[cfg(target_os = "android")]
#[tauri::command(async)]
pub fn import_picked_library_audio(
    app: AppHandle,
    batch_id: String,
    state: State<'_, DesktopState>,
) -> Result<crate::models::LibraryImportResult, String> {
    let Some(documents) = crate::platform::mobile_files::claim_picked_audio(&batch_id) else {
        return Err("La seleccion de archivos ya no esta disponible. Vuelve a elegirlos.".into());
    };

    let (song_dir, current_song) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session
            .song_dir
            .clone()
            .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
        (song_dir, session.engine.song().cloned())
    };

    // Import POR REFERENCIA: ni un byte copiado.
    //
    // Se decide documento a documento, no para todo el lote, y con una sonda
    // real (`probe_referenceable`) en vez de con una suposición: un proveedor
    // virtualizado —Drive, «Recientes», «Descargas»— entrega una tubería, y el
    // motor lee bloques sueltos. Los que pasan la sonda se referencian; los que
    // no, caen al camino de copia de abajo junto con el resto. Un aparato donde
    // esto no funcione se comporta como hoy, no como una sesión rota.
    let mut referenced: Vec<crate::state::AudioFilePathImportPayload> = Vec::new();
    let mut to_copy: Vec<crate::platform::mobile_files::PickedAudioDocument> = Vec::new();
    if reference_imported_audio(&app) {
        for document in documents {
            match document.content_uri() {
                Some(uri)
                    if crate::platform::android_content_uri::probe_referenceable(&uri) =>
                {
                    referenced.push(crate::state::AudioFilePathImportPayload {
                        file_name: document.file_name().to_string(),
                        source_path: uri,
                    });
                }
                _ => to_copy.push(document),
            }
        }
    } else {
        to_copy = documents;
    }

    let mut outcome = if referenced.is_empty() {
        None
    } else {
        Some(
            crate::state::import_referenced_audio_uris_to_library(
                &song_dir,
                current_song.as_ref(),
                &referenced,
            )
            .map_err(|error| error.to_string())?,
        )
    };

    if to_copy.is_empty() {
        let outcome = outcome.expect("referenciados o copiados, uno de los dos");
        crate::state::emit_library_import_progress(&app, 100, "Importacion completada.".into());
        prepare_library_assets(&state, &song_dir, &outcome.assets);
        return Ok(outcome);
    }
    let documents = to_copy;

    // Copy each content:// document into a staging folder inside the session
    // (same filesystem as its audio/, so the move that follows is a rename),
    // then reuse the staged-import core, which owns naming and collisions.
    let staging_root = song_dir.join("cache").join("saf-import");
    let payloads = crate::platform::mobile_files::stage_picked_audio_documents(
        &app,
        &staging_root,
        &documents,
        |done, total| {
            let percent = if total == 0 {
                10
            } else {
                10 + ((done as u64 * 80) / total as u64) as u8
            };
            crate::state::emit_library_import_progress(
                &app,
                percent,
                format!("Copiando {done}/{total}..."),
            );
        },
    )?;

    let copied = crate::state::import_staged_audio_files_to_library(
        &song_dir,
        current_song.as_ref(),
        &payloads,
    )
    .map_err(|error| error.to_string())?;
    // Whatever the staged import did not move is ours to remove.
    let _ = std::fs::remove_dir_all(&staging_root);

    // Un lote puede repartirse entre los dos caminos (unos ficheros del
    // almacenamiento del aparato, otros de Drive). El frontend espera UN
    // resultado con todo.
    let outcome = match outcome.take() {
        Some(mut referenced_outcome) => {
            referenced_outcome.assets.extend(copied.assets);
            referenced_outcome.skipped.extend(copied.skipped);
            referenced_outcome
        }
        None => copied,
    };

    crate::state::emit_library_import_progress(&app, 100, "Importacion completada.".into());
    prepare_library_assets(&state, &song_dir, &outcome.assets);
    Ok(outcome)
}

/// iOS: documents picked by [`pick_library_audio_documents`], waiting for
/// [`import_picked_library_audio`] to claim them by batch id.
#[cfg(target_os = "ios")]
static IOS_PICKED_AUDIO: std::sync::Mutex<Vec<(String, IosPickedAudio)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(target_os = "ios")]
struct IosPickedAudio {
    documents: Vec<libretracks_ios_folder_picker::PickedDocument>,
    referenced: bool,
}

/// iOS: the Files picker, in the same two steps as Android (names first, so
/// the library shows placeholders while the import runs).
///
/// Referencing (the setting, on by default) the originals stay where they
/// are and a security-scoped bookmark keeps them readable across launches,
/// as on Android and the desktop. Otherwise the system's copies are moved
/// into the session. This replaced the WebView chooser, which read every file
/// through the WebView in base64 slices and always copied.
#[cfg(target_os = "ios")]
#[tauri::command]
pub async fn pick_library_audio_documents(app: AppHandle) -> Result<PickedAudioBatch, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_BATCH: AtomicU64 = AtomicU64::new(1);

    let referenced = reference_imported_audio(&app);
    let documents = libretracks_ios_folder_picker::pick_documents(app, "audio", referenced, true).await?;
    if documents.is_empty() {
        return Ok(PickedAudioBatch::default());
    }
    let file_names = documents.iter().map(|document| document.name.clone()).collect();
    let batch_id = format!("ios-{}", NEXT_BATCH.fetch_add(1, Ordering::Relaxed));
    IOS_PICKED_AUDIO
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?
        .push((
            batch_id.clone(),
            IosPickedAudio {
                documents,
                referenced,
            },
        ));
    Ok(PickedAudioBatch {
        batch_id,
        file_names,
    })
}

/// A file picked by [`pick_files_for_import`]: its name and a private copy.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PickedImportFile {
    pub name: String,
    pub path: String,
}

/// iOS: pick files from the Files app for the pads, the drum sounds, the cues
/// and missing audio. The WebView chooser also offered the photo library and
/// the camera there (App Review, 1.20.0).
///
/// The copies stay in `import-staging` until the next pick clears them.
/// `audio_only` is for Android: the Files app shows no photo library to hide.
#[cfg(target_os = "ios")]
#[tauri::command]
pub async fn pick_files_for_import(
    app: AppHandle,
    multiple: bool,
    audio_only: bool,
) -> Result<Vec<PickedImportFile>, String> {
    let _ = audio_only;
    let documents =
        libretracks_ios_folder_picker::pick_documents(app.clone(), "audio", false, multiple).await?;
    if documents.is_empty() {
        return Ok(Vec::new());
    }
    let staging_root = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?
        .join("import-staging");
    tauri::async_runtime::spawn_blocking(move || {
        let _ = std::fs::remove_dir_all(&staging_root);
        documents
            .into_iter()
            .enumerate()
            .map(|(index, document)| {
                // One folder each: two picked files may share a name.
                let dir = staging_root.join(index.to_string());
                std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
                let source = std::path::PathBuf::from(&document.path);
                let target = dir.join(source.file_name().unwrap_or_default());
                if std::fs::rename(&source, &target).is_err() {
                    std::fs::copy(&source, &target).map_err(|error| error.to_string())?;
                    let _ = std::fs::remove_file(&source);
                }
                Ok(PickedImportFile {
                    name: document.name,
                    path: target.to_string_lossy().into_owned(),
                })
            })
            .collect()
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Android: the same over the system's document picker. It copies straight from
/// the descriptor; the WebView chooser it replaced sent every file through the
/// string bridge in base64 slices.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn pick_files_for_import(
    app: AppHandle,
    multiple: bool,
    audio_only: bool,
) -> Result<Vec<PickedImportFile>, String> {
    use crate::platform::mobile_files;

    // Blocks until the user picks, then copies: never on an async worker.
    tauri::async_runtime::spawn_blocking(move || {
        let picked = mobile_files::pick_import_files(&app, multiple, audio_only);
        if picked.is_empty() {
            return Ok(Vec::new());
        }
        let documents: Vec<_> = picked
            .into_iter()
            .map(mobile_files::PickedAudioDocument::new)
            .collect();
        let staging_root = app
            .path()
            .app_cache_dir()
            .map_err(|error| error.to_string())?
            .join("import-staging");
        let _ = std::fs::remove_dir_all(&staging_root);
        let staged = mobile_files::stage_picked_audio_documents(
            &app,
            &staging_root,
            &documents,
            |_, _| {},
        )
        .map_err(|error| {
            crate::infra::error_log::log_command_err("pick_files_for_import", error)
        })?;
        Ok(staged
            .into_iter()
            .map(|file| PickedImportFile {
                name: file.file_name,
                path: file.source_path,
            })
            .collect())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// The desktop uses its own dialogs.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
#[tauri::command]
pub async fn pick_files_for_import(
    multiple: bool,
    audio_only: bool,
) -> Result<Vec<PickedImportFile>, String> {
    let _ = (multiple, audio_only);
    Err("pick_files_for_import is only available on mobile".into())
}

/// iOS: import a batch parked by [`pick_library_audio_documents`].
#[cfg(target_os = "ios")]
#[tauri::command(async)]
pub fn import_picked_library_audio(
    app: AppHandle,
    batch_id: String,
    state: State<'_, DesktopState>,
) -> Result<crate::models::LibraryImportResult, String> {
    let picked = {
        let mut parked = IOS_PICKED_AUDIO
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        parked
            .iter()
            .position(|(id, _)| *id == batch_id)
            .map(|index| parked.remove(index).1)
    };
    let Some(picked) = picked else {
        return Err("La seleccion de archivos ya no esta disponible. Vuelve a elegirlos.".into());
    };

    let (song_dir, current_song) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session
            .song_dir
            .clone()
            .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
        (song_dir, session.engine.song().cloned())
    };

    let payloads: Vec<crate::state::AudioFilePathImportPayload> = picked
        .documents
        .iter()
        .map(|document| crate::state::AudioFilePathImportPayload {
            file_name: document.name.clone(),
            source_path: document.path.clone(),
        })
        .collect();
    let outcome = if picked.referenced {
        // Por referencia: ni un byte copiado, como en escritorio.
        crate::state::import_audio_files_from_paths_to_library(
            &song_dir,
            current_song.as_ref(),
            &payloads,
        )
    } else {
        // The system's copies under tmp: moved into audio/.
        crate::state::import_staged_audio_files_to_library(
            &song_dir,
            current_song.as_ref(),
            &payloads,
        )
    }
    .map_err(|error| error.to_string())?;

    crate::state::emit_library_import_progress(&app, 100, "Importacion completada.".into());
    prepare_library_assets(&state, &song_dir, &outcome.assets);
    Ok(outcome)
}

#[tauri::command]
pub fn start_import_library_assets_from_dialog(app: AppHandle) -> Result<bool, String> {
    // Android: the SAF picker returns content:// documents, which the copy
    // below streams straight from their descriptors. The frontend used to route
    // this through the WebView chooser, reading each file in 2 MB base64 slices
    // over IPC — measured at ~7 MB/s on a low-end phone whose disk does 119
    // MB/s, which is what made "Leyendo archivo…" last minutes.
    #[cfg(target_os = "android")]
    let files: Vec<crate::platform::mobile_files::PickedAudioDocument> = {
        let picked = crate::platform::mobile_files::pick_files(&app, &crate::infra::ui_text::ui_text("nativeDialogs.importAudioToLibrary"));
        if picked.is_empty() {
            return Ok(false);
        }
        picked
            .into_iter()
            .map(crate::platform::mobile_files::PickedAudioDocument::new)
            .collect()
    };

    #[cfg(not(target_os = "android"))]
    let files = {
        let picked = FileDialog::new()
            .add_filter("Audio", &["wav", "mp3", "flac", "m4a", "aac", "ogg"])
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.importAudioToLibrary"))
            .pick_files();

        let Some(picked) = picked else {
            return Ok(false);
        };
        picked
    };

    let worker_app = app.clone();
    let file_count = files.len();
    thread::spawn(move || {
        let state = worker_app.state::<DesktopState>();
        // Mirror the drag-import flow: hold the session lock only BRIEFLY to
        // clone (song_dir, current_song), then do the heavy copy+probe OUTSIDE
        // the lock. Holding the lock across the whole import froze the UI.
        let result = (|| -> Result<(Vec<LibraryAssetSummary>, Vec<SkippedImport>), String> {
            let (song_dir, current_song) = {
                let session = state
                    .session
                    .lock()
                    .map_err(|_| DesktopError::StatePoisoned.to_string())?;
                let song_dir = session
                    .song_dir
                    .clone()
                    .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
                (song_dir, session.engine.song().cloned())
            };

            crate::state::emit_library_import_progress(
                &worker_app,
                10,
                format!("Preparando {file_count} archivo(s) para importar..."),
            );

            // Funnel into the SAME path-based core the drag flow uses
            // (register original paths + probe metadata, no lock).
            #[cfg(not(target_os = "android"))]
            let payloads: Vec<AudioFilePathImportPayload> = files
                .iter()
                .map(|path| AudioFilePathImportPayload {
                    file_name: path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("audio")
                        .to_string(),
                    source_path: path.to_string_lossy().to_string(),
                })
                .collect();

            #[cfg(not(target_os = "android"))]
            let outcome = crate::state::import_audio_files_from_paths_to_library(
                &song_dir,
                current_song.as_ref(),
                &payloads,
            )
            .map_err(|error| error.to_string())?;

            // Android cannot register the ORIGINAL path: a content:// URI is
            // not one, and the engine streams sources off disk by path. Copy
            // each document into a staging folder inside the session (same
            // filesystem as its audio/, so the move that follows is a rename),
            // then reuse the staged-import core, which owns the naming,
            // collision and metadata rules.
            #[cfg(target_os = "android")]
            let outcome = {
                let staging_root = song_dir.join("cache").join("saf-import");
                let payloads = crate::platform::mobile_files::stage_picked_audio_documents(
                    &worker_app,
                    &staging_root,
                    &files,
                    |done, total| {
                        // 10..90%: the copy is the whole cost here; the staged
                        // import that follows only renames and probes.
                        let percent = if total == 0 {
                            10
                        } else {
                            10 + ((done as u64 * 80) / total as u64) as u8
                        };
                        crate::state::emit_library_import_progress(
                            &worker_app,
                            percent,
                            format!("Copiando {done}/{total}..."),
                        );
                    },
                )?;
                let outcome = crate::state::import_staged_audio_files_to_library(
                    &song_dir,
                    current_song.as_ref(),
                    &payloads,
                )
                .map_err(|error| error.to_string())?;
                // Whatever the staged import did not move is ours to remove.
                let _ = std::fs::remove_dir_all(&staging_root);
                outcome
            };

            crate::state::emit_library_import_progress(
                &worker_app,
                100,
                "Importacion completada.".into(),
            );

            // Emit the FULL list (the frontend currently replaces its asset list
            // wholesale from this event).
            let assets = crate::state::list_library_assets(&song_dir, current_song.as_ref())
                .map_err(|error| error.to_string())?;
            Ok((assets, outcome.skipped))
        })();

        match result {
            Ok((assets, skipped)) => {
                if !skipped.is_empty() {
                    crate::infra::error_log::write_error(&format!(
                        "library import skipped {} file(s): {}",
                        skipped.len(),
                        skipped
                            .iter()
                            .map(|entry| format!("{} ({})", entry.file_name, entry.reason))
                            .collect::<Vec<_>>()
                            .join("; ")
                    ));
                }
                emit_library_import_complete_event(
                    &worker_app,
                    LibraryImportCompleteEventPayload {
                        assets: Some(assets),
                        skipped,
                        error: None,
                    },
                );
            }
            Err(error) => {
                crate::infra::error_log::write_error(&format!("library import failed: {error}"));
                emit_library_import_complete_event(
                    &worker_app,
                    LibraryImportCompleteEventPayload {
                        assets: None,
                        skipped: Vec::new(),
                        error: Some(error),
                    },
                );
            }
        }
    });

    Ok(true)
}

#[tauri::command]
pub async fn import_audio_files_from_bytes(
    files: Vec<AudioFileImportPayload>,
    state: State<'_, DesktopState>,
) -> Result<LibraryImportResult, String> {
    let (song_dir, current_song) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session
            .song_dir
            .clone()
            .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
        let current_song = session.engine.song().cloned();
        (song_dir, current_song)
    };

    let song_dir_for_prepare = song_dir.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        crate::state::import_audio_files_from_bytes_to_library(
            &song_dir,
            current_song.as_ref(),
            &files,
        )
    })
    .await
    .map_err(|error| crate::infra::error_log::log_command_err("import_audio_files_from_bytes", error))?
    .map_err(|error| crate::infra::error_log::log_command_err("import_audio_files_from_bytes", error))?;

    // Start decoding the imported library files now (see the paths variant).
    prepare_library_assets(&state, &song_dir_for_prepare, &outcome.assets);
    Ok(outcome)
}

/// Kick off background decode→cache (+ same-pass waveform peaks) for freshly
/// imported library assets, so they're ready before they hit the timeline.
fn prepare_library_assets(
    state: &DesktopState,
    song_dir: &std::path::Path,
    assets: &[crate::models::view::LibraryAssetSummary],
) {
    let paths: Vec<std::path::PathBuf> = assets
        .iter()
        .map(|a| crate::state::resolve_audio_file_path(song_dir, &a.file_path))
        .collect();
    align_engine_rate_for_imported_audio(state, &paths);
    let resolved: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().to_string())
        .collect();
    let _ = state.audio.prepare_sources(&resolved);
}

/// Match the engine to the audio about to be prepared, while doing so is free.
///
/// A source is converted to the ENGINE's rate as it is prepared, and the
/// converted copy is written to disk. On the phone this work came from, the
/// device opened at 48 kHz and the user's multitracks were 44.1 kHz, so every
/// imported stem produced a 77 MB PCM copy — a gigabyte of writes for a
/// thirteen-track song that needed none. Aligning first makes the conversion
/// unnecessary; `plan_sample_rate` only switches when switching converts less.
///
/// Deliberately limited to sessions with nothing on the timeline. The timeline
/// is baked to frames at the engine rate, so changing that rate under placed
/// clips desynchronises the metronome and the guide voice — the failure mode
/// recorded for the device-rate switch. That guard still covers the case this
/// exists for: on mobile, audio is imported into the library BEFORE any clip is
/// created. An import into a populated session keeps the current rate and pays
/// the conversion, exactly as before.
fn align_engine_rate_for_imported_audio(state: &DesktopState, paths: &[std::path::PathBuf]) {
    use libretracks_project::{plan_sample_rate, profile_sample_rates, SampleRatePlan};

    if paths.is_empty() {
        return;
    }

    // try_lock, never lock: this runs on an import worker and aligning is an
    // optimisation. Blocking here to save a conversion would trade the freeze
    // we are trying to remove for a different one.
    let Ok(session) = state.session.try_lock() else {
        return;
    };
    let has_timeline_content = session
        .engine
        .song()
        .map(|song| {
            !song.clips.is_empty() || !song.midi_clips.is_empty() || !song.video_clips.is_empty()
        })
        .unwrap_or(true);
    drop(session);
    if has_timeline_content {
        return;
    }

    let (engine_rate, supported) = state.audio.current_sample_rate_capabilities();
    if engine_rate == 0 {
        return;
    }
    let user_pinned_rate = state
        .audio
        .current_settings()
        .ok()
        .and_then(|settings| settings.output_sample_rate);

    let profile = profile_sample_rates(paths);
    if let SampleRatePlan::SwitchDevice { target_rate, .. } =
        plan_sample_rate(&profile, engine_rate, &supported, user_pinned_rate)
    {
        if let Err(error) = state.audio.set_output_sample_rate(target_rate) {
            // The driver refused; we simply convert, as before.
            crate::infra::error_log::write_error(&format!(
                "could not switch to {target_rate} Hz for imported audio: {error}"
            ));
        }
    }
}

#[tauri::command]
pub async fn import_audio_files_from_paths(
    files: Vec<AudioFilePathImportPayload>,
    state: State<'_, DesktopState>,
) -> Result<LibraryImportResult, String> {
    let (song_dir, current_song) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session
            .song_dir
            .clone()
            .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
        let current_song = session.engine.song().cloned();
        (song_dir, current_song)
    };

    let song_dir_for_prepare = song_dir.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        import_paths_or_tree_uris(&song_dir, current_song.as_ref(), &files)
    })
    .await
    .map_err(|error| crate::infra::error_log::log_command_err("import_audio_files_from_paths", error))?
    .map_err(|error| crate::infra::error_log::log_command_err("import_audio_files_from_paths", error))?;

    // Ableton-style: start decoding the imported files to cache + waveform peaks
    // NOW, while they sit in the library — so by the time they're dragged to the
    // timeline the audio + waveform are already prepared (no re-decode, no wait).
    prepare_library_assets(&state, &song_dir_for_prepare, &outcome.assets);

    Ok(outcome)
}

/// Import by path. Android: the folder library hands over `content://` URIs of
/// documents inside a picked SAF tree (there are no paths there); those go to
/// the by-reference URI importer Android already uses, which reads them through
/// the tree's persistable permission. Real paths take the usual road.
///
/// A URI is referenced only if it passes `probe_referenceable`, like the file
/// picker's import: on some phones `/proc/self/fd/N` cannot be reopened
/// ("Permission denied (os error 13)") and referencing it failed the whole
/// folder. Those are copied into the session from the descriptor instead.
fn import_paths_or_tree_uris(
    song_dir: &std::path::Path,
    song: Option<&libretracks_core::Song>,
    files: &[AudioFilePathImportPayload],
) -> Result<crate::models::LibraryImportResult, DesktopError> {
    #[cfg(target_os = "android")]
    {
        let (uris, paths): (Vec<_>, Vec<_>) = files
            .iter()
            .cloned()
            .partition(|file| file.source_path.starts_with("content://"));
        if !uris.is_empty() {
            let (referenced, to_copy): (Vec<_>, Vec<_>) =
                uris.into_iter().partition(|file| {
                    crate::platform::android_content_uri::probe_referenceable(&file.source_path)
                });
            let mut parts = Vec::new();
            if !referenced.is_empty() {
                parts.push(crate::state::import_referenced_audio_uris_to_library(
                    song_dir,
                    song,
                    &referenced,
                ));
            }
            if !to_copy.is_empty() {
                parts.push(import_tree_uris_by_copy(song_dir, song, &to_copy));
            }
            if !paths.is_empty() {
                parts.push(crate::state::import_audio_files_from_paths_to_library(
                    song_dir, song, &paths,
                ));
            }
            return merge_import_parts(parts);
        }
    }
    crate::state::import_audio_files_from_paths_to_library(song_dir, song, files)
}

/// Copy `content://` documents into the session through their open descriptor
/// (no reopening by path), then hand them to the staged importer, which moves
/// them into `audio/` and owns naming and collisions.
#[cfg(target_os = "android")]
fn import_tree_uris_by_copy(
    song_dir: &std::path::Path,
    song: Option<&libretracks_core::Song>,
    files: &[AudioFilePathImportPayload],
) -> Result<crate::models::LibraryImportResult, DesktopError> {
    let staging_root = song_dir.join("cache").join("saf-import");
    let mut staged = Vec::with_capacity(files.len());
    let mut skipped = Vec::new();
    // Skipped entries name what the caller asked for, not the staging copy.
    let mut original_of = std::collections::HashMap::new();
    for (index, file) in files.iter().enumerate() {
        let staged_dir = staging_root.join(format!("tree-{index}"));
        let staged_path = staged_dir.join(&file.file_name);
        let copied = std::fs::create_dir_all(&staged_dir).and_then(|()| {
            crate::platform::android_content_uri::copy_content_to(&file.source_path, &staged_path)
        });
        match copied {
            Ok(_) => {
                let copy = staged_path.to_string_lossy().into_owned();
                original_of.insert(copy.clone(), file.source_path.clone());
                staged.push(AudioFilePathImportPayload {
                    file_name: file.file_name.clone(),
                    source_path: copy,
                });
            }
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staged_dir);
                skipped.push(crate::models::SkippedImport {
                    file_name: file.file_name.clone(),
                    source_path: file.source_path.clone(),
                    reason: error.to_string(),
                });
            }
        }
    }
    let outcome = if staged.is_empty() {
        Ok(crate::models::LibraryImportResult {
            assets: Vec::new(),
            skipped: Vec::new(),
        })
    } else {
        crate::state::import_staged_audio_files_to_library(song_dir, song, &staged)
    };
    let _ = std::fs::remove_dir_all(&staging_root);
    outcome.map(|mut outcome| {
        for entry in &mut outcome.skipped {
            if let Some(original) = original_of.get(&entry.source_path) {
                entry.source_path = original.clone();
            }
        }
        outcome.skipped.extend(skipped);
        outcome
    })
}

/// One import made of several roads: what each brought in, together. Fails
/// only when nothing at all came in (the first error then says why), like a
/// single import that read nothing.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn merge_import_parts(
    parts: Vec<Result<crate::models::LibraryImportResult, DesktopError>>,
) -> Result<crate::models::LibraryImportResult, DesktopError> {
    let mut merged = crate::models::LibraryImportResult {
        assets: Vec::new(),
        skipped: Vec::new(),
    };
    let mut first_error = None;
    for part in parts {
        match part {
            Ok(outcome) => {
                merged.assets.extend(outcome.assets);
                merged.skipped.extend(outcome.skipped);
            }
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    if merged.assets.is_empty() {
        if let Some(error) = first_error {
            return Err(error);
        }
        if let Some(first) = merged.skipped.first() {
            return Err(DesktopError::AudioCommand(first.reason.clone()));
        }
    }
    Ok(merged)
}

/// Mobile: consume files staged by [`pick_files_for_import`]. They are
/// MOVED into the session's audio/ folder and registered by relative path
/// (bytes-import semantics), because the staged temp files are ephemeral and
/// registering their absolute path (the desktop paths-import behaviour)
/// produced phantom "missing file" warnings once the staging area was
/// cleaned by the next import batch.
#[tauri::command]
pub async fn import_staged_audio_files(
    files: Vec<AudioFilePathImportPayload>,
    state: State<'_, DesktopState>,
) -> Result<LibraryImportResult, String> {
    let (song_dir, current_song) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session
            .song_dir
            .clone()
            .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
        let current_song = session.engine.song().cloned();
        (song_dir, current_song)
    };

    let song_dir_for_prepare = song_dir.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        crate::state::import_staged_audio_files_to_library(
            &song_dir,
            current_song.as_ref(),
            &files,
        )
    })
    .await
    .map_err(|error| crate::infra::error_log::log_command_err("import_staged_audio_files", error))?
    .map_err(|error| crate::infra::error_log::log_command_err("import_staged_audio_files", error))?;

    prepare_library_assets(&state, &song_dir_for_prepare, &outcome.assets);

    Ok(outcome)
}

#[tauri::command]
pub async fn export_region_as_package(
    app: AppHandle,
    region_id: String,
    include_audio: bool,
    include_video: Option<bool>,
    suggested_name: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<bool, String> {
    let (song_dir, song, region_name) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session
            .song_dir
            .clone()
            .ok_or_else(|| "No song loaded".to_string())?;
        let song = session
            .song_for_disk()
            .ok_or_else(|| "No song loaded".to_string())?;
        let region_name = song
            .regions
            .iter()
            .find(|region| region.id == region_id)
            .map(|region| region.name.clone())
            .ok_or_else(|| "Region not found".to_string())?;
        (song_dir, song, region_name)
    };

    let Some(target) = pick_export_target_async(
        &app,
        &crate::infra::ui_text::ui_text("nativeDialogs.exportSong"),
        "LibreTracks Package",
        &["ltpkg"],
        &suggested_name
            .unwrap_or_else(|| format!("{}.ltpkg", crate::state::slugify(&region_name))),
    )
    .await?
    else {
        return Ok(false);
    };

    let cache_root = crate::state::decoding_cache_root();
    let rhythm_user_dir = crate::rhythm::user_dir(&app);
    let write_path = target.write_path().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        crate::rhythm::export_with_rhythm_samples(rhythm_user_dir.clone(), &song, &write_path, |song| libretracks_project::export_region_as_package_with_progress(
            &cache_root,
            &song_dir,
            song,
            &region_id,
            &write_path,
            session_audio_mode(include_audio, None),
            include_video.unwrap_or(false),
            |done, total| emit_song_export_progress(&app, done, total, include_audio),
        ))
        .map_err(|error| error.to_string())?;
        // On iOS this is where the "Save to…" sheet opens.
        crate::state::emit_session_export_progress(
            &app,
            99,
            if cfg!(target_os = "ios") {
                "Elige dónde guardar la canción...".into()
            } else {
                "Guardando paquete...".into()
            },
            false,
            None,
        );
        target.finish(&app)
    })
    .await
    .map_err(|error| error.to_string())??;

    Ok(true)
}

/// Export a region (song) as a `.ltpkg` to an explicit path, bypassing the
/// native save dialog. Mirrors `export_region_as_package` but writes straight
/// to `write_path` — used by the E2E automation seam, which cannot pilot the
/// dialog. Not wired into any production UI.
#[tauri::command]
pub async fn export_region_as_package_at(
    app: AppHandle,
    region_id: String,
    write_path: String,
    include_audio: bool,
    include_video: Option<bool>,
    state: State<'_, DesktopState>,
) -> Result<bool, String> {
    let (song_dir, song) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session
            .song_dir
            .clone()
            .ok_or_else(|| "No song loaded".to_string())?;
        let song = session
            .song_for_disk()
            .ok_or_else(|| "No song loaded".to_string())?;
        (song_dir, song)
    };

    let cache_root = crate::state::decoding_cache_root();
    let rhythm_user_dir = crate::rhythm::user_dir(&app);
    let write_path = std::path::PathBuf::from(write_path);
    tauri::async_runtime::spawn_blocking(move || {
        crate::rhythm::export_with_rhythm_samples(rhythm_user_dir.clone(), &song, &write_path, |song| libretracks_project::export_region_as_package_with_progress(
            &cache_root,
            &song_dir,
            song,
            &region_id,
            &write_path,
            session_audio_mode(include_audio, None),
            include_video.unwrap_or(false),
            |done, total| emit_song_export_progress(&app, done, total, include_audio),
        ))
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())??;

    Ok(true)
}

/// Song (`.ltpkg`) export progress, on the same event and 5–98% band as the
/// `.ltset` export so the UI shows it in the same indicator. Never sends the
/// terminal `done` event: the song export commands return when finished, and
/// the frontend clears the indicator then.
fn emit_song_export_progress(app: &AppHandle, done: usize, total: usize, include_audio: bool) {
    if total == 0 {
        return;
    }
    let percent = 5 + ((done as f64 / total as f64) * 93.0) as u8;
    let message = if include_audio {
        format!("Empaquetando audio... {done}/{total}")
    } else {
        format!("Empaquetando canción... {done}/{total}")
    };
    crate::state::emit_session_export_progress(app, percent.min(98), message, false, None);
}

#[tauri::command(async)]
pub fn import_song_package(
    app: AppHandle,
    package_path: String,
    insert_at_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<SongPackageImportResponse, String> {
    let track_mode = crate::state::song_import_track_mode(&app);
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .import_song_package(&package_path, insert_at_seconds, &state.audio, track_mode)
        .map_err(|error| crate::infra::error_log::log_command_err("import_song_package", error))
}

/// Export the ENTIRE session as a single portable `.ltset` archive (every
/// region, the library, automation, waveforms, and — in full mode — the audio
/// used by clips). The "create at home, play live elsewhere" flow.
///
/// Runs on a worker thread and streams progress to the UI via the
/// `session:export-progress` event (a large full export of a big set can take a
/// while), ending with a terminal `done` event (with `error` on failure).
/// Returns `false` if the user cancels the save dialog.
#[cfg(not(target_os = "ios"))]
#[tauri::command]
pub fn export_session_package(
    app: AppHandle,
    include_audio: bool,
    prepared: Option<bool>,
    include_video: Option<bool>,
    suggested_name: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<bool, String> {
    let (song_dir, song, sidecars) = prepare_session_export(&state)?;
    let Some(target) = pick_export_target(
        &app,
        &crate::infra::ui_text::ui_text("nativeDialogs.exportSession"),
        "LibreTracks Set",
        &["ltset"],
        &suggested_name.unwrap_or_else(|| {
            format!("{}.ltset", default_session_package_name(&song_dir, &song.title))
        }),
    )?
    else {
        return Ok(false);
    };
    spawn_session_export(app, target, song_dir, song, sidecars, include_audio, prepared, include_video);
    Ok(true)
}

/// iOS gets its own `async` command because its destination picker is shown
/// from the export worker once the file exists (see [`pick_export_target_async`]).
/// The export itself is the same worker as everywhere else.
#[cfg(target_os = "ios")]
#[tauri::command]
pub async fn export_session_package(
    app: AppHandle,
    include_audio: bool,
    prepared: Option<bool>,
    include_video: Option<bool>,
    suggested_name: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<bool, String> {
    let (song_dir, song, sidecars) = prepare_session_export(&state)?;
    let Some(target) = pick_export_target_async(
        &app,
        &crate::infra::ui_text::ui_text("nativeDialogs.exportSession"),
        "LibreTracks Set",
        &["ltset"],
        &suggested_name.unwrap_or_else(|| {
            format!("{}.ltset", default_session_package_name(&song_dir, &song.title))
        }),
    )
    .await?
    else {
        return Ok(false);
    };
    spawn_session_export(app, target, song_dir, song, sidecars, include_audio, prepared, include_video);
    Ok(true)
}

fn prepare_session_export(
    state: &DesktopState,
) -> Result<
    (
        std::path::PathBuf,
        libretracks_core::Song,
        Vec<libretracks_project::SidecarFile>,
    ),
    String,
> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    session
        .prepare_session_package_export()
        .map_err(|error| error.to_string())
}

/// The export worker behind both `export_session_package` variants: writes the
/// `.ltset` off-thread and reports through `session:export-progress`, ending
/// with the terminal `done` event the frontend waits for.
#[allow(clippy::too_many_arguments)]
fn spawn_session_export(
    app: AppHandle,
    target: ExportTarget,
    song_dir: std::path::PathBuf,
    song: libretracks_core::Song,
    sidecars: Vec<libretracks_project::SidecarFile>,
    include_audio: bool,
    prepared: Option<bool>,
    include_video: Option<bool>,
) {
    let path = target.write_path().to_path_buf();

    let cache_root = crate::state::decoding_cache_root();
    let worker_app = app.clone();
    let audio_mode = session_audio_mode(include_audio, prepared);
    thread::spawn(move || {
        crate::state::emit_session_export_progress(
            &worker_app,
            2,
            "Preparando exportacion...".into(),
            false,
            None,
        );
        let result = crate::rhythm::export_with_rhythm_samples(crate::rhythm::user_dir(&worker_app), &song, &path, |song| libretracks_project::export_session_as_package_with_options(
            &cache_root,
            &song_dir,
            song,
            &sidecars,
            &path,
            audio_mode,
            include_video.unwrap_or(false),
            |done, total| {
                if total > 0 {
                    // Per-source work is the bulk of the export (audio + waveform
                    // in a full package, waveform only in a light one); map it to
                    // a 5–98% band, leaving room for the final zip flush. Both
                    // modes report here — a light export of a big set can still
                    // take a while resolving/bundling every waveform.
                    let percent = 5 + ((done as f64 / total as f64) * 93.0) as u8;
                    let message = if include_audio {
                        format!("Empaquetando audio... {done}/{total}")
                    } else {
                        format!("Empaquetando sesion... {done}/{total}")
                    };
                    crate::state::emit_session_export_progress(
                        &worker_app,
                        percent.min(98),
                        message,
                        false,
                        None,
                    );
                }
            },
        ));

        // Android: the export landed in a private temp; hand it to the SAF
        // destination the user picked (desktop finish() is a no-op).
        let result = result
            .map_err(|error| error.to_string())
            .and_then(|_| target.finish(&worker_app));

        match result {
            Ok(_) => crate::state::emit_session_export_progress(
                &worker_app,
                100,
                "Sesion exportada.".into(),
                true,
                None,
            ),
            Err(error) => {
                let message = error.to_string();
                crate::infra::error_log::write_error(&format!("session export failed: {message}"));
                crate::state::emit_session_export_progress(
                    &worker_app,
                    100,
                    "La exportacion fallo.".into(),
                    true,
                    Some(message),
                );
            }
        }
    });
}

/// Export the whole session as a `.ltset` to an explicit path, bypassing the
/// native save dialog and the progress-event choreography. Mirrors
/// Default file name for an exported `.ltset`.
///
/// The project FOLDER, not `song.title`. The title is an internal field that a
/// session created from a template or a package often never gets renamed from,
/// so a project the user knows as "WhatAGod-Reckless" would offer to save
/// itself as "nueva-cancion.ltset". The folder name is what they see and picked.
/// Falls back to the title, then to a generic name, when there is no usable
/// folder name.
fn default_session_package_name(song_dir: &std::path::Path, title: &str) -> String {
    song_dir
        .file_name()
        .and_then(|name| name.to_str())
        .map(crate::state::slugify)
        .filter(|slug| !slug.is_empty())
        .or_else(|| Some(crate::state::slugify(title)).filter(|slug| !slug.is_empty()))
        .unwrap_or_else(|| "sesion".to_string())
}

/// Resolve the export mode from what the frontend sent.
///
/// `prepared` is optional so every existing caller (and any saved automation)
/// keeps working untouched: absent or false means the old two-mode behaviour.
fn session_audio_mode(
    include_audio: bool,
    prepared: Option<bool>,
) -> libretracks_project::SessionPackageAudio {
    use libretracks_project::SessionPackageAudio;
    match (include_audio, prepared.unwrap_or(false)) {
        (true, true) => SessionPackageAudio::Prepared,
        (true, false) => SessionPackageAudio::Original,
        (false, _) => SessionPackageAudio::Referenced,
    }
}

/// `export_session_package` but writes straight to `write_path` — used by the
/// E2E automation seam, which cannot pilot the dialog, and the AI assistant.
/// `quiet` sends no progress: the window takes the terminal event as the end
/// of its OWN export, and would upload a file it is still writing.
#[tauri::command]
pub async fn export_session_package_at(
    app: AppHandle,
    write_path: String,
    include_audio: bool,
    prepared: Option<bool>,
    include_video: Option<bool>,
    quiet: Option<bool>,
    state: State<'_, DesktopState>,
) -> Result<bool, String> {
    let (song_dir, song, sidecars) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        session
            .prepare_session_package_export()
            .map_err(|error| error.to_string())?
    };

    let cache_root = crate::state::decoding_cache_root();
    let path = std::path::PathBuf::from(write_path);
    let audio_mode = session_audio_mode(include_audio, prepared);

    // Emits the SAME progress events as the dialog-driven export.
    //
    // It used to swallow them (`|_done, _total| {}`), which was harmless while
    // only the E2E seam called it — and then the cloud export started using it
    // and the UI hung: the shared frontend handler waits for the terminal
    // `done` event before it uploads, so a command that never sends one leaves
    // a finished 120 MB package on disk and two indicators frozen at 0%.
    // Anything that exports must report the same way, whoever called it.
    let quiet = quiet.unwrap_or(false);
    let report = move |app: &AppHandle, percent: u8, message: String, done: bool, error: Option<String>| {
        if !quiet {
            crate::state::emit_session_export_progress(app, percent, message, done, error);
        }
    };
    let worker_app = app.clone();
    report(
        &app,
        2,
        "Preparando exportacion...".into(),
        false,
        None,
    );

    let result = tauri::async_runtime::spawn_blocking(move || {
        crate::rhythm::export_with_rhythm_samples(crate::rhythm::user_dir(&worker_app), &song, &path, |song| libretracks_project::export_session_as_package_with_options(
            &cache_root,
            &song_dir,
            song,
            &sidecars,
            &path,
            audio_mode,
            include_video.unwrap_or(false),
            |done, total| {
                if total > 0 {
                    let percent = 5 + ((done as f64 / total as f64) * 93.0) as u8;
                    let message = if include_audio {
                        format!("Empaquetando audio... {done}/{total}")
                    } else {
                        format!("Empaquetando sesion... {done}/{total}")
                    };
                    report(
                        &worker_app,
                        percent.min(98),
                        message,
                        false,
                        None,
                    );
                }
            },
        ))
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?;

    match result {
        Ok(_) => {
            report(
                &app,
                100,
                "Sesion exportada.".into(),
                true,
                None,
            );
            Ok(true)
        }
        Err(message) => {
            crate::infra::error_log::write_error(&format!("session export failed: {message}"));
            report(
                &app,
                100,
                "La exportacion fallo.".into(),
                true,
                Some(message.clone()),
            );
            Err(message)
        }
    }
}

/// Import a `.ltset` as a new session under an explicit target folder,
/// bypassing both native dialogs. Mirrors the desktop branch of
/// `start_import_session_package_from_dialog`: it runs the same
/// off-lock extract + locked open on a worker thread and ends with the same
/// `project:load-complete` event, so the frontend load flow runs identically.
/// Used by the E2E automation seam. Not wired into any UI.
#[tauri::command(async)]
pub fn import_session_package_at(
    app: AppHandle,
    package_path: String,
    target_song_dir: String,
) -> Result<bool, String> {
    let package_file = std::path::PathBuf::from(package_path);
    let target_song_dir = std::path::PathBuf::from(target_song_dir);

    let worker_app = app.clone();
    thread::spawn(move || {
        let state = worker_app.state::<DesktopState>();
        let result = (|| -> Result<TransportSnapshot, String> {
            // Decompress WITHOUT the session lock — a full set is gigabytes and
            // holding the lock across it freezes the UI.
            let extracted = DesktopSession::extract_session_package_off_lock(
                &worker_app,
                &package_file,
                &target_song_dir,
            )
            .map_err(|error| error.to_string())?;
            // Open as soon as the model is ready; the audio decode continues in
            // the background (see start_open_project_from_path for the full
            // rationale). A freshly imported set is the worst case for waiting:
            // nothing is cached, so every source has to decode.
            let mut session = state
                .session
                .lock()
                .map_err(|_| DesktopError::StatePoisoned.to_string())?;
            session
                .open_extracted_session_package(&worker_app, &state.audio, extracted)
                .map_err(|error| error.to_string())
        })();

        match result {
            Ok(snapshot) => {
                emit_transport_lifecycle_event(&worker_app, "sync", &snapshot);
                emit_project_load_complete_event(
                    &worker_app,
                    ProjectLoadCompleteEventPayload {
                        snapshot: Some(snapshot),
                        error: None,
                    },
                );
                // Keep feeding the "Preparando audio…" indicator until the
                // decode finishes. Nothing waits on this.
                if let Err(error) = DesktopSession::wait_for_project_audio_preparation_unlocked(
                    &worker_app,
                    &state,
                    &state.audio,
                ) {
                    crate::infra::error_log::write_error(&format!(
                        "background audio preparation failed: {error}"
                    ));
                }
            }
            Err(error) => {
                crate::infra::error_log::write_error(&format!("session import failed: {error}"));
                emit_project_load_complete_event(
                    &worker_app,
                    ProjectLoadCompleteEventPayload {
                        snapshot: None,
                        error: Some(error),
                    },
                );
            }
        }
    });

    Ok(true)
}

/// Pick a `.ltset`, choose where to save the new project folder, then inflate
/// and open it as a fresh session — no session needs to be open first, so this
/// is wired to the empty-state landing screen as well as the menu. Replaces
/// whatever is currently loaded (it does NOT merge).
/// Where an Android session import reads its `.ltset` from.
///
/// Two shapes because the two sources are genuinely different: a package the
/// user picked arrives as a `content://` document that can only be read through
/// its descriptor, while one fetched from Drive is an ordinary file in the app
/// cache. Collapsing them would mean copying the cloud one through the SAF
/// machinery for no reason.
#[cfg(target_os = "android")]
enum AndroidPackageSource {
    Saf(tauri_plugin_fs::FilePath, String),
    Local(std::path::PathBuf),
}

/// Returned when the user picks a `.ltset` but closes the "save imported
/// session as" dialog. The frontend matches it (`isImportDestinationCancelled`)
/// and explains that a destination is needed instead of doing nothing.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const IMPORT_DESTINATION_CANCELLED_TAG: &str = "LT_IMPORT_DESTINATION_CANCELLED";

/// `package_path` skips the FIRST dialog only.
///
/// A set fetched from the cloud is already on disk, so asking the user to pick
/// it would be asking them to find a temp file they never chose. Where the new
/// session folder goes is still theirs to decide, so the second dialog stays.
#[tauri::command]
pub async fn start_import_session_package_from_dialog(
    app: AppHandle,
    package_path: Option<String>,
) -> Result<bool, String> {
    #[cfg(target_os = "android")]
    let (package_source, target_song_dir) = {
        // A package fetched from Drive is already a real file in the app cache,
        // so it skips the picker AND the SAF read path: it can be extracted by
        // path like any desktop import. Only the destination logic below is
        // shared, because Android has nowhere else to put a session.
        if let Some(path) = package_path.as_deref() {
            let package_file = std::path::PathBuf::from(path);
            let default_name = package_file
                .file_stem()
                .and_then(|stem| stem.to_str())
                .filter(|name| !name.is_empty())
                .unwrap_or("sesion-importada")
                .to_string();
            let songs_dir = crate::state::create_song_default_directory(&app);
            std::fs::create_dir_all(&songs_dir).map_err(|error| {
                format!("No se pudo preparar la carpeta de sesiones: {error}")
            })?;
            let target_song_dir = unique_session_dir(&songs_dir, &default_name);
            (AndroidPackageSource::Local(package_file), target_song_dir)
        } else {
        // SAF picker for the .ltset.
        let Some(picked) = crate::platform::mobile_files::pick_file(&app, &crate::infra::ui_text::ui_text("nativeDialogs.importSet"))
        else {
            return Ok(false);
        };
        // No extension check: SAF document URIs from providers like Downloads
        // end in an opaque id ("msf:28"), not the display name. The package
        // reader validates the zip structure and reports a clear error.
        let picked_name = sanitize_saf_name_hint(
            &crate::platform::mobile_files::picked_file_name(&picked),
            "sesion-importada.ltset",
        );
        let default_name = picked_name
            .rsplit_once('.')
            .map(|(stem, _)| stem)
            .filter(|name| !name.is_empty())
            .unwrap_or("sesion-importada")
            .to_string();
        // Android's Storage Access Framework returns a content:// document URI,
        // not a writable filesystem directory. Trying to repurpose its
        // create-document dialog as a folder picker fails under scoped storage:
        // Downloads/Documents may return provider URIs and arbitrary public
        // folders are not directly writable. Sessions need real paths because
        // the audio engine streams their files, so import them into the same
        // app-owned songs directory used by the Android landing screen.
        let songs_dir = crate::state::create_song_default_directory(&app);
        std::fs::create_dir_all(&songs_dir).map_err(|error| {
            format!("No se pudo preparar la carpeta de sesiones: {error}")
        })?;
        let target_song_dir = unique_session_dir(&songs_dir, &default_name);
        (AndroidPackageSource::Saf(picked, picked_name), target_song_dir)
        }
    };

    #[cfg(target_os = "ios")]
    let (package_source, target_song_dir) = {
        let package_file = match package_path.as_deref() {
            Some(path) => std::path::PathBuf::from(path),
            None => {
                let Some(picked) =
                    libretracks_ios_folder_picker::pick_file(app.clone()).await?
                else {
                    return Ok(false);
                };
                std::path::PathBuf::from(picked)
            }
        };
        if package_file
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| !extension.eq_ignore_ascii_case("ltset"))
            .unwrap_or(true)
        {
            return Err("Selecciona un archivo de sesión .ltset".to_string());
        }
        let default_name = package_file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("sesion-importada")
            .to_string();
        let Some(parent_dir) =
            libretracks_ios_folder_picker::pick_folder(app.clone()).await?
        else {
            return Ok(false);
        };
        let target_song_dir =
            unique_session_dir(std::path::Path::new(&parent_dir), &default_name);
        (package_file, target_song_dir)
    };

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let (package_source, target_song_dir) = {
        let package_file = match package_path.as_deref() {
            Some(path) => std::path::PathBuf::from(path),
            None => {
                let Some(picked) = FileDialog::new()
                    .add_filter("LibreTracks Set", &["ltset"])
                    .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.importSet"))
                    .pick_file()
                else {
                    return Ok(false);
                };
                picked
            }
        };

        // Default the new project folder to <app_data>/songs/<set-name>, but let the
        // user place it anywhere. The picked file name (sans extension) becomes the
        // project folder name, matching Create/Save-As.
        let default_directory = crate::state::create_song_default_directory(&app);
        let default_name = package_file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("sesion-importada")
            .to_string();
        let target_pick = FileDialog::new()
            .set_title(&crate::infra::ui_text::ui_text("nativeDialogs.saveImportedSession"))
            .set_directory(&default_directory)
            .add_filter("LibreTracks Session", &["ltsession"])
            .set_file_name(&crate::state::default_project_file_name(&default_name))
            .save_file();

        // Not a silent `Ok(false)` like the first dialog: the user already chose
        // the .ltset, so closing this one reads as "the import did nothing".
        // A Mac user reported exactly that; the UI turns the tag into a hint.
        let Some(target_pick) = target_pick else {
            return Err(IMPORT_DESTINATION_CANCELLED_TAG.to_string());
        };

        let target_song_dir = match session_dir_from_pick(&target_pick) {
            Ok(dir) => dir,
            Err(error) => return Err(error),
        };
        (package_file, target_song_dir)
    };

    let worker_app = app.clone();
    thread::spawn(move || {
        let state = worker_app.state::<DesktopState>();
        let result = (|| -> Result<TransportSnapshot, String> {
            #[cfg(not(target_os = "android"))]
            let package_file: std::path::PathBuf = package_source;

            // Decompress WITHOUT the session lock — a full set is gigabytes and
            // holding the lock across it freezes the UI.
            //
            // Android reads straight from the SAF handle. tauri-plugin-fs hands
            // back a real std::fs::File wrapping the content:// descriptor, and
            // a file descriptor is seekable, so the zip reader can work on it
            // directly. Copying it to private storage first (as this used to)
            // wrote 2.02 GiB for the set that prompted this work — half the
            // I/O of the whole import, and it also kept a ParcelFileDescriptor
            // alive for minutes, whose finalizer then timed out and took the
            // process down.
            #[cfg(target_os = "android")]
            let extracted = match &package_source {
                AndroidPackageSource::Saf(picked, _) => {
                    let handle = crate::platform::mobile_files::open_picked_file_for_read(
                        &worker_app,
                        picked,
                    )?;
                    let result = DesktopSession::extract_session_package_from_reader_off_lock(
                        &worker_app,
                        handle,
                        &target_song_dir,
                    )
                    .map_err(|error| error.to_string());
                    // Close the descriptor now rather than leaving it to the
                    // JVM's finalizer, which is what timed out in the crash
                    // we're fixing.
                    result?
                }
                // Already a real file: extract by path, exactly as desktop does.
                AndroidPackageSource::Local(package_file) => {
                    DesktopSession::extract_session_package_off_lock(
                        &worker_app,
                        package_file,
                        &target_song_dir,
                    )
                    .map_err(|error| error.to_string())?
                }
            };

            #[cfg(not(target_os = "android"))]
            let extracted = DesktopSession::extract_session_package_off_lock(
                &worker_app,
                &package_file,
                &target_song_dir,
            )
            .map_err(|error| error.to_string())?;

            // Open as soon as the model is ready; the decode continues in the
            // background (see start_open_project_from_path for the rationale).
            let mut session = state
                .session
                .lock()
                .map_err(|_| DesktopError::StatePoisoned.to_string())?;
            let snapshot = session
                .open_extracted_session_package(&worker_app, &state.audio, extracted)
                .map_err(|error| error.to_string())?;
            Ok(snapshot)
        })();

        match result {
            Ok(snapshot) => {
                emit_transport_lifecycle_event(&worker_app, "sync", &snapshot);
                emit_project_load_complete_event(
                    &worker_app,
                    ProjectLoadCompleteEventPayload {
                        snapshot: Some(snapshot),
                        error: None,
                    },
                );
                // Keep feeding the "Preparando audio…" indicator until the
                // decode finishes. Nothing waits on this.
                if let Err(error) = DesktopSession::wait_for_project_audio_preparation_unlocked(
                    &worker_app,
                    &state,
                    &state.audio,
                ) {
                    crate::infra::error_log::write_error(&format!(
                        "background audio preparation failed: {error}"
                    ));
                }
            }
            Err(error) => {
                crate::infra::error_log::write_error(&format!("session import failed: {error}"));
                emit_project_load_complete_event(
                    &worker_app,
                    ProjectLoadCompleteEventPayload {
                        snapshot: None,
                        error: Some(error),
                    },
                );
            }
        }
    });

    Ok(true)
}

/// SAF display names may be opaque provider ids ("msf:28") or carry path
/// separators; keep them safe for temp-file names and readable as folder
/// names, falling back when there's nothing usable.
#[cfg(target_os = "android")]
fn sanitize_saf_name_hint(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            other => other,
        })
        .collect();
    let cleaned = cleaned.trim_matches(['-', ' ', '.']).to_string();
    // Opaque ids like "msf-28" (no extension, short) make terrible names.
    if cleaned.is_empty() || !cleaned.contains('.') {
        return fallback.to_string();
    }
    cleaned
}

/// First non-existing `<songs>/<name>`, `<songs>/<name>-2`, … folder. Android
/// has no "save as" dialog to resolve collisions, so imports and the
/// choose-folder create pick a fresh folder automatically instead of
/// clobbering an existing session.
/// Whether a directory already contains a session (a `*.ltsession` file at its
/// top level). Used to decide if we can safely inflate a new session directly
/// into a user-picked folder rather than nesting a subfolder inside it.
fn dir_holds_session(dir: &std::path::Path) -> bool {
    session_file_in_dir(dir).is_some()
}

fn session_file_in_dir(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return None;
    };
    entries.flatten().map(|entry| entry.path()).find(|path| {
        path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("ltsession"))
            .unwrap_or(false)
    })
}

fn unique_session_dir(songs_dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let base = songs_dir.join(name);
    if !base.exists() {
        return base;
    }
    for suffix in 2..1000 {
        let candidate = songs_dir.join(format!("{name}-{suffix}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    songs_dir.join(format!(
        "{name}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or(0)
    ))
}

/// Turn the save dialog's `<name>.ltsession` pick into the project FOLDER we
/// inflate into (`<parent>/<name>/`), matching Create and Save-As, which place
/// the session file inside a same-named folder.
fn session_dir_from_pick(target_pick: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let parent_dir = target_pick
        .parent()
        .ok_or_else(|| "no se pudo determinar la carpeta destino".to_string())?;
    let project_name = target_pick
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "el nombre del proyecto no es valido".to_string())?;
    Ok(parent_dir.join(project_name))
}

#[tauri::command(async)]
pub fn import_external_project(
    project_path: String,
    insert_at_seconds: f64,
    state: State<'_, DesktopState>,
) -> Result<SongPackageImportResponse, String> {
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;

    session
        .import_external_project(&project_path, insert_at_seconds, &state.audio)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod export_naming_tests {
    use super::{
        default_session_package_name, session_dir_from_pick, session_file_in_dir,
        session_target_in_parent, unique_session_dir,
    };
    use std::path::Path;

    // `create_song_at_path_with` inflates the folder `session_dir_from_pick`
    // derives from the pick, so these compose both layers: the iOS bug was each
    // one adding its own `<name>/`, giving `…/Nueva sesion/Nueva sesion/`.
    #[test]
    fn chosen_folder_gets_a_single_session_folder() {
        let parent = tempfile::tempdir().expect("chosen folder");
        let pick = session_target_in_parent(parent.path(), "Nueva sesion");
        assert_eq!(
            session_dir_from_pick(&pick).expect("session dir"),
            parent.path().join("Nueva sesion")
        );
    }

    #[test]
    fn a_chosen_folder_named_like_the_session_is_used_directly() {
        let root = tempfile::tempdir().expect("root");
        let chosen = root.path().join("Nueva sesion");
        std::fs::create_dir(&chosen).expect("chosen folder");
        let pick = session_target_in_parent(&chosen, "Nueva sesion");
        assert_eq!(session_dir_from_pick(&pick).expect("session dir"), chosen);
    }

    #[test]
    fn an_existing_session_in_the_chosen_folder_gets_a_suffix() {
        let parent = tempfile::tempdir().expect("chosen folder");
        std::fs::create_dir(parent.path().join("Directo")).expect("existing session");
        let pick = session_target_in_parent(parent.path(), "Directo");
        assert_eq!(
            session_dir_from_pick(&pick).expect("session dir"),
            parent.path().join("Directo-2")
        );
    }

    #[test]
    fn the_default_ltset_name_comes_from_the_project_folder() {
        // The user's real case: a session whose internal title was never
        // renamed from the template's "Nueva Cancion", inside a folder they
        // named themselves. The folder is what they recognise.
        assert_eq!(
            default_session_package_name(
                Path::new("C:/Users/otoni/Desktop/TestsLibreTracks/WhatAGod-Reckless"),
                "Nueva Cancion",
            ),
            "whatagod-reckless"
        );
    }

    #[test]
    fn the_title_is_only_a_fallback() {
        // No usable folder name (a root path): fall back rather than offering
        // an empty file name.
        let name = default_session_package_name(Path::new("/"), "Mi Set");
        assert_eq!(name, "mi-set");
    }

    #[test]
    fn there_is_always_a_usable_name() {
        // Neither folder nor title usable: never hand the save dialog "".
        // `slugify` already guarantees a non-empty result, so this is a guard
        // against that changing under us.
        assert!(!default_session_package_name(Path::new("/"), "").is_empty());
    }

    #[test]
    fn selected_ios_session_folder_resolves_its_manifest() {
        let folder = tempfile::tempdir().expect("temporary session folder");
        std::fs::write(folder.path().join("Directo.ltsession"), b"{}")
            .expect("session manifest");
        std::fs::write(folder.path().join("not-a-session.txt"), b"ignore")
            .expect("unrelated file");

        assert_eq!(
            session_file_in_dir(folder.path()),
            Some(folder.path().join("Directo.ltsession"))
        );
    }

    #[test]
    fn automatic_import_destination_never_overwrites_an_existing_session() {
        let songs = tempfile::tempdir().expect("temporary songs directory");
        std::fs::create_dir(songs.path().join("sesion-importada"))
            .expect("existing session directory");
        std::fs::create_dir(songs.path().join("sesion-importada-2"))
            .expect("second existing session directory");

        assert_eq!(
            unique_session_dir(songs.path(), "sesion-importada"),
            songs.path().join("sesion-importada-3")
        );
    }
}

/// How many videos an export would carry and their size (paso 12), for the
/// export dialogs. `region_id` narrows it to one song (`.ltpkg`); without it,
/// the whole session with its video library (`.ltset`). A `stat` per file.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoExportPayload {
    pub count: usize,
    pub bytes: u64,
}

#[tauri::command(async)]
pub fn video_export_payload(
    region_id: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<VideoExportPayload, String> {
    let (song_dir, song) = {
        let session = state
            .session
            .lock()
            .map_err(|_| DesktopError::StatePoisoned.to_string())?;
        let song_dir = session
            .song_dir
            .clone()
            .ok_or_else(|| "No song loaded".to_string())?;
        let song = session
            .engine
            .song()
            .cloned()
            .ok_or_else(|| "No song loaded".to_string())?;
        (song_dir, song)
    };
    let (count, bytes) = match region_id {
        None => libretracks_project::session_video_payload(&song_dir, &song),
        Some(region_id) => {
            let region = song
                .regions
                .iter()
                .find(|region| region.id == region_id)
                .ok_or_else(|| "Region not found".to_string())?;
            // The same rule the export uses, so the dialog never offers or
            // hides videos the package would not carry.
            let mut seen = std::collections::HashSet::new();
            let mut bytes = 0_u64;
            for clip in libretracks_project::video_clips_in_region(&song, region) {
                if !seen.insert(clip.file_path.to_lowercase()) {
                    continue;
                }
                let path = crate::state::resolve_audio_file_path(&song_dir, &clip.file_path);
                bytes += std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
            }
            (seen.len(), bytes)
        }
    };
    Ok(VideoExportPayload { count, bytes })
}

#[cfg(test)]
mod import_parts_tests {
    use super::merge_import_parts;
    use crate::infra::error::DesktopError;
    use crate::models::{LibraryAssetSummary, LibraryImportResult, SkippedImport};

    fn asset(name: &str) -> LibraryAssetSummary {
        LibraryAssetSummary {
            file_name: name.into(),
            file_path: format!("audio/{name}"),
            duration_seconds: 1.0,
            is_missing: false,
            folder_path: None,
        }
    }

    fn skipped(name: &str, reason: &str) -> SkippedImport {
        SkippedImport {
            file_name: name.into(),
            source_path: format!("content://x/document/{name}"),
            reason: reason.into(),
        }
    }

    // Android folder library: the referenced files failed ("Permission denied
    // (os error 13)") and the copied ones came in; the folder must still land.
    #[test]
    fn a_failed_road_does_not_sink_the_ones_that_worked() {
        let merged = merge_import_parts(vec![
            Err(DesktopError::AudioCommand("io error: Permission denied (os error 13)".into())),
            Ok(LibraryImportResult {
                assets: vec![asset("Bass.wav"), asset("Click.wav")],
                skipped: vec![skipped("notes.wav", "unsupported")],
            }),
        ])
        .expect("what came in is kept");
        assert_eq!(merged.assets.len(), 2);
        assert_eq!(merged.skipped.len(), 1);
    }

    #[test]
    fn nothing_in_is_still_an_error() {
        let error = merge_import_parts(vec![
            Err(DesktopError::AudioCommand("first".into())),
            Err(DesktopError::AudioCommand("second".into())),
        ])
        .expect_err("nothing came in");
        assert!(error.to_string().contains("first"));

        let error = merge_import_parts(vec![Ok(LibraryImportResult {
            assets: Vec::new(),
            skipped: vec![skipped("Bass.wav", "unreadable")],
        })])
        .expect_err("only skips");
        assert!(error.to_string().contains("unreadable"));
    }
}
