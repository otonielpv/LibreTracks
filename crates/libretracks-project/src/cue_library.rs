//! Biblioteca de cues de cada máquina (plan `cue-library`, paso 02, D1 y D2).
//!
//! ```text
//! <app_local_data>/cue-library/items/<id>.json   CueItem
//! <app_local_data>/cue-library/packs/<id>.json   CuePack (con sus items dentro)
//! ```
//!
//! Mismo patrón que [`crate::eq_presets`] sobre [`crate::rhythm_library`]:
//! escritura atómica con comprobación de espacio y lectura tolerante (un JSON
//! roto se salta). Un pack guarda sus items dentro para ser autosuficiente.
//! No va en la sesión ni en `AppSettings` (los ajustes se publican al remote).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use libretracks_core::cue_library::{CueItem, CuePack};
use serde::{Deserialize, Serialize};

use crate::rhythm_library::{delete_entry, is_safe_entry_id, read_entries, write_entry};
use crate::ProjectError;

/// Lo que ve la interfaz: items sueltos y packs, ordenados por nombre.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CueLibraryData {
    pub items: Vec<CueItem>,
    pub packs: Vec<CuePack>,
}

/// A qué se refiere un id de la biblioteca.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CueEntryKind {
    Item,
    Pack,
}

#[derive(Debug, Clone)]
pub struct CueLibrary {
    root: PathBuf,
}

impl CueLibrary {
    /// `root` = `<app_local_data>/cue-library`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn items_dir(&self) -> PathBuf {
        self.root.join("items")
    }

    pub fn packs_dir(&self) -> PathBuf {
        self.root.join("packs")
    }

    pub fn list(&self) -> Result<CueLibraryData, ProjectError> {
        let mut items: Vec<CueItem> = read_entries(&self.items_dir())?;
        items.retain(|item| is_safe_entry_id(&item.id));
        items.sort_by_key(|item| (item.group.to_lowercase(), item.name.to_lowercase()));
        let mut packs: Vec<CuePack> = read_entries(&self.packs_dir())?;
        packs.retain(|pack| is_safe_entry_id(&pack.id));
        packs.sort_by_key(|pack| pack.name.to_lowercase());
        Ok(CueLibraryData { items, packs })
    }

    /// Crea (id vacío) o sustituye un item suelto. Devuelve lo que queda en disco.
    pub fn save_item(&self, mut item: CueItem) -> Result<CueItem, ProjectError> {
        if item.id.trim().is_empty() {
            item.id = new_entry_id("item");
        }
        item.name = clean_name(&item.name, "Cue");
        write_entry(&self.items_dir(), &item.id, &item)?;
        Ok(item)
    }

    /// Crea (id vacío) o sustituye un pack con sus items dentro.
    pub fn save_pack(&self, mut pack: CuePack) -> Result<CuePack, ProjectError> {
        if pack.id.trim().is_empty() {
            pack.id = new_entry_id("pack");
        }
        pack.name = clean_name(&pack.name, "Pack");
        write_entry(&self.packs_dir(), &pack.id, &pack)?;
        Ok(pack)
    }

    /// Nombre, grupo y color de un item. `None` deja el campo como está; un
    /// color vacío lo quita. En un pack solo cuenta el nombre.
    pub fn update_meta(
        &self,
        kind: CueEntryKind,
        id: &str,
        name: Option<&str>,
        group: Option<&str>,
        color: Option<&str>,
    ) -> Result<(), ProjectError> {
        match kind {
            CueEntryKind::Item => {
                let mut item = self.read_item(id)?;
                if let Some(name) = name {
                    item.name = clean_name(name, &item.name);
                }
                if let Some(group) = group {
                    item.group = group.trim().to_string();
                }
                if let Some(color) = color {
                    item.color = Some(color.trim().to_string()).filter(|c| !c.is_empty());
                }
                self.save_item(item)?;
            }
            CueEntryKind::Pack => {
                let mut pack = self.read_pack(id)?;
                if let Some(name) = name {
                    pack.name = clean_name(name, &pack.name);
                }
                self.save_pack(pack)?;
            }
        }
        Ok(())
    }

    /// Copia con id nuevo y el mismo contenido. Devuelve el id de la copia.
    pub fn duplicate(&self, kind: CueEntryKind, id: &str) -> Result<String, ProjectError> {
        match kind {
            CueEntryKind::Item => {
                let mut item = self.read_item(id)?;
                item.id = new_entry_id("item");
                item.name = format!("{} (copia)", item.name);
                Ok(self.save_item(item)?.id)
            }
            CueEntryKind::Pack => {
                let mut pack = self.read_pack(id)?;
                pack.id = new_entry_id("pack");
                pack.name = format!("{} (copia)", pack.name);
                Ok(self.save_pack(pack)?.id)
            }
        }
    }

    /// Borrar lo que no existe no falla.
    pub fn delete(&self, kind: CueEntryKind, id: &str) -> Result<(), ProjectError> {
        match kind {
            CueEntryKind::Item => delete_entry(&self.items_dir(), id),
            CueEntryKind::Pack => delete_entry(&self.packs_dir(), id),
        }
    }

    fn read_item(&self, id: &str) -> Result<CueItem, ProjectError> {
        read_one(&self.items_dir(), id)
    }

    fn read_pack(&self, id: &str) -> Result<CuePack, ProjectError> {
        read_one(&self.packs_dir(), id)
    }
}

