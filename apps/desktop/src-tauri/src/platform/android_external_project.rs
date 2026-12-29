//! Importing an Ableton/Reaper project on Android.
//!
//! The app may not read other people's files by path: Play does not grant the
//! all-files permission, and the system answers "Permission denied" to a `.als`
//! or `.rpp` even when its path is known. What it does grant is a folder the
//! user picks (a SAF tree), so the user picks the PROJECT FOLDER, as on iOS.
//!
//! In two halves, because the session may be created in between: picking only
//! lists the tree and says which project it holds; importing copies the project
//! and its audio into the session, where the parser can use plain paths.

#![cfg(target_os = "android")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use super::android_content_uri::open_content_file;
use super::android_library_tree::{
    held_library_trees, list_library_tree, pick_library_tree, release_library_tree,
};
use crate::external_project_folder::{plan_project_tree, ProjectTreePlan, TreeEntry, TreeFile};

const DIRECTORY_MIME: &str = "vnd.android.document/directory";
/// Left free on the device on top of what is copied.
const FREE_SPACE_HEADROOM: u64 = 64 * 1024 * 1024;

/// The project the user picked and has not been imported yet. `token` is the
/// "path" the frontend hands back; only the latest pick is kept.
struct PickedProject {
    token: String,
    tree_uri: String,
    /// The folder was already one of the library's: its permission stays.
    keep_permission: bool,
    plan: ProjectTreePlan,
}

static PICKED: Mutex<Option<PickedProject>> = Mutex::new(None);

/// Ask for the project folder. `None` = cancelled. Returns a name that ends in
/// the project's file name and is only good for [`stage_picked_project`].
pub fn pick_project() -> Result<Option<String>, String> {
    // A pick that was never imported (the user cancelled later on).
    if let Some(stale) = PICKED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
    {
        stale.release();
    }
    let held_before = held_library_trees()?;
    let Some(tree_uri) = pick_library_tree()? else {
        return Ok(None);
    };
    let keep_permission = held_before.contains(&tree_uri);
    let plan = plan_project_tree(
        &tree_uri,
        &|folder| {
            Ok(list_library_tree(folder)?
                .into_iter()
                .map(|child| TreeEntry {
                    is_dir: child.mime == DIRECTORY_MIME,
                    name: child.name,
                    uri: child.uri,
                })
                .collect())
        },
        &|uri| {
            open_content_file(uri, "r")
                .ok()
                .and_then(|file| file.metadata().ok())
                .and_then(|metadata| metadata.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH)
        },
    );
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => {
            if !keep_permission {
                let _ = release_library_tree(&tree_uri);
            }
            return Err(error);
        }
    };
    let token = format!("picked-project:/{}", plan.project.relative.to_string_lossy());
    let picked = PickedProject {
        token: token.clone(),
        tree_uri,
        keep_permission,
        plan,
    };
    *PICKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(picked);
    Ok(Some(token))
}

/// Copy the picked project and its audio under `staging_root` and return the
/// path of the copied project file. `None`: `project_path` is not a pick, but
/// an ordinary path. Whatever happens, the folder's permission is given back.
pub fn stage_picked_project(
    project_path: &str,
    staging_root: &Path,
    on_progress: impl FnMut(usize, usize),
) -> Option<Result<PathBuf, String>> {
    let picked = {
        let mut slot = PICKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.as_ref().map(|picked| picked.token.as_str()) != Some(project_path) {
            return None;
        }
        slot.take()?
    };
    let result = copy_plan(&picked.plan, staging_root, on_progress);
    picked.release();
    Some(result)
}

impl PickedProject {
    fn release(&self) {
        if !self.keep_permission {
            let _ = release_library_tree(&self.tree_uri);
        }
    }
}

fn copy_plan(
    plan: &ProjectTreePlan,
    staging_root: &Path,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<PathBuf, String> {
    // Leftovers of an import the system killed halfway.
    let _ = std::fs::remove_dir_all(staging_root);
    std::fs::create_dir_all(staging_root).map_err(|error| error.to_string())?;
    let project = copy_file(&plan.project, staging_root).map_err(|failure| failure.message)?;
    let total = plan.audio.len();
    for (index, file) in plan.audio.iter().enumerate() {
        if let Err(failure) = copy_file(file, staging_root) {
            // A full disk fails every file that follows; one unreadable stem
            // does not, and must not lose the rest.
            if failure.fatal {
                return Err(failure.message);
            }
            crate::infra::error_log::write_error(&format!(
                "could not copy project audio \"{}\": {}",
                file.relative.display(),
                failure.message
            ));
        }
        on_progress(index + 1, total);
    }
    Ok(project)
}

struct CopyFailure {
    message: String,
    fatal: bool,
}

fn copy_file(file: &TreeFile, staging_root: &Path) -> Result<PathBuf, CopyFailure> {
    let failure = |message: String, fatal: bool| CopyFailure { message, fatal };
    let target = staging_root.join(&file.relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| failure(error.to_string(), false))?;
    }
    let mut source = open_content_file(&file.uri, "r").map_err(|error| failure(error, false))?;
    if let Ok(metadata) = source.metadata() {
        libretracks_project::ensure_free_space(staging_root, metadata.len(), FREE_SPACE_HEADROOM)
            .map_err(|error| failure(error.to_string(), true))?;
    }
    let copied = std::fs::File::create(&target)
        .and_then(|mut destination| std::io::copy(&mut source, &mut destination));
    if let Err(error) = copied {
        let _ = std::fs::remove_file(&target);
        return Err(failure(
            error.to_string(),
            libretracks_project::is_disk_full(&error),
        ));
    }
    Ok(target)
}
