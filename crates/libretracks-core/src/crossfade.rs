//! Crossfade real entre canciones de un medley (plan `crossfade`, paso 02).
//!
//! La sesión tiene DOS formas (D1):
//!
//! - **Fichero**: las regiones nunca se solapan. La entrante empieza donde
//!   acaba la saliente (un medley gapless normal) y lleva
//!   `SongRegion::crossfade_seconds`. Una versión vieja ignora el campo y abre
//!   las canciones seguidas, sin crossfade.
//! - **Trabajo** (memoria, motor, editores, UI): la entrante empieza `N`
//!   segundos antes, con las regiones solapadas.
//!
//! [`expand_crossfades`] pasa de fichero a trabajo (al cargar o importar) y
//! [`collapse_crossfades`] de trabajo a fichero (en TODA serialización). Las
//! dos usan la misma primitiva, [`shift_timeline_from`].
//!
//! # Cuadrícula de fotogramas
//!
//! Todo desplazamiento se hace sobre una cuadrícula de [`GRID_RATE`] Hz (R10):
//! cada posición movida pasa a fotogramas enteros, se desplaza en fotogramas y
//! vuelve a segundos. Así `collapse(expand(x))` devuelve las mismas posiciones
//! y repetir el desplazamiento nunca acumula deriva de coma flotante. Lo que
//! NO se mueve no se toca (una sesión sin crossfade sale idéntica byte a byte).
//! La cuadrícula es la del formato, no la del dispositivo de audio.
//!
//! Lo posicionado fuera de `Song` (cues y automatizaciones de la sesión) lo
//! mueve quien llama, con el mismo `delta_frames` (ver el paso 03).

use crate::medley::{flows_into_next, next_region};
use crate::model::{Clip, Marker, Song};

/// Frecuencia de la cuadrícula de desplazamiento, en Hz.
pub const GRID_RATE: f64 = 48_000.0;
/// Duración mínima y máxima de un crossfade (D2), en segundos.
pub const MIN_CROSSFADE_SECONDS: f64 = 0.5;
pub const MAX_CROSSFADE_SECONDS: f64 = 30.0;
/// Margen para decidir si algo está «en o después» del ancla: medio fotograma.
const ANCHOR_EPS: f64 = 0.5 / GRID_RATE;

/// Segundos → fotogramas de la cuadrícula.
pub fn seconds_to_grid_frames(seconds: f64) -> i64 {
    (seconds * GRID_RATE).round() as i64
}

/// Fotogramas de la cuadrícula → segundos.
pub fn grid_frames_to_seconds(frames: i64) -> f64 {
    frames as f64 / GRID_RATE
}

fn shifted(seconds: f64, delta_frames: i64) -> f64 {
    grid_frames_to_seconds(seconds_to_grid_frames(seconds) + delta_frames).max(0.0)
}

/// Mueve `delta_frames` TODO lo posicionado en la línea de tiempo que empieza
/// en `anchor_seconds` o después: regiones, clips de audio, vídeo y MIDI,
/// marcas de tempo, de compás y de sección. `keep` decide qué clips de audio
/// se quedan donde están aunque estén después del ancla (los de la saliente
/// dentro de una ventana, al colapsar). Los cambios de nota van relativos a su
/// región y se mueven con ella; las marcas de la ventana pertenecen a la
/// entrante (D9).
pub fn shift_timeline_from(
    song: &mut Song,
    anchor_seconds: f64,
    delta_frames: i64,
    keep: &dyn Fn(&Clip) -> bool,
    keep_marker: &dyn Fn(&Marker) -> bool,
) {
    if delta_frames == 0 {
        return;
    }
    let from_anchor = |seconds: f64| seconds >= anchor_seconds - ANCHOR_EPS;
    for region in &mut song.regions {
        if from_anchor(region.start_seconds) {
            region.start_seconds = shifted(region.start_seconds, delta_frames);
            region.end_seconds = shifted(region.end_seconds, delta_frames);
        }
    }
    for clip in &mut song.clips {
        if from_anchor(clip.timeline_start_seconds) && !keep(clip) {
            clip.timeline_start_seconds = shifted(clip.timeline_start_seconds, delta_frames);
        }
    }
    for clip in &mut song.video_clips {
        if from_anchor(clip.timeline_start_seconds) {
            clip.timeline_start_seconds = shifted(clip.timeline_start_seconds, delta_frames);
        }
    }
    for clip in &mut song.midi_clips {
        if from_anchor(clip.timeline_start_seconds) {
            clip.timeline_start_seconds = shifted(clip.timeline_start_seconds, delta_frames);
        }
    }
    for marker in &mut song.tempo_markers {
        if from_anchor(marker.start_seconds) {
            marker.start_seconds = shifted(marker.start_seconds, delta_frames);
        }
    }
    for marker in &mut song.time_signature_markers {
        if from_anchor(marker.start_seconds) {
            marker.start_seconds = shifted(marker.start_seconds, delta_frames);
        }
    }
    for marker in &mut song.section_markers {
        if from_anchor(marker.start_seconds) && !keep_marker(marker) {
            marker.start_seconds = shifted(marker.start_seconds, delta_frames);
        }
    }
    trim_clip_rounding_overshoot(song);
}

