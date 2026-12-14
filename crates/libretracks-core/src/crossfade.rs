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
use crate::model::{Clip, Song};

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
        if from_anchor(marker.start_seconds) {
            marker.start_seconds = shifted(marker.start_seconds, delta_frames);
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
        shift_timeline_from(song, anchor, -junction.frames, &|_| false);
        let Some(window) = song
            .regions
            .iter()
            .find(|region| region.id == junction.incoming_id)
            .zip(song.regions.iter().find(|region| region.id == junction.outgoing_id))
            .map(|(incoming, outgoing)| (incoming.start_seconds, outgoing.end_seconds))
        else {
            continue;
        };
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
        shift_timeline_from(&mut out, anchor, frames, &keep);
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
    }
    for clip in &mut out.clips {
        clip.owner_region_id = None;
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

#[cfg(test)]
#[path = "crossfade_tests.rs"]
mod tests;
