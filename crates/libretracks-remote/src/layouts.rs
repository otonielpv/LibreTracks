//! The layout library: remote layouts with a name, kept by LibreTracks and
//! served to every browser that opens the remote. A device used to keep its
//! layout only in its own browser, tied to the address it was opened from, so
//! another device (or a new IP, or the backup) started from scratch.
//!
//! The layout itself is opaque here: the remote (`remoteLayout.ts`) owns its
//! schema and validates it when it loads. The built-in layouts live there too,
//! under ids starting with [`BUILT_IN_PREFIX`], and never reach this file.

use std::{
    fs, io,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Ids the remote keeps for the layouts it ships with.
pub const BUILT_IN_PREFIX: &str = "builtin-";
/// Anyone on the network can save layouts: the library cannot grow forever.
pub const MAX_LAYOUTS: usize = 64;
pub const MAX_LAYOUT_BYTES: usize = 256 * 1024;
const MAX_NAME_CHARS: usize = 60;
const MAX_ID_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryLayout {
    pub id: String,
    pub name: String,
    /// Milliseconds since the epoch, always growing for one layout: the remote
    /// tells a new version by it, and the newest wins between main and backup.
    #[serde(default)]
    pub updated_at: u64,
    pub layout: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutError {
    InvalidId,
    InvalidName,
    InvalidLayout,
    TooLarge,
    TooMany,
    NotFound,
    /// The file could not be written; nothing changed.
    Storage,
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            LayoutError::InvalidId => "invalid layout id",
            LayoutError::InvalidName => "the layout needs a name",
            LayoutError::InvalidLayout => "not a remote layout",
            LayoutError::TooLarge => "the layout is too large",
            LayoutError::TooMany => "the layout library is full",
            LayoutError::NotFound => "that layout no longer exists",
            LayoutError::Storage => "the layout library could not be written",
        })
    }
}

impl std::error::Error for LayoutError {}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LibraryFile {
    #[serde(default)]
    layouts: Vec<LibraryLayout>,
}

/// The library in memory, written to its file on every change.
#[derive(Debug)]
pub struct LayoutLibrary {
    path: PathBuf,
    layouts: Vec<LibraryLayout>,
}

impl LayoutLibrary {
    /// Reads the file. A missing one is an empty library; an unreadable one is
    /// set aside (`.bad`) so the next save does not destroy it.
    pub fn load(path: PathBuf) -> Self {
        let layouts = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<LibraryFile>(&bytes) {
                Ok(file) => file.layouts.into_iter().filter(|entry| check(entry).is_ok()).collect(),
                Err(_) => {
                    let _ = fs::rename(&path, path.with_extension("json.bad"));
                    Vec::new()
                }
            },
            Err(_) => Vec::new(),
        };
        Self { path, layouts }
    }

    pub fn layouts(&self) -> &[LibraryLayout] {
        &self.layouts
    }

    /// Creates the layout, or replaces the one with that id.
    pub fn save(&mut self, id: &str, name: &str, layout: Value) -> Result<(), LayoutError> {
        let previous = self.layouts.iter().find(|entry| entry.id == id);
        let entry = LibraryLayout {
            id: id.to_string(),
            name: clean_name(name)?,
            updated_at: next_stamp(previous),
            layout,
        };
        check(&entry)?;
        if previous.is_none() && self.layouts.len() >= MAX_LAYOUTS {
            return Err(LayoutError::TooMany);
        }
        let mut next = self.layouts.clone();
        upsert(&mut next, entry);
        self.commit(next)
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Result<(), LayoutError> {
        let name = clean_name(name)?;
        let mut next = self.layouts.clone();
        let entry = next.iter_mut().find(|entry| entry.id == id).ok_or(LayoutError::NotFound)?;
        entry.updated_at = next_stamp(Some(entry));
        entry.name = name;
        self.commit(next)
    }

    pub fn delete(&mut self, id: &str) -> Result<(), LayoutError> {
        let mut next = self.layouts.clone();
        next.retain(|entry| entry.id != id);
        if next.len() == self.layouts.len() {
            return Err(LayoutError::NotFound);
        }
        self.commit(next)
    }

    /// The main's library arriving at its backup: new layouts are added and
    /// newer versions replace older ones. Nothing is ever removed, so the
    /// backup keeps the ones made on it. Returns whether anything changed.
    pub fn merge(&mut self, incoming: Vec<LibraryLayout>) -> Result<bool, LayoutError> {
        let mut next = self.layouts.clone();
        for entry in incoming {
            if check(&entry).is_err() {
                continue;
            }
            match next.iter().find(|known| known.id == entry.id) {
                Some(known) if known.updated_at >= entry.updated_at => {}
                None if next.len() >= MAX_LAYOUTS => {}
                _ => upsert(&mut next, entry),
            }
        }
        if next == self.layouts {
            return Ok(false);
        }
        self.commit(next).map(|()| true)
    }

    /// Writes first and keeps the change only if the file took it, so what is
    /// served is always what a restart will find.
    fn commit(&mut self, layouts: Vec<LibraryLayout>) -> Result<(), LayoutError> {
        let file = LibraryFile { layouts };
        write_whole(&self.path, &file).map_err(|_| LayoutError::Storage)?;
        self.layouts = file.layouts;
        Ok(())
    }
}

/// Through a temporary file: a crash halfway never leaves half a library.
fn write_whole(path: &std::path::Path, file: &LibraryFile) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let part = path.with_extension("json.part");
    fs::write(&part, serde_json::to_vec_pretty(file)?)?;
    fs::rename(&part, path)
}

