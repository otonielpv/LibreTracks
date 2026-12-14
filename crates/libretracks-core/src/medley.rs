//! Medleys: canciones seguidas que suenan de corrido.
//!
//! Un medley no es una estructura aparte: es el nombre que llevan varias
//! canciones SEGUIDAS (`SongRegion::medley`). Cada canción conserva lo suyo
//! (tempo, compás, nota, arreglos, mezcla) y la única regla nueva es que,
//! dentro del medley, el final de una canción no para la reproducción («pausa
//! al final de la canción» ni el vamp entre canciones): sigue la siguiente.

use crate::model::{Clip, Song, SongRegion};

/// Nombre de medley normalizado: sin espacios sobrantes; vacío = ninguno.
pub fn normalized_medley_name(name: Option<&str>) -> Option<String> {
    name.map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

/// La canción que empieza después de `region` (la siguiente de la lista).
pub fn next_region<'a>(song: &'a Song, region: &SongRegion) -> Option<&'a SongRegion> {
    song.regions
        .iter()
        .filter(|other| other.id != region.id && other.start_seconds > region.start_seconds)
        .min_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds))
}

/// `true` si `region` sigue de corrido en la siguiente: las dos son del mismo
/// medley.
pub fn flows_into_next(song: &Song, region: &SongRegion) -> bool {
    let Some(own) = normalized_medley_name(region.medley.as_deref()) else {
        return false;
    };
    next_region(song, region)
        .and_then(|next| normalized_medley_name(next.medley.as_deref()))
        .is_some_and(|next| next == own)
}

/// La ventana de crossfade entre `previous` y `next`, `(inicio, fin)` en
/// segundos de la forma de trabajo: de donde empieza la entrante a donde acaba
/// la saliente. `None` si `next` no tiene crossfade o no se solapan.
pub fn crossfade_window(previous: &SongRegion, next: &SongRegion) -> Option<(f64, f64)> {
    next.crossfade_seconds.filter(|n| n.is_finite() && *n > 0.0)?;
    (next.start_seconds < previous.end_seconds).then_some((next.start_seconds, previous.end_seconds))
}

/// De qué canción es un clip, con un aviso. Es la ÚNICA función de dueño del
/// lado Rust (R1): el dueño explícito (`Clip::owner_region_id`) si existe y
/// apunta a una región real; si no, la posicional: la región que empieza más
/// tarde sin pasarse del inicio del clip (dentro de una ventana, la entrante).
/// El `bool` es `true` cuando el dueño explícito apuntaba a una región que ya
/// no existe (se cae a la posicional y quien llama puede avisar).
pub fn clip_owner_checked<'a>(song: &'a Song, clip: &Clip) -> (Option<&'a SongRegion>, bool) {
    let mut stale = false;
    if let Some(id) = clip.owner_region_id.as_deref() {
        if let Some(region) = song.regions.iter().find(|region| region.id == id) {
            return (Some(region), false);
        }
        stale = true;
    }
    let start = clip.timeline_start_seconds;
    let positional = song
        .regions
        .iter()
        .filter(|region| region.start_seconds <= start + 1e-9 && start < region.end_seconds)
        .max_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    (positional, stale)
}

/// [`clip_owner_checked`] sin el aviso.
pub fn clip_owner<'a>(song: &'a Song, clip: &Clip) -> Option<&'a SongRegion> {
    clip_owner_checked(song, clip).0
}

/// Los medleys de la canción, en orden: cada uno con los ids de sus canciones
/// seguidas. Una canción con nombre de medley pero sola (sus vecinas no lo
/// comparten) no forma medley.
pub fn medley_groups(song: &Song) -> Vec<(String, Vec<String>)> {
    let mut regions: Vec<&SongRegion> = song.regions.iter().collect();
    regions.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut previous: Option<String> = None;
    for region in regions {
        let name = normalized_medley_name(region.medley.as_deref());
        match (&name, &previous) {
            (Some(name), Some(prev)) if name == prev => {
                if let Some(group) = groups.last_mut() {
                    group.1.push(region.id.clone());
                }
            }
            (Some(name), _) => groups.push((name.clone(), vec![region.id.clone()])),
            _ => {}
        }
        previous = name;
    }
    groups.retain(|(_, ids)| ids.len() > 1);
    groups
}

#[cfg(test)]
#[path = "medley_tests.rs"]
mod tests;