/// Mover redondea el inicio de los clips y los dos extremos de las regiones a
/// la cuadrícula, pero no la duración de los clips: un clip que llegaba justo
/// al final de su canción puede acabar hasta un par de fotogramas (~40 µs)
/// pasado el final, y el validador estricto lo rechaza («un clip no puede
/// atravesar el límite entre dos canciones»). Se recorta ese sobrante, nunca
/// más de `MAX_ROUNDING_FRAMES`.
fn trim_clip_rounding_overshoot(song: &mut Song) {
    const MAX_ROUNDING_FRAMES: f64 = 2.0;
    let tolerance = MAX_ROUNDING_FRAMES / GRID_RATE;
    let regions: Vec<(f64, f64)> =
        song.regions.iter().map(|r| (r.start_seconds, r.end_seconds)).collect();
    for clip in &mut song.clips {
        let start = clip.timeline_start_seconds;
        let end = start + clip.duration_seconds;
        let overshoot = regions
            .iter()
            .filter(|(from, to)| start >= *from && start < *to)
            .map(|(_, to)| end - to)
            .fold(f64::INFINITY, f64::min);
        if overshoot > 1e-9 && overshoot <= tolerance {
            clip.duration_seconds -= overshoot;
            continue;
        }
        // El inverso: el inicio del clip se redondeó hasta un par de
        // fotogramas ANTES del inicio de su canción (cuyo extremo no se movió
        // por la cuadrícula) y cae en la cola de la anterior. Se lleva al
        // inicio de su canción, conservando el final.
        let start = clip.timeline_start_seconds;
        let end = start + clip.duration_seconds;
        let Some(&(_, previous_end)) = regions.iter().find(|(from, to)| start >= *from && start < *to)
        else {
            continue;
        };
        if previous_end - start > tolerance || end <= previous_end + 1e-6 {
            continue;
        }
        if let Some(&(next_start, _)) = regions
            .iter()
            .filter(|(from, _)| *from > start && *from - start <= tolerance)
            .min_by(|a, b| a.0.total_cmp(&b.0))
        {
            clip.duration_seconds -= next_start - start;
            clip.timeline_start_seconds = next_start;
        }
    }
}

/// Un crossfade con su unión resuelta: la entrante, la saliente y los
/// fotogramas de la ventana.
struct Junction {
    incoming_id: String,
    outgoing_id: String,
    frames: i64,
}

/// Las regiones con `crossfade_seconds` válido (> 0) y una saliente de su
/// medley, en orden de aparición. Las que no cumplen se ignoran: sin medley no
/// hay crossfade (D2).
fn junctions(song: &Song) -> Vec<Junction> {
    let mut order: Vec<&crate::model::SongRegion> = song.regions.iter().collect();
    order.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    let mut result = Vec::new();
    for pair in order.windows(2) {
        let (outgoing, incoming) = (pair[0], pair[1]);
        let Some(seconds) = incoming.crossfade_seconds.filter(|n| n.is_finite() && *n > 0.0)
        else {
            continue;
        };
        if !flows_into_next(song, outgoing) {
            continue;
        }
        let frames = seconds_to_grid_frames(seconds);
        if frames > 0 {
            result.push(Junction {
                incoming_id: incoming.id.clone(),
                outgoing_id: outgoing.id.clone(),
                frames,
            });
        }
    }
    result
}

