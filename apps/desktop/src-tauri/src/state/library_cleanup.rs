//! «Limpiar datos de la sesión»: el audio de la biblioteca que ninguna canción
//! usa. Borrarlo libera disco y aligera el `.ltset` al exportar.
//!
//! «Sin usar» es prudente: tampoco cuenta lo que se puede recuperar con
//! deshacer/rehacer (si no, deshacer devolvería clips sin audio), ni los
//! vídeos (en el móvil el audio de un vídeo es el propio vídeo). Cada borrado
//! pasa por `delete_library_asset`, con sus mismas protecciones.

use std::collections::HashSet;

use serde::Serialize;

use crate::infra::error::DesktopError;

use super::library::{library_file_identity, list_library_assets};
use super::{resolve_audio_file_path, DesktopSession};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UnusedLibraryAsset {
    pub file_path: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryCleanupResult {
    pub deleted: usize,
    pub freed_bytes: u64,
}

impl DesktopSession {
    /// El audio de la biblioteca que no usa ningún clip, ni ahora ni en el
    /// historial de deshacer/rehacer.
    pub fn unused_library_assets(&self) -> Result<Vec<UnusedLibraryAsset>, DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let song = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let in_use: HashSet<String> = std::iter::once(song)
            .chain(self.undo_stack.iter().map(|entry| &entry.song))
            .chain(self.redo_stack.iter().map(|entry| &entry.song))
            .flat_map(song_audio_paths)
            .map(|path| library_file_identity(&song_dir, path))
            .collect();
        let videos: HashSet<String> = super::video_library::read_video_entries(&song_dir)
            .unwrap_or_default()
            .iter()
            .map(|entry| library_file_identity(&song_dir, &entry.file_path))
            .collect();
        Ok(list_library_assets(&song_dir, Some(song))?
            .into_iter()
            .filter(|asset| {
                let identity = library_file_identity(&song_dir, &asset.file_path);
                !in_use.contains(&identity) && !videos.contains(&identity)
            })
            .map(|asset| {
                let size_bytes = std::fs::metadata(resolve_audio_file_path(&song_dir, &asset.file_path))
                    .map(|meta| meta.len())
                    .unwrap_or(0);
                UnusedLibraryAsset {
                    file_path: asset.file_path,
                    size_bytes,
                }
            })
            .collect())
    }

    /// Borra de la biblioteca (y del disco, si son de la sesión) los que de
    /// `file_paths` siguen sin usarse. Lo que haya pasado a usarse entretanto
    /// se deja.
    pub fn delete_unused_library_assets(
        &mut self,
        file_paths: &[String],
    ) -> Result<LibraryCleanupResult, DesktopError> {
        let unused = self.unused_library_assets()?;
        let mut result = LibraryCleanupResult {
            deleted: 0,
            freed_bytes: 0,
        };
        for asset in unused
            .into_iter()
            .filter(|asset| file_paths.contains(&asset.file_path))
        {
            let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
            let path = resolve_audio_file_path(&song_dir, &asset.file_path);
            let existed = path.exists();
            self.delete_library_asset(&asset.file_path)?;
            result.deleted += 1;
            if existed && !path.exists() {
                result.freed_bytes += asset.size_bytes;
            }
        }
        Ok(result)
    }
}

/// Todo el audio que una canción puede volver a poner en el timeline: sus
/// clips y los guardados en el original de cada arreglo y en los bloques
/// editados (volver al original o cambiar de arreglo los recupera).
fn song_audio_paths(song: &libretracks_core::Song) -> Vec<&str> {
    let mut paths: Vec<&str> = song.clips.iter().map(|clip| clip.file_path.as_str()).collect();
    for structure in song.regions.iter().filter_map(|region| region.structure.as_ref()) {
        paths.extend(structure.original.clips.iter().map(|clip| clip.file_path.as_str()));
        for arrangement in &structure.arrangements {
            for content in arrangement.blocks.iter().filter_map(|block| block.content.as_ref()) {
                paths.extend(content.clips.iter().map(|clip| clip.file_path.as_str()));
            }
        }
    }
    paths
}

#[cfg(test)]
#[path = "library_cleanup_tests.rs"]
mod tests;
