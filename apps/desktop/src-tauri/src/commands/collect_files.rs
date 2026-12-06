//! "Recopilar archivos en la sesión": copy the audio and video the session uses
//! from outside its folder into it, then repoint the session at the copies.
//!
//! Desktop imports by reference (the session stores the original path), which
//! saves space but ties a session to wherever its files live: a user built a
//! 10 GB set from an external drive and had to play the gig with the drive
//! plugged in. Collecting makes the session folder self-contained on demand.
//!
//! The copy runs on a worker thread WITHOUT the session lock (gigabytes of
//! video must not freeze the UI); the lock is taken only to read the song at
//! the start and to apply the old→new mapping at the end, as one edit. The
//! originals are never touched.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use libretracks_project::{CollectKind, CollectPlan};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::events::emit_transport_lifecycle_event;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;
use crate::state::DesktopState;

pub const COLLECT_FILES_PROGRESS_EVENT: &str = "session:collect-progress";

/// One collection at a time, with its own cancel flag.
static COLLECT_ACTIVE: AtomicBool = AtomicBool::new(false);
static COLLECT_CANCEL: AtomicBool = AtomicBool::new(false);

struct ActiveCollect;

impl ActiveCollect {
    fn acquire() -> Option<Self> {
        if COLLECT_ACTIVE
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        COLLECT_CANCEL.store(false, Ordering::Release);
        Some(Self)
    }
}

impl Drop for ActiveCollect {
    fn drop(&mut self) {
        COLLECT_ACTIVE.store(false, Ordering::Release);
    }
}

/// What collecting would copy, for the confirmation dialog.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectFilesSummary {
    pub audio_count: usize,
    pub video_count: usize,
    pub total_bytes: u64,
    /// External files the session references that are not on disk now.
    pub missing_count: usize,
    /// Free space on the session's volume; `None` when it cannot be measured.
    pub free_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectFilesProgressEvent {
    pub percent: u8,
    pub copied_files: usize,
    pub total_files: usize,
    pub done: bool,
    pub cancelled: bool,
    pub error: Option<String>,
    /// Set on the terminal event of a run that repointed the session.
    pub snapshot: Option<TransportSnapshot>,
    /// Files that could not be collected (missing when planned or unreadable
    /// while copying). They keep pointing where they did.
    pub skipped_files: usize,
}

fn summary_of(plan: &CollectPlan, song_dir: &std::path::Path) -> CollectFilesSummary {
    CollectFilesSummary {
        audio_count: plan
            .items
            .iter()
            .filter(|item| item.kind == CollectKind::Audio)
            .count(),
        video_count: plan
            .items
            .iter()
            .filter(|item| item.kind == CollectKind::Video)
            .count(),
        total_bytes: plan.total_bytes,
        missing_count: plan.missing.len(),
        free_bytes: libretracks_project::free_space_bytes(song_dir),
    }
}

fn session_song(state: &DesktopState) -> Result<(PathBuf, libretracks_core::Song), String> {
    let session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    let song_dir = session
        .song_dir
        .clone()
        .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
    let song = session
        .song_for_disk()
        .ok_or_else(|| DesktopError::NoSongLoaded.to_string())?;
    Ok((song_dir, song))
}

/// `async` like every command that touches the disk: a sync command runs on
/// the main thread, and stat-ing every file of a big set there would freeze
/// the window.
#[tauri::command]
pub async fn get_collect_files_summary(
    state: State<'_, DesktopState>,
) -> Result<CollectFilesSummary, String> {
    let (song_dir, song) = session_song(&state)?;
    let plan = libretracks_project::plan_collect_files(&song_dir, &song);
    Ok(summary_of(&plan, &song_dir))
}

#[tauri::command]
pub async fn cancel_collect_files() {
    COLLECT_CANCEL.store(true, Ordering::Release);
}

/// Start collecting. Returns at once; progress and the result arrive through
/// [`COLLECT_FILES_PROGRESS_EVENT`], ending with one `done` event.
#[tauri::command]
pub async fn start_collect_files_into_session(
    app: AppHandle,
    state: State<'_, DesktopState>,
) -> Result<(), String> {
    let (song_dir, song) = session_song(&state)?;
    let plan = libretracks_project::plan_collect_files(&song_dir, &song);
    libretracks_project::ensure_space_for_collect(&song_dir, &plan)
        .map_err(|error| error.to_string())?;
    let Some(guard) = ActiveCollect::acquire() else {
        return Err("Ya se están recopilando los archivos de la sesión.".into());
    };

    thread::spawn(move || {
        let _guard = guard;
        let outcome = run_collect(&app, &song_dir, &plan);
        let event = match outcome {
            Ok(event) => event,
            Err(error) => {
                crate::infra::error_log::write_error(&format!("collect files failed: {error}"));
                CollectFilesProgressEvent {
                    percent: 100,
                    copied_files: 0,
                    total_files: plan.items.len(),
                    done: true,
                    cancelled: false,
                    error: Some(error),
                    snapshot: None,
                    skipped_files: 0,
                }
            }
        };
        emit_progress(&app, event);
    });
    Ok(())
}