/// Forma de fichero → forma de trabajo: por cada región con
/// `crossfade_seconds`, mueve la entrante y todo lo posterior `−N` y fija
/// `owner_region_id` de los clips que caen en la ventana (D4).
pub fn expand_crossfades(song: &mut Song) {
    for junction in junctions(song) {
        let Some(anchor) = song
            .regions
            .iter()
            .find(|region| region.id == junction.incoming_id)
            .map(|region| region.start_seconds)
        else {
            continue;
        };
        // Ya solapada (forma de trabajo): expandir dos veces no la mueve.
        let already_overlapping = song
            .regions
            .iter()
            .find(|region| region.id == junction.outgoing_id)
            .is_some_and(|outgoing| anchor < outgoing.end_seconds - ANCHOR_EPS);
        if already_overlapping {
            continue;
        }
        // Antes de mover: los clips de la saliente quedan por debajo del
        // ancla; los de la entrante y lo posterior, en o por encima.
        let incoming_clips: Vec<String> = song
            .clips
            .iter()
            .filter(|clip| clip.timeline_start_seconds >= anchor - ANCHOR_EPS)
            .map(|clip| clip.id.clone())
            .collect();
        let outgoing_clips: Vec<String> = song
            .clips
            .iter()
            .filter(|clip| clip.timeline_start_seconds < anchor - ANCHOR_EPS)
            .map(|clip| clip.id.clone())
            .collect();
        // Las marcas, igual: las de la saliente quedan por debajo del ancla.
        let incoming_markers: Vec<String> = song
            .section_markers
            .iter()
            .filter(|marker| marker.start_seconds >= anchor - ANCHOR_EPS)
            .map(|marker| marker.id.clone())
            .collect();
        shift_timeline_from(song, anchor, -junction.frames, &|_| false, &|_| false);
        let Some(window) = song
            .regions
            .iter()
            .find(|region| region.id == junction.incoming_id)
            .zip(song.regions.iter().find(|region| region.id == junction.outgoing_id))
            .map(|(incoming, outgoing)| (incoming.start_seconds, outgoing.end_seconds))
        else {
            continue;
        };
        for marker in &mut song.section_markers {
            let start = marker.start_seconds;
            if start < window.0 - ANCHOR_EPS || start >= window.1 - ANCHOR_EPS {
                continue;
            }
            marker.owner_region_id = Some(if incoming_markers.contains(&marker.id) {
                junction.incoming_id.clone()
            } else {
                junction.outgoing_id.clone()
            });
        }
        for clip in &mut song.clips {
            let start = clip.timeline_start_seconds;
            if start < window.0 - ANCHOR_EPS || start >= window.1 - ANCHOR_EPS {
                continue;
            }
            if incoming_clips.contains(&clip.id) {
                clip.owner_region_id = Some(junction.incoming_id.clone());
            } else if outgoing_clips.contains(&clip.id) {
                clip.owner_region_id = Some(junction.outgoing_id.clone());
            }
        }
    }
}

