//! Hacer sitio al audio que se añade a una canción.
//!
//! Añadir a una canción un audio más largo que el hueco hasta la siguiente se
//! rechazaba («no cabe donde lo has soltado»), aunque el proyecto tuviera todo
//! el sitio del mundo al final. Aquí se empujan antes las canciones siguientes,
//! con sus clips y marcas, lo justo para que quepa; las cues las lleva
//! `persist_song_update_carrying_cues`, en el mismo paso de deshacer.
//!
//! Sólo vale para audio que empieza DENTRO de una canción. En un hueco entre
//! dos no se sabe si se quería una canción nueva ahí, y se sigue avisando.

use std::path::Path;

use libretracks_core::{source_seconds_at_view, warp_timeline_seconds_at, Song};
use libretracks_project::read_audio_metadata;

use crate::infra::error::DesktopError;

use super::song_edit::normalize_timeline_start_seconds;
use super::timeline_math::{
    next_downbeat_after_in_view_timeline, region_boundary_was_downbeat_aligned, shift_song_suffix,
};
use super::resolve_audio_file_path;

/// Margen entre el final nuevo y la canción empujada, para que el redondeo no
/// las deje solapadas por un ulp. El mismo que usa `translate_song_region`.
const EDGE_EPS: f64 = 1e-4;

/// `drops` son `(fichero, inicio en tiempo de fuente)`.
pub(super) fn make_room_for_audio(
    song: &mut Song,
    song_dir: &Path,
    drops: &[(&str, f64)],
) -> Result<(), DesktopError> {
    if song.regions.len() < 2 {
        return Ok(());
    }
    let mut spans = Vec::with_capacity(drops.len());
    for (file_path, start) in drops {
        let path = resolve_audio_file_path(song_dir, &file_path.replace('\\', "/"));
        let start = normalize_timeline_start_seconds(*start);
        spans.push((start, start + read_audio_metadata(path)?.duration_seconds));
    }
    make_room_for_spans(song, &spans);
    Ok(())
}

/// Empuja las canciones que estorban a `spans`, si todos empiezan en la misma
/// canción. Si no, no toca nada: tras empujar, los inicios de los demás ya no
/// caerían donde se pidió, y la colocación normal decide.
fn make_room_for_spans(song: &mut Song, spans: &[(f64, f64)]) {
    // En la ventana de un crossfade manda la entrante, como en
    // `ensure_region_covers_clip_for_file`.
    let owner_at = |seconds: f64| {
        song.regions
            .iter()
            .rposition(|region| seconds >= region.start_seconds && seconds < region.end_seconds)
    };
    let Some(owner) = spans.first().and_then(|&(start, _)| owner_at(start)) else {
        return;
    };
    if spans.iter().any(|&(start, _)| owner_at(start) != Some(owner)) {
        return;
    }
    let Some(next) = song.regions.get(owner + 1) else {
        return;
    };
    let region = &song.regions[owner];
    let anchor = next.start_seconds;
    let needed_end = spans.iter().fold(region.end_seconds, |end, span| end.max(span.1));
    // Con crossfade las dos se solapan: empujar desde el inicio de la siguiente
    // se llevaría también la cola de ésta.
    if anchor < region.end_seconds - EDGE_EPS || needed_end <= anchor {
        return;
    }

    // La siguiente conserva su sitio respecto a ésta: en el primer tiempo
    // fuerte libre si estaba ahí, y si no a la misma distancia.
    let target = if region_boundary_was_downbeat_aligned(song, region, next) {
        // La rejilla que manda tras el empujón es la de esta canción, sin las
        // marcas de las siguientes, que se van con ellas.
        let mut before = song.clone();
        before.regions.truncate(owner + 1);
        before.regions[owner].end_seconds = needed_end;
        before.tempo_markers.retain(|marker| marker.start_seconds < anchor - EDGE_EPS);
        before
            .time_signature_markers
            .retain(|marker| marker.start_seconds < anchor - EDGE_EPS);
        let view_end = warp_timeline_seconds_at(&before, needed_end);
        source_seconds_at_view(&before, next_downbeat_after_in_view_timeline(&before, view_end))
    } else {
        needed_end + (anchor - region.end_seconds)
    };
    let target = target.max(needed_end + EDGE_EPS);
    shift_song_suffix(song, anchor, target - anchor);
}

#[cfg(test)]
#[path = "make_room_tests.rs"]
mod tests;
