//! Libro de crossfades (plan crossfade, paso 10, D13).
//!
//! Una versión vieja de la app abre una sesión con crossfades (ignora
//! `crossfadeSeconds`: las canciones suenan seguidas) y, si la guarda, el campo
//! desaparece. Para que el dato no se pierda en silencio, cada guardado de esta
//! versión escribe junto al `.ltsession` un `<nombre>.ltcrossfade.json` que una
//! versión vieja ni lee ni toca. Al cargar, si faltan campos y el libro tiene
//! uniones que siguen siendo válidas, se restauran.
//!
//! El libro NUNCA manda sobre el `.ltsession`: solo rellena lo que falta.

use std::fs;
use std::path::{Path, PathBuf};

use libretracks_core::crossfade::{
    seconds_to_grid_frames, MAX_CROSSFADE_SECONDS, MIN_CROSSFADE_SECONDS,
};
use libretracks_core::medley::{flows_into_next, normalized_medley_name};
use libretracks_core::Song;
use serde::{Deserialize, Serialize};

/// Versión del formato del libro. Un libro de una versión futura se ignora y no
/// se sobrescribe.
pub const CROSSFADE_BOOK_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossfadeBook {
    pub version: u32,
    pub entries: Vec<CrossfadeBookEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossfadeBookEntry {
    /// La región entrante (la que lleva `crossfade_seconds`).
    pub region_id: String,
    pub seconds: f64,
    /// La saliente: la región anterior en el momento de guardar.
    pub prev_region_id: String,
    /// Firma de la disposición de las dos regiones (ids, duraciones y medley).
    pub signature: String,
    /// Forma del crossfade (plan `crossfade-shape`). Ausente = por defecto; un
    /// libro de antes sigue cargando. No sube `CROSSFADE_BOOK_VERSION`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<libretracks_core::crossfade_shape::CrossfadeShape>,
}

/// Una unión restaurada o descartada, para avisar al usuario (paso 09).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossfadeJunction {
    pub incoming_region_id: String,
    pub incoming_name: String,
    pub outgoing_name: String,
    pub seconds: f64,
}

/// Resultado de abrir una sesión: qué crossfades se recuperaron del libro y
/// cuáles no pudieron recuperarse.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossfadeRecovery {
    pub recovered: Vec<CrossfadeJunction>,
    pub dropped: Vec<CrossfadeJunction>,
}

impl CrossfadeRecovery {
    pub fn is_empty(&self) -> bool {
        self.recovered.is_empty() && self.dropped.is_empty()
    }
}

/// `<carpeta>/<nombre>.ltcrossfade.json` junto a `<nombre>.ltsession`.
pub fn book_path(song_file: &Path) -> PathBuf {
    song_file.with_extension("ltcrossfade.json")
}

fn region_length_frames(region: &libretracks_core::SongRegion) -> i64 {
    seconds_to_grid_frames(region.end_seconds - region.start_seconds)
}

fn signature(prev: &libretracks_core::SongRegion, region: &libretracks_core::SongRegion) -> String {
    format!(
        "{}:{}|{}:{}|{}",
        prev.id,
        region_length_frames(prev),
        region.id,
        region_length_frames(region),
        normalized_medley_name(region.medley.as_deref()).unwrap_or_default(),
    )
}

/// El libro de una sesión (forma de trabajo o de fichero: solo mira ids,
/// duraciones y `crossfade_seconds`).
pub fn book_from_song(song: &Song) -> CrossfadeBook {
    let mut order: Vec<&libretracks_core::SongRegion> = song.regions.iter().collect();
    order.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    let mut entries = Vec::new();
    for pair in order.windows(2) {
        let (prev, region) = (pair[0], pair[1]);
        let Some(seconds) = region.crossfade_seconds.filter(|n| n.is_finite() && *n > 0.0) else {
            continue;
        };
        entries.push(CrossfadeBookEntry {
            region_id: region.id.clone(),
            seconds,
            prev_region_id: prev.id.clone(),
            signature: signature(prev, region),
            shape: region.crossfade_shape,
        });
    }
    CrossfadeBook { version: CROSSFADE_BOOK_VERSION, entries }
}