fn read_one<T: serde::de::DeserializeOwned>(dir: &Path, id: &str) -> Result<T, ProjectError> {
    if !is_safe_entry_id(id) {
        return Err(ProjectError::InvalidFileName(PathBuf::from(id)));
    }
    let bytes = std::fs::read(dir.join(format!("{id}.json")))?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn clean_name(name: &str, fallback: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        fallback.to_string()
    } else {
        name.to_string()
    }
}

/// Id nuevo para un item o un pack de la biblioteca. Único aunque se pidan
/// varios en el mismo instante (el contador).
pub fn new_entry_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:x}-{n:x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use libretracks_core::cue_library::{CueBody, MusicalTime, PortableMidiEvent, PortableMidiKind};
    use std::fs;

    fn item(id: &str, name: &str, group: &str) -> CueItem {
        CueItem {
            id: id.into(),
            name: name.into(),
            group: group.into(),
            color: None,
            body: CueBody::Midi {
                events: vec![PortableMidiEvent {
                    at: MusicalTime::Quarters { count: 0.0 },
                    channel: None,
                    kind: PortableMidiKind::ProgramChange { program: 3 },
                }],
                lead: None,
            },
            destination: None,
        }
    }

    fn library() -> (tempfile::TempDir, CueLibrary) {
        let dir = tempfile::tempdir().unwrap();
        let lib = CueLibrary::new(dir.path().join("cue-library"));
        (dir, lib)
    }

    #[test]
    fn item_and_pack_round_trip_sorted() {
        let (_dir, lib) = library();
        assert_eq!(lib.list().unwrap(), CueLibraryData::default());

        lib.save_item(item("b", "Zeta", "Luces")).unwrap();
        lib.save_item(item("a", "alfa", "Luces")).unwrap();
        lib.save_item(item("c", "Mi cue", "")).unwrap();
        let mut pack = CuePack::new("p1", "Pack ProPresenter");
        pack.items.push(item("pi", "Siguiente", "PP"));
        lib.save_pack(pack.clone()).unwrap();

        let data = lib.list().unwrap();
        let ids: Vec<&str> = data.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["c", "a", "b"], "por grupo y nombre sin mayúsculas");
        assert_eq!(data.packs, vec![pack]);

        // Guardar con el mismo id sustituye; sin id crea uno nuevo.
        lib.save_item(item("a", "alfa 2", "Luces")).unwrap();
        assert_eq!(lib.list().unwrap().items.len(), 3);
        let created = lib.save_item(item("", "Nuevo", "")).unwrap();
        assert!(is_safe_entry_id(&created.id) && created.id.starts_with("item-"));
        assert_eq!(lib.list().unwrap().items.len(), 4);
    }

    #[test]
    fn rename_regroup_duplicate_and_delete() {
        let (_dir, lib) = library();
        lib.save_item(item("a", "Uno", "G1")).unwrap();
        lib.update_meta(CueEntryKind::Item, "a", Some("  Dos "), Some("G2"), Some("#fff"))
            .unwrap();
        let saved = lib.list().unwrap().items.remove(0);
        assert_eq!((saved.name.as_str(), saved.group.as_str()), ("Dos", "G2"));
        assert_eq!(saved.color.as_deref(), Some("#fff"));
        lib.update_meta(CueEntryKind::Item, "a", None, None, Some("")).unwrap();
        assert!(lib.list().unwrap().items[0].color.is_none());

        let copy_id = lib.duplicate(CueEntryKind::Item, "a").unwrap();
        assert_ne!(copy_id, "a");
        let data = lib.list().unwrap();
        assert_eq!(data.items.len(), 2);
        let copy = data.items.iter().find(|i| i.id == copy_id).unwrap();
        let original = data.items.iter().find(|i| i.id == "a").unwrap();
        assert_eq!(copy.body, original.body, "mismo contenido");
        assert_eq!(copy.name, "Dos (copia)");

        let pack_id = lib.save_pack(CuePack::new("", "Mi pack")).unwrap().id;
        lib.update_meta(CueEntryKind::Pack, &pack_id, Some("Otro"), None, None).unwrap();
        let dup = lib.duplicate(CueEntryKind::Pack, &pack_id).unwrap();
        assert_eq!(lib.list().unwrap().packs.len(), 2);
        lib.delete(CueEntryKind::Pack, &dup).unwrap();
        lib.delete(CueEntryKind::Pack, &dup).unwrap();
        lib.delete(CueEntryKind::Item, &copy_id).unwrap();
        let data = lib.list().unwrap();
        assert_eq!((data.items.len(), data.packs.len()), (1, 1));
        // Sin temporales olvidados.
        let leftovers: Vec<_> = fs::read_dir(lib.items_dir())
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) != Some("json"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn unsafe_ids_are_rejected_and_broken_json_is_skipped() {
        let (_dir, lib) = library();
        for bad in ["../x", "a/b", "..", "c:evil"] {
            assert!(
                matches!(lib.save_item(item(bad, "X", "")), Err(ProjectError::InvalidFileName(_))),
                "{bad}"
            );
            assert!(matches!(
                lib.save_pack(CuePack::new(bad, "X")),
                Err(ProjectError::InvalidFileName(_))
            ));
            assert!(lib.update_meta(CueEntryKind::Item, bad, Some("x"), None, None).is_err());
            assert!(lib.duplicate(CueEntryKind::Pack, bad).is_err());
            assert!(lib.delete(CueEntryKind::Item, bad).is_err());
        }
        lib.save_item(item("ok", "Ok", "")).unwrap();
        fs::write(lib.items_dir().join("broken.json"), b"{nope").unwrap();
        let data = lib.list().unwrap();
        assert_eq!(data.items.len(), 1, "el JSON roto no rompe la lista");
    }

    #[test]
    fn a_full_disk_is_insufficient_space_and_leaves_nothing_behind() {
        // La mitad pura de ensure_free_space: lo que ve la escritura con el
        // volumen lleno (mismo test que la biblioteca de ritmos).
        let err =
            crate::disk_space::check_free_space(10_000, crate::rhythm_library::LIBRARY_HEADROOM_BYTES, 1_000)
                .unwrap_err();
        assert!(matches!(err, ProjectError::InsufficientSpace { .. }));
        // La comprobación va ANTES de escribir: write_json la llama y solo
        // después hace write_file_atomically, que va por temporal + renombrado.
        // Con un directorio imposible de crear no queda nada a medias.
        let (dir, lib) = library();
        let blocker = dir.path().join("cue-library");
        fs::write(&blocker, b"un fichero donde ira la carpeta").unwrap();
        assert!(lib.save_item(item("a", "A", "")).is_err());
        assert!(blocker.is_file(), "no se creó nada nuevo");
    }

    #[test]
    fn new_ids_are_unique_and_safe() {
        let ids: Vec<String> = (0..50).map(|_| new_entry_id("item")).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len());
        assert!(ids.iter().all(|id| is_safe_entry_id(id)));
    }
}