fn emit_progress(app: &AppHandle, event: CollectFilesProgressEvent) {
    if let Err(error) = app.emit(COLLECT_FILES_PROGRESS_EVENT, event) {
        eprintln!("[collect-files] failed to emit progress: {error}");
    }
}

fn run_collect(
    app: &AppHandle,
    song_dir: &std::path::Path,
    plan: &CollectPlan,
) -> Result<CollectFilesProgressEvent, String> {
    let cache_root = crate::state::decoding_cache_root();
    let total_files = plan.items.len();
    let total_bytes = plan.total_bytes.max(1);
    let mut bytes_before: u64 = 0;
    let mut mapping: Vec<(String, String)> = Vec::new();
    let mut skipped_files = plan.missing.len();
    let mut cancelled = false;
    let mut last_percent = u8::MAX;

    for (index, item) in plan.items.iter().enumerate() {
        if COLLECT_CANCEL.load(Ordering::Acquire) {
            cancelled = true;
            break;
        }
        let copied = libretracks_project::copy_collect_item(
            song_dir,
            item,
            |bytes| {
                // 0–95%: the copy; the rest is repointing and saving.
                let percent =
                    (((bytes_before + bytes) as f64 / total_bytes as f64) * 95.0) as u8;
                if percent != last_percent {
                    last_percent = percent;
                    emit_progress(
                        app,
                        CollectFilesProgressEvent {
                            percent,
                            copied_files: index,
                            total_files,
                            done: false,
                            cancelled: false,
                            error: None,
                            snapshot: None,
                            skipped_files,
                        },
                    );
                }
            },
            || !COLLECT_CANCEL.load(Ordering::Acquire),
        );
        bytes_before += item.bytes;
        match copied {
            Ok(_) => {
                libretracks_project::carry_waveform_to_collected_copy(&cache_root, song_dir, item);
                mapping.push((item.stored_path.clone(), item.relative_path.clone()));
            }
            Err(libretracks_project::ProjectError::Io(error))
                if error.kind() == std::io::ErrorKind::Interrupted =>
            {
                cancelled = true;
                break;
            }
            Err(libretracks_project::ProjectError::Io(error))
                if libretracks_project::is_disk_full(&error) =>
            {
                // Keep what was copied: repoint it below, then report.
                apply_mapping(app, song_dir, &mapping)?;
                return Err(libretracks_project::ProjectError::Io(error).to_string());
            }
            Err(error) => {
                crate::infra::error_log::write_error(&format!(
                    "collect files: could not copy {}: {error}",
                    item.source_abs.display()
                ));
                skipped_files += 1;
            }
        }
    }

    // A cancelled run still repoints what it finished copying: those copies
    // are complete files, and leaving them unused would only waste space.
    let snapshot = apply_mapping(app, song_dir, &mapping)?;
    Ok(CollectFilesProgressEvent {
        percent: 100,
        copied_files: mapping.len(),
        total_files,
        done: true,
        cancelled,
        error: None,
        snapshot,
        skipped_files,
    })
}

/// Repoint the live session at the copies, as one edit, and save. Refuses when
/// the user opened another session while copying: the copies stay in the old
/// session's folder, unused but harmless.
fn apply_mapping(
    app: &AppHandle,
    song_dir: &std::path::Path,
    mapping: &[(String, String)],
) -> Result<Option<TransportSnapshot>, String> {
    if mapping.is_empty() {
        return Ok(None);
    }
    let state = app.state::<DesktopState>();
    let mut session = state
        .session
        .lock()
        .map_err(|_| DesktopError::StatePoisoned.to_string())?;
    if session.song_dir.as_deref() != Some(song_dir) {
        return Err("Se abrió otra sesión mientras se copiaban los archivos; no se ha cambiado nada.".into());
    }
    let snapshot = session
        .relink_file_paths(mapping, &state.audio)
        .map_err(|error| error.to_string())?;
    drop(session);
    emit_transport_lifecycle_event(app, "sync", &snapshot);
    Ok(Some(snapshot))
}