fn upsert(layouts: &mut Vec<LibraryLayout>, entry: LibraryLayout) {
    match layouts.iter_mut().find(|known| known.id == entry.id) {
        Some(known) => *known = entry,
        None => layouts.push(entry),
    }
}

/// Now, but never the stamp the layout already had (two saves in the same
/// millisecond, or a clock set back).
fn next_stamp(previous: Option<&LibraryLayout>) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default();
    now.max(previous.map_or(0, |entry| entry.updated_at + 1))
}

fn clean_name(name: &str) -> Result<String, LayoutError> {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect();
    if name.is_empty() {
        return Err(LayoutError::InvalidName);
    }
    Ok(name)
}

fn check(entry: &LibraryLayout) -> Result<(), LayoutError> {
    let id = &entry.id;
    let id_ok = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && !id.starts_with(BUILT_IN_PREFIX)
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !id_ok {
        return Err(LayoutError::InvalidId);
    }
    if !entry.layout.get("tabs").is_some_and(|tabs| tabs.as_array().is_some_and(|tabs| !tabs.is_empty())) {
        return Err(LayoutError::InvalidLayout);
    }
    if entry.layout.to_string().len() > MAX_LAYOUT_BYTES {
        return Err(LayoutError::TooLarge);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn library(name: &str) -> LayoutLibrary {
        let dir = std::env::temp_dir().join(format!("lt-layouts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        LayoutLibrary::load(dir.join("remote-layouts.json"))
    }

    fn layout(tab: &str) -> Value {
        json!({ "version": 6, "tabs": [{ "id": "t", "name": tab, "widgets": [] }] })
    }

    #[test]
    fn what_is_saved_survives_a_restart() {
        let mut lib = library("restart");
        lib.save("drums", "  Batería ", layout("a")).unwrap();
        lib.save("singer", "Voz", layout("b")).unwrap();
        lib.rename("singer", "Cantante").unwrap();
        lib.delete("drums").unwrap();

        let again = LayoutLibrary::load(lib.path.clone());
        assert_eq!(again.layouts(), lib.layouts());
        assert_eq!(again.layouts().len(), 1);
        assert_eq!(again.layouts()[0].name, "Cantante");
    }

    #[test]
    fn every_change_gives_a_new_stamp() {
        let mut lib = library("stamp");
        lib.save("a", "A", layout("1")).unwrap();
        let first = lib.layouts()[0].updated_at;
        lib.save("a", "A", layout("2")).unwrap();
        let second = lib.layouts()[0].updated_at;
        lib.rename("a", "B").unwrap();
        assert!(first < second && second < lib.layouts()[0].updated_at);
        assert_eq!(lib.layouts().len(), 1);
    }

    #[test]
    fn rejects_what_is_not_a_layout() {
        let mut lib = library("reject");
        assert_eq!(lib.save("builtin-lyrics", "x", layout("a")), Err(LayoutError::InvalidId));
        assert_eq!(lib.save("../x", "x", layout("a")), Err(LayoutError::InvalidId));
        assert_eq!(lib.save("a", " \n ", layout("a")), Err(LayoutError::InvalidName));
        assert_eq!(lib.save("a", "x", json!({ "tabs": [] })), Err(LayoutError::InvalidLayout));
        let huge = layout(&"x".repeat(MAX_LAYOUT_BYTES));
        assert_eq!(lib.save("a", "x", huge), Err(LayoutError::TooLarge));
        assert_eq!(lib.rename("a", "x"), Err(LayoutError::NotFound));
        assert!(lib.layouts().is_empty());
    }

    #[test]
    fn the_library_has_a_limit_but_a_known_layout_can_still_be_saved() {
        let mut lib = library("limit");
        for index in 0..MAX_LAYOUTS {
            lib.save(&format!("l{index}"), "x", layout("a")).unwrap();
        }
        assert_eq!(lib.save("one-more", "x", layout("a")), Err(LayoutError::TooMany));
        assert_eq!(lib.save("l0", "y", layout("a")), Ok(()));
    }

    #[test]
    fn an_unreadable_file_is_set_aside_not_overwritten() {
        let lib = library("bad");
        fs::create_dir_all(lib.path.parent().unwrap()).unwrap();
        fs::write(&lib.path, "{ not json").unwrap();
        let mut again = LayoutLibrary::load(lib.path.clone());
        again.save("a", "A", layout("a")).unwrap();
        assert_eq!(fs::read_to_string(lib.path.with_extension("json.bad")).unwrap(), "{ not json");
    }

    #[test]
    fn the_backup_takes_newer_versions_and_keeps_its_own() {
        let mut backup = library("merge");
        backup.save("own", "Own", layout("a")).unwrap();
        backup.save("shared", "Newer here", layout("a")).unwrap();
        let stamp = backup.layouts()[1].updated_at;
        let incoming = |updated_at, name: &str| LibraryLayout {
            id: "shared".into(),
            name: name.into(),
            updated_at,
            layout: layout("main"),
        };
        assert_eq!(backup.merge(vec![incoming(stamp - 1, "Older")]), Ok(false));
        assert_eq!(backup.merge(vec![incoming(stamp + 1, "Main")]), Ok(true));
        assert_eq!(backup.layouts().len(), 2);
        assert_eq!(backup.layouts()[1].name, "Main");
    }
}