/// Trabajo → fichero: la inversa de [`expand_crossfades`]. Mueve `+N` la
/// entrante y todo lo posterior, salvo los clips de la saliente que empiezan
/// dentro de la ventana (por eso hace falta el dueño). El resultado no lleva
/// `owner_region_id` y es lo ÚNICO que se escribe en un fichero, un paquete o
/// un envío al respaldo (R9).
pub fn collapse_crossfades(song: &Song) -> Song {
    let mut out = song.clone();
    // De la última unión a la primera: deshace las uniones en el orden inverso
    // a como las hizo `expand`.
    let mut list = overlapping_junctions(&out);
    list.reverse();
    for (incoming_id, outgoing_id, frames) in list {
        let Some(anchor) = out
            .regions
            .iter()
            .find(|region| region.id == incoming_id)
            .map(|region| region.start_seconds)
        else {
            continue;
        };
        let outgoing_end = out
            .regions
            .iter()
            .find(|region| region.id == outgoing_id)
            .map(|region| region.end_seconds)
            .unwrap_or(anchor);
        let keep = |clip: &Clip| {
            clip.owner_region_id.as_deref() == Some(outgoing_id.as_str())
                && clip.timeline_start_seconds < outgoing_end - ANCHOR_EPS
        };
        let keep_marker = |marker: &Marker| {
            marker.owner_region_id.as_deref() == Some(outgoing_id.as_str())
                && marker.start_seconds < outgoing_end - ANCHOR_EPS
        };
        shift_timeline_from(&mut out, anchor, frames, &keep, &keep_marker);
        // Pegadas de verdad: si la entrante quedó a menos de un fotograma de
        // donde acaba la saliente (posiciones fuera de la cuadrícula), se
        // iguala, para que el validador estricto nunca vea un solape de 1e-9.
        let outgoing_end = out
            .regions
            .iter()
            .find(|region| region.id == outgoing_id)
            .map(|region| region.end_seconds);
        if let (Some(end), Some(incoming)) = (
            outgoing_end,
            out.regions.iter_mut().find(|region| region.id == incoming_id),
        ) {
            if (incoming.start_seconds - end).abs() < 1.0 / GRID_RATE {
                incoming.start_seconds = end;
            }
        }
        // Igualar la región pudo dejar un clip de la entrante a un par de
        // fotogramas antes de su inicio.
        trim_clip_rounding_overshoot(&mut out);
    }
    for clip in &mut out.clips {
        clip.owner_region_id = None;
    }
    for marker in &mut out.section_markers {
        marker.owner_region_id = None;
    }
    out
}

/// Uniones de la forma de trabajo: la entrante lleva `crossfade_seconds` y se
/// solapa con la saliente (que ya es de su medley).
fn overlapping_junctions(song: &Song) -> Vec<(String, String, i64)> {
    let mut order: Vec<&crate::model::SongRegion> = song.regions.iter().collect();
    order.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    let mut result = Vec::new();
    for pair in order.windows(2) {
        let (outgoing, incoming) = (pair[0], pair[1]);
        let Some(seconds) = incoming.crossfade_seconds.filter(|n| n.is_finite() && *n > 0.0)
        else {
            continue;
        };
        if incoming.start_seconds >= outgoing.end_seconds - ANCHOR_EPS {
            continue;
        }
        // `next_region` mira posiciones: dos regiones solapadas siguen siendo
        // vecinas por inicio.
        let neighbours = next_region(song, outgoing).is_some_and(|next| next.id == incoming.id);
        if neighbours && flows_into_next(song, outgoing) {
            result.push((
                incoming.id.clone(),
                outgoing.id.clone(),
                seconds_to_grid_frames(seconds),
            ));
        }
    }
    result
}

