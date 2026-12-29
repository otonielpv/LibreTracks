//! Finding the Ableton (`.als`) or Reaper (`.rpp`) project inside a folder the
//! user picked.
//!
//! A phone cannot read the audio next to a lone `.als`: the sandbox only opens
//! what the system picker handed over. Picking the PROJECT FOLDER gives access
//! to the whole tree (iOS keeps a security-scoped bookmark on it), so the
//! parser's own search for stems relative to the project then works unchanged.
//! This only decides which project file inside that folder is the one to open.

// iOS uses the path half and Android the tree half; the desktop, neither.
#![cfg_attr(not(test), allow(dead_code))]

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
        .ok_or_else(no_project_error)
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

/// An entry of a folder the system lists for us instead of giving a path
/// (Android's SAF trees).
#[derive(Debug, Clone)]
pub struct TreeEntry {
    pub name: String,
    pub uri: String,
    pub is_dir: bool,
}

/// A file to copy, and where it goes relative to the picked folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeFile {
    pub relative: PathBuf,
    pub uri: String,
}

#[derive(Debug, Clone)]
pub struct ProjectTreePlan {
    pub project: TreeFile,
    pub audio: Vec<TreeFile>,
}

const AUDIO_EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "ogg", "aiff", "aif", "m4a", "aac"];
/// Deeper than [`MAX_DEPTH`]: Ableton nests its recordings
/// (`Samples/Processed/Consolidate/…`) under the project's own folder.
const TREE_MAX_DEPTH: usize = 6;

/// [`find_external_project_in_folder`] for a tree that has no paths: which
/// project to open, plus the audio to copy with it. Only the audio under the
/// project's own folder, unless there is none there, so picking a folder with
/// several songs does not copy all of them.
pub fn plan_project_tree(
    root_uri: &str,
    list: &dyn Fn(&str) -> Result<Vec<TreeEntry>, String>,
    modified: &dyn Fn(&str) -> SystemTime,
) -> Result<ProjectTreePlan, String> {
    let mut projects = Vec::new();
    let mut audio = Vec::new();
    // The picked folder itself must be readable; a subfolder may not be.
    let mut pending = vec![(PathBuf::new(), 0, list(root_uri)?)];
    while let Some((dir, depth, entries)) = pending.pop() {
        for entry in entries {
            let name = entry.name.to_lowercase();
            // A name is one path component: never let it climb out.
            if name.starts_with('.') || name.contains(['/', '\\']) {
                continue;
            }
            let relative = dir.join(&entry.name);
            if entry.is_dir {
                if depth < TREE_MAX_DEPTH && !SKIPPED_DIRS.contains(&name.as_str()) {
                    if let Ok(children) = list(&entry.uri) {
                        pending.push((relative, depth + 1, children));
                    }
                }
                continue;
            }
            let file = TreeFile {
                relative,
                uri: entry.uri,
            };
            match name.rsplit_once('.').map(|(_, extension)| extension) {
                Some("als" | "rpp") if depth <= MAX_DEPTH => projects.push(file),
                Some(extension) if AUDIO_EXTENSIONS.contains(&extension) => audio.push(file),
                _ => {}
            }
        }
    }
    let project = if projects.len() > 1 {
        projects
            .into_iter()
            .max_by_key(|project| modified(&project.uri))
    } else {
        projects.pop()
    }
    .ok_or_else(no_project_error)?;
    let own_folder = project.relative.parent().unwrap_or(Path::new(""));
    let own_audio: Vec<_> = audio
        .iter()
        .filter(|file| file.relative.starts_with(own_folder))
        .cloned()
        .collect();
    Ok(ProjectTreePlan {
        audio: if own_audio.is_empty() { audio } else { own_audio },
        project,
    })
}

fn no_project_error() -> String {
    "No hay ningún proyecto de Ableton (.als) ni de Reaper (.rpp) en esa carpeta. \
     Elige la carpeta del proyecto, la que contiene el .als o el .rpp junto a su audio."
        .to_string()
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

    /// Lists a real folder the way the system lists a tree.
    fn plan(dir: &Path) -> Result<ProjectTreePlan, String> {
        plan_project_tree(
            &dir.to_string_lossy(),
            &|uri| {
                Ok(fs::read_dir(uri)
                    .map_err(|error| error.to_string())?
                    .flatten()
                    .map(|entry| TreeEntry {
                        name: entry.file_name().to_string_lossy().into_owned(),
                        uri: entry.path().to_string_lossy().into_owned(),
                        is_dir: entry.path().is_dir(),
                    })
                    .collect())
            },
            &|uri| fs::metadata(uri).unwrap().modified().unwrap(),
        )
    }

    fn audio_of(plan: &ProjectTreePlan) -> Vec<String> {
        let mut names: Vec<_> = plan
            .audio
            .iter()
            .map(|file| file.relative.to_string_lossy().replace('\\', "/"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_tree_gives_the_newest_project_and_only_its_audio() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("One/One.als"), 5000);
        touch(&dir.path().join("One/Samples/Imported/kick.wav"), 1);
        touch(&dir.path().join("Two/Two.rpp"), 5);
        touch(&dir.path().join("Two/Media/bass.WAV"), 1);
        touch(&dir.path().join("Two/Media/bass.wav.reapeaks"), 1);
        touch(&dir.path().join("Two/Backup/Two.als"), 1);
        let plan = plan(dir.path()).unwrap();
        assert_eq!(plan.project.relative, Path::new("Two").join("Two.rpp"));
        assert_eq!(audio_of(&plan), ["Two/Media/bass.WAV"]);
    }

    #[test]
    fn audio_outside_the_project_folder_is_taken_when_there_is_no_other() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("Project/Song.rpp"), 1);
        touch(&dir.path().join("Stems/bass.wav"), 1);
        assert_eq!(audio_of(&plan(dir.path()).unwrap()), ["Stems/bass.wav"]);
    }

    #[test]
    fn a_tree_without_a_project_says_what_to_pick() {
        let dir = tempfile::tempdir().unwrap();
        touch(&dir.path().join("bass.wav"), 1);
        assert!(plan(dir.path()).unwrap_err().contains(".als"));
    }
}
