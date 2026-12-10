//! Finding the Ableton (`.als`) or Reaper (`.rpp`) project inside a folder the
//! user picked.
//!
//! A phone cannot read the audio next to a lone `.als`: the sandbox only opens
//! what the system picker handed over. Picking the PROJECT FOLDER gives access
//! to the whole tree (iOS keeps a security-scoped bookmark on it), so the
//! parser's own search for stems relative to the project then works unchanged.
//! This only decides which project file inside that folder is the one to open.

// Only the mobile pickers call this outside tests.
#![cfg_attr(not(any(target_os = "android", target_os = "ios", test)), allow(dead_code))]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Live keeps the project's own autosaves under `Backup/` as `.als` files.
const SKIPPED_DIRS: &[&str] = &["backup"];
const MAX_DEPTH: usize = 3;

/// The most recently modified `.als`/`.rpp` under `folder` (up to
/// [`MAX_DEPTH`] levels deep), ignoring `Backup/` and hidden folders. Saving a
/// project touches it, so the newest one is the one the author was working on.
pub fn find_external_project_in_folder(folder: &Path) -> Result<PathBuf, String> {
    let mut found = Vec::<(SystemTime, PathBuf)>::new();
    collect(folder, MAX_DEPTH, &mut found);
    found
        .into_iter()
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
        .ok_or_else(|| {
            "No hay ningún proyecto de Ableton (.als) ni de Reaper (.rpp) en esa carpeta. \
             Elige la carpeta del proyecto, la que contiene el .als o el .rpp junto a su audio."
                .to_string()
        })
}

fn collect(dir: &Path, depth_left: usize, found: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if depth_left > 0 && !name.starts_with('.') && !SKIPPED_DIRS.contains(&name.as_str()) {
                collect(&path, depth_left - 1, found);
            }
        } else if !name.starts_with('.') && (name.ends_with(".als") || name.ends_with(".rpp")) {
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            found.push((modified, path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn touch(path: &Path, age_secs: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = fs::File::create(path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age_secs))
            .unwrap();
    }

    #[test]
    fn picks_the_project_next_to_its_audio() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("Song Project/Song.als"), 10);
        touch(&dir.path().join("Song Project/Samples/Imported/kick.wav"), 10);
        let found = find_external_project_in_folder(dir.path()).unwrap();
        assert_eq!(found, dir.path().join("Song Project/Song.als"));
    }

    #[test]
    fn ignores_the_autosaves_in_backup_even_when_newer() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("Song.als"), 1000);
        touch(&dir.path().join("Backup/Song [2026-01-01 101010].als"), 1);
        let found = find_external_project_in_folder(dir.path()).unwrap();
        assert_eq!(found, dir.path().join("Song.als"));
    }

    #[test]
    fn takes_the_most_recently_saved_when_there_are_several() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("old.rpp"), 5000);
        touch(&dir.path().join("new.als"), 5);
        let found = find_external_project_in_folder(dir.path()).unwrap();
        assert_eq!(found, dir.path().join("new.als"));
    }

    #[test]
    fn rpp_bak_and_hidden_files_are_not_projects() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("mix.rpp-bak"), 1);
        touch(&dir.path().join("._mix.rpp"), 1);
        assert!(find_external_project_in_folder(dir.path()).is_err());
    }

    #[test]
    fn an_empty_folder_says_what_to_pick() {
        let dir = tempfile::tempdir().unwrap();
        let error = find_external_project_in_folder(dir.path()).unwrap_err();
        assert!(error.contains(".als"));
    }

    #[test]
    fn does_not_descend_past_the_depth_limit() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("a/b/c/d/deep.als"), 1);
        assert!(find_external_project_in_folder(dir.path()).is_err());
    }
}