/// Pone al día los crossfades de `song` tras una edición que partió de
/// `previous` (plan crossfade, paso 03). `song` puede venir de un editor que
/// trabajó sobre la forma de fichero (sin solapes, ver `collapse_crossfades`)
/// o sobre la de trabajo. Quita el crossfade de toda unión que la edición
/// invalidó (otra vecina, hueco, fuera del medley o fuera de los límites de
/// D2) y expande los que siguen valiendo. Devuelve los ids de las canciones
/// cuyo crossfade se quitó. Sin crossfades ni antes ni después no hace nada.
pub fn reconcile_crossfades(previous: &Song, song: &mut Song) -> Vec<String> {
    let has = |s: &Song| s.regions.iter().any(|region| region.crossfade_seconds.is_some());
    if !has(previous) && !has(song) {
        return Vec::new();
    }
    let predecessor_in = |s: &Song, id: &str| -> Option<String> {
        let mut order: Vec<&crate::model::SongRegion> = s.regions.iter().collect();
        order.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
        let index = order.iter().position(|region| region.id == id)?;
        index.checked_sub(1).map(|before| order[before].id.clone())
    };
    let mut order: Vec<(String, f64)> = song
        .regions
        .iter()
        .map(|region| (region.id.clone(), region.start_seconds))
        .collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1));

    let mut drop_ids = Vec::new();
    for (index, (id, _)) in order.iter().enumerate() {
        let Some(region) = song.regions.iter().find(|region| &region.id == id) else {
            continue;
        };
        let Some(seconds) = region.crossfade_seconds else {
            continue;
        };
        let Some(outgoing) = index
            .checked_sub(1)
            .and_then(|before| song.regions.iter().find(|r| r.id == order[before].0))
        else {
            drop_ids.push(id.clone());
            continue;
        };
        let had_before = previous
            .regions
            .iter()
            .any(|r| &r.id == id && r.crossfade_seconds.is_some());
        let same_neighbour = !had_before || predecessor_in(previous, id).as_deref() == Some(outgoing.id.as_str());
        let shortest = (outgoing.end_seconds - outgoing.start_seconds)
            .min(region.end_seconds - region.start_seconds);
        let overlap = outgoing.end_seconds - region.start_seconds;
        let positioned = if overlap * GRID_RATE > 0.5 {
            // Forma de trabajo: el solape tiene que ser el del crossfade.
            (seconds_to_grid_frames(overlap) - seconds_to_grid_frames(seconds)).abs() <= 1
        } else {
            // Forma de fichero: pegadas, sin hueco.
            -overlap <= 1.0 / GRID_RATE
        };
        let valid = seconds.is_finite()
            && (MIN_CROSSFADE_SECONDS..=MAX_CROSSFADE_SECONDS).contains(&seconds)
            && seconds <= 0.5 * shortest
            && same_neighbour
            && positioned
            && flows_into_next(song, outgoing);
        if !valid {
            drop_ids.push(id.clone());
        }
    }
    for region in &mut song.regions {
        if drop_ids.contains(&region.id) {
            region.crossfade_seconds = None;
        }
    }
    expand_crossfades(song);
    drop_ids
}

/// Una marca de la saliente que cae dentro de una ventana (aviso de D9).
#[derive(Debug, Clone, PartialEq)]
pub struct OutgoingWindowMarker {
    /// Región entrante cuya ventana la contiene.
    pub incoming_region_id: String,
    pub marker_id: String,
    pub name: String,
    /// Posición en la forma de FICHERO (donde la marca aún es de la saliente).
    pub start_seconds: f64,
}

/// Las marcas de sección de la SALIENTE que quedarían dentro de cada ventana.
///
/// Se evalúa sobre la forma de fichero (regiones sin solape; ver
/// [`collapse_crossfades`]), que es la única donde se sabe de quién es una
/// marca: al solapar, las marcas de la ventana pasan a ser de la entrante
/// (regla posicional, D9) y la saliente las pierde. Es solo informativo: no se
/// acorta la ventana. Sin crossfade devuelve una lista vacía.
pub fn outgoing_markers_in_windows(file_song: &Song) -> Vec<OutgoingWindowMarker> {
    let mut found = Vec::new();
    for junction in junctions(file_song) {
        let (Some(outgoing), Some(incoming)) = (
            file_song.regions.iter().find(|r| r.id == junction.outgoing_id),
            file_song.regions.iter().find(|r| r.id == junction.incoming_id),
        ) else {
            continue;
        };
        let window_start = outgoing.end_seconds - grid_frames_to_seconds(junction.frames);
        for marker in &file_song.section_markers {
            let at = marker.start_seconds;
            if at >= window_start - ANCHOR_EPS
                && at < outgoing.end_seconds - ANCHOR_EPS
                && at >= outgoing.start_seconds - ANCHOR_EPS
            {
                found.push(OutgoingWindowMarker {
                    incoming_region_id: incoming.id.clone(),
                    marker_id: marker.id.clone(),
                    name: marker.name.clone(),
                    start_seconds: at,
                });
            }
        }
    }
    found
}

#[cfg(test)]
#[path = "crossfade_tests.rs"]
mod tests;