/// Lee el libro; `None` si no existe, está corrupto o es de una versión futura
/// (se ignora sin error: nunca impide abrir la sesión).
pub fn read_book(song_file: &Path) -> Option<CrossfadeBook> {
    let text = fs::read_to_string(book_path(song_file)).ok()?;
    let book: CrossfadeBook = serde_json::from_str(&text).ok()?;
    (book.version <= CROSSFADE_BOOK_VERSION).then_some(book)
}

/// Escribe el libro de forma atómica. Sin crossfades solo lo reescribe si ya
/// existía (para que no resuciten uniones quitadas); no crea ficheros de más.
/// Un libro de una versión futura no se toca. Es una defensa: un fallo aquí no
/// debe impedir guardar la sesión, por eso devuelve el error y quien llama
/// decide.
pub fn write_book(song_file: &Path, song: &Song) -> std::io::Result<()> {
    let path = book_path(song_file);
    let book = book_from_song(song);
    if let Ok(existing) = fs::read_to_string(&path) {
        if let Ok(old) = serde_json::from_str::<serde_json::Value>(&existing) {
            let version = old.get("version").and_then(|v| v.as_u64()).unwrap_or(0);
            if version > u64::from(CROSSFADE_BOOK_VERSION) {
                return Ok(());
            }
        }
    } else if book.entries.is_empty() {
        return Ok(());
    }
    let json = serde_json::to_string_pretty(&book)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    crate::atomic_write::write_file_atomically(&path, json.as_bytes())
}

fn junction(
    song: &Song,
    entry: &CrossfadeBookEntry,
) -> CrossfadeJunction {
    let name = |id: &str| {
        song.regions
            .iter()
            .find(|region| region.id == id)
            .map(|region| region.name.clone())
            .unwrap_or_else(|| id.to_string())
    };
    CrossfadeJunction {
        incoming_region_id: entry.region_id.clone(),
        incoming_name: name(&entry.region_id),
        outgoing_name: name(&entry.prev_region_id),
        seconds: entry.seconds,
    }
}

/// Restaura de `book` los crossfades que faltan en `song` (FORMA DE FICHERO,
/// antes de expandir). Una unión se restaura solo si su región existe sin
/// `crossfade_seconds`, la anterior sigue siendo la misma, las dos siguen en el
/// mismo medley, su disposición no cambió y D2 se cumple. El resto se descarta
/// y se informa.
pub fn recover_from_book(song: &mut Song, book: &CrossfadeBook) -> CrossfadeRecovery {
    let mut report = CrossfadeRecovery::default();
    for entry in &book.entries {
        let Some(index) = song.regions.iter().position(|region| region.id == entry.region_id)
        else {
            report.dropped.push(junction(song, entry));
            continue;
        };
        if song.regions[index].crossfade_seconds.is_some() {
            continue; // el .ltsession manda
        }
        let mut order: Vec<usize> = (0..song.regions.len()).collect();
        order.sort_by(|a, b| song.regions[*a].start_seconds.total_cmp(&song.regions[*b].start_seconds));
        let position = order.iter().position(|i| *i == index).unwrap_or(0);
        let fits = position
            .checked_sub(1)
            .map(|p| order[p])
            .filter(|prev| song.regions[*prev].id == entry.prev_region_id)
            .is_some_and(|prev| {
                let (prev, region) = (&song.regions[prev], &song.regions[index]);
                let shortest = (prev.end_seconds - prev.start_seconds)
                    .min(region.end_seconds - region.start_seconds);
                flows_into_next(song, prev)
                    && signature(prev, region) == entry.signature
                    && entry.seconds.is_finite()
                    && entry.seconds >= MIN_CROSSFADE_SECONDS
                    && entry.seconds <= MAX_CROSSFADE_SECONDS.min(0.5 * shortest)
            });
        if fits {
            report.recovered.push(junction(song, entry));
            song.regions[index].crossfade_seconds = Some(entry.seconds);
            song.regions[index].crossfade_shape = entry.shape;
        } else {
            report.dropped.push(junction(song, entry));
        }
    }
    report
}

#[cfg(test)]
#[path = "crossfade_book_tests.rs"]
mod tests;
