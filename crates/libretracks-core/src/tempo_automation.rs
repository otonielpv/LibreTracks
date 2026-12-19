//! Edición de la automatización de tempo: marcas que cambian la velocidad del
//! audio (`TempoMarker::source_bpm`), como los puntos de la envolvente de
//! tempo de Ableton.
//!
//! Lo que el usuario mueve es el tempo que SUENA en un punto; la grabación no
//! cambia. Por eso, tras cualquier edición, las marcas que solo describen la
//! grabación (sin `source_bpm`) se recolocan para seguir diciendo el mismo
//! tempo grabado: su `bpm` (el que suena) pasa a ser `tempo grabado × ritmo`.
//! Sin eso, bajar la velocidad de un verso haría que la marca del coro (que
//! describe un cambio de tempo grabado) «acelerase» lo que viene detrás.
//!
//! Todas las posiciones son segundos de FUENTE (los guardados).

use std::collections::HashMap;

use crate::model::{PitchChange, Song, SongRegion, TempoMarker};
use crate::warp::effective_bpm_at;
use crate::warp_map::WarpMap;

const EPS: f64 = 0.0001;
pub const MIN_TEMPO_BPM: f64 = 20.0;
pub const MAX_TEMPO_BPM: f64 = 300.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeedEditError {
    /// El punto no cae dentro de ninguna canción (región): fuera de ellas el
    /// audio no se estira.
    OutsideSong,
    /// El tempo pedido (o uno que habría que recolocar) sale de 20–300 BPM.
    BpmOutOfRange,
    MarkerNotFound,
    /// Una rampa necesita un punto siguiente en la misma canción.
    NoNextPoint,
    /// Los semitonos pedidos salen del rango que admite el motor.
    SemitonesOutOfRange,
}

/// La canción (región) que contiene ese segundo de fuente.
pub fn region_index_at(song: &Song, source_seconds: f64) -> Option<usize> {
    song.regions.iter().position(|region| {
        region.end_seconds > region.start_seconds
            && source_seconds >= region.start_seconds - EPS
            && source_seconds < region.end_seconds - EPS
    })
}

fn in_region(region: &SongRegion, seconds: f64) -> bool {
    seconds > region.start_seconds + EPS && seconds < region.end_seconds - EPS
}

fn bpm_in_range(bpm: f64) -> bool {
    bpm.is_finite() && (MIN_TEMPO_BPM..=MAX_TEMPO_BPM).contains(&bpm)
}

fn sort_markers(song: &mut Song) {
    song.tempo_markers
        .sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
}

/// Tempo que suena y tempo grabado en ese punto.
pub fn tempos_at(song: &Song, source_seconds: f64) -> (f64, f64) {
    WarpMap::build(song).tempos_at_source(song, source_seconds)
}

/// Activa el warp de la región si no lo tenía, con el tempo de su arranque
/// como tempo original: no cambia nada de lo que suena, pero a partir de ahí
/// el audio puede estirarse.
fn ensure_region_warp(song: &mut Song, index: usize) {
    let start = song.regions[index].start_seconds;
    let bpm = effective_bpm_at(song, start);
    let region = &mut song.regions[index];
    let has_source = region
        .warp_source_bpm
        .is_some_and(|value| value.is_finite() && value > 0.0);
    if region.warp_enabled && has_source {
        return;
    }
    region.warp_enabled = true;
    if !has_source {
        region.warp_source_bpm = Some(bpm);
    }
}

/// Tempo grabado de cada marca descriptiva de la región, para conservarlo.
fn recorded_tempos(song: &Song, region: &SongRegion) -> HashMap<String, f64> {
    let map = WarpMap::build(song);
    song.tempo_markers
        .iter()
        .filter(|marker| marker.source_bpm.is_none() && in_region(region, marker.start_seconds))
        .map(|marker| {
            let (_, recorded) = map.tempos_at_source(song, marker.start_seconds);
            (marker.id.clone(), recorded)
        })
        .collect()
}

/// Recoloca las marcas descriptivas para que conserven su tempo grabado con
/// el ritmo que rige ahora antes de cada una. En orden: el ritmo de una
/// depende solo de las anteriores.
fn retarget_describing_markers(
    song: &mut Song,
    region_id: &str,
    recorded: &HashMap<String, f64>,
) -> Result<(), SpeedEditError> {
    sort_markers(song);
    let Some(region) = song.regions.iter().find(|region| region.id == region_id).cloned() else {
        return Ok(());
    };
    let ids: Vec<String> = song
        .tempo_markers
        .iter()
        .filter(|marker| marker.source_bpm.is_none() && in_region(&region, marker.start_seconds))
        .map(|marker| marker.id.clone())
        .collect();
    for id in ids {
        let Some(&recorded_bpm) = recorded.get(&id) else {
            continue;
        };
        let Some(position) = song.tempo_markers.iter().position(|marker| marker.id == id) else {
            continue;
        };
        let at = song.tempo_markers[position].start_seconds;
        // El ritmo que rige justo antes de la marca.
        let map = WarpMap::build(song);
        let view = map.view_at_source(at);
        let before = (view - 1e-6).max(0.0);
        let ratio = map.ratio_at_view(before);
        let bpm = recorded_bpm * ratio;
        if !bpm_in_range(bpm) {
            return Err(SpeedEditError::BpmOutOfRange);
        }
        song.tempo_markers[position].bpm = bpm;
    }
    Ok(())
}

/// La canción siguiente conserva su tempo: si lo heredaba (sin marca en su
/// arranque), se le fija una con el que tenía. Como `scale_region_tempo`.
pub fn pin_next_region_tempo(song: &mut Song, region: &SongRegion, new_id: &dyn Fn(&str) -> String) {
    let next_start = song
        .regions
        .iter()
        .map(|other| other.start_seconds)
        .filter(|start| *start >= region.end_seconds - EPS)
        .fold(f64::INFINITY, f64::min);
    if !next_start.is_finite()
        || song
            .tempo_markers
            .iter()
            .any(|marker| (marker.start_seconds - next_start).abs() < EPS)
    {
        return;
    }
    let bpm = effective_bpm_at(song, next_start);
    song.tempo_markers.push(TempoMarker {
        id: new_id("next"),
        start_seconds: next_start,
        bpm,
        ramp: false,
        source_bpm: None,
    });
    sort_markers(song);
}

/// Crea (o convierte) una marca de velocidad en ese punto SIN cambiar lo que
/// suena: su tempo grabado es el que la grabación tiene ahí. Devuelve su id.
/// En el arranque de una canción no hace falta marca: devuelve `None` (ese
/// punto se edita con `set_speed_bpm` igual).
pub fn insert_speed_marker(
    song: &mut Song,
    source_seconds: f64,
    new_id: &dyn Fn(&str) -> String,
) -> Result<Option<String>, SpeedEditError> {
    let index = region_index_at(song, source_seconds).ok_or(SpeedEditError::OutsideSong)?;
    ensure_region_warp(song, index);
    let region = song.regions[index].clone();
    if source_seconds <= region.start_seconds + EPS {
        return Ok(None);
    }
    let (target, recorded) = tempos_at(song, source_seconds);
    if let Some(existing) = song
        .tempo_markers
        .iter_mut()
        .find(|marker| (marker.start_seconds - source_seconds).abs() < EPS)
    {
        if existing.source_bpm.is_none() {
            existing.source_bpm = Some(recorded);
        }
        return Ok(Some(existing.id.clone()));
    }
    if !bpm_in_range(target) {
        return Err(SpeedEditError::BpmOutOfRange);
    }
    // Una marca dentro de una rampa la parte en dos y sigue la línea.
    let ramp = crate::tempo_ramp::tempo_span_at(song, source_seconds).is_ramp();
    let id = new_id("speed");
    song.tempo_markers.push(TempoMarker {
        id: id.clone(),
        start_seconds: source_seconds,
        bpm: target,
        ramp,
        source_bpm: Some(recorded),
    });
    sort_markers(song);
    Ok(Some(id))
}

/// Pone a `bpm` el tempo que suena desde ese punto: una marca de velocidad
/// existente o el arranque de una canción. El audio cambia de velocidad hasta
/// la siguiente marca de velocidad; las marcas descriptivas de por medio se
/// recolocan y la canción siguiente conserva su tempo.
pub fn set_speed_bpm(
    song: &mut Song,
    source_seconds: f64,
    bpm: f64,
    new_id: &dyn Fn(&str) -> String,
) -> Result<(), SpeedEditError> {
    if !bpm_in_range(bpm) {
        return Err(SpeedEditError::BpmOutOfRange);
    }
    let index = region_index_at(song, source_seconds).ok_or(SpeedEditError::OutsideSong)?;
    ensure_region_warp(song, index);
    let region = song.regions[index].clone();
    let recorded = recorded_tempos(song, &region);
    pin_next_region_tempo(song, &region, new_id);

    let at_start = source_seconds <= region.start_seconds + EPS;
    let at = if at_start { region.start_seconds } else { source_seconds };
    if let Some(marker) = song
        .tempo_markers
        .iter_mut()
        .find(|marker| (marker.start_seconds - at).abs() < EPS)
    {
        marker.bpm = bpm;
    } else if at_start && at <= EPS {
        song.bpm = bpm;
    } else if at_start {
        song.tempo_markers.push(TempoMarker {
            id: new_id("start"),
            start_seconds: at,
            bpm,
            ramp: false,
            source_bpm: None,
        });
    } else {
        return Err(SpeedEditError::MarkerNotFound);
    }
    retarget_describing_markers(song, &region.id, &recorded)
}

/// Rampa en el carril de tempo: desde ese punto (una marca o el arranque de
/// una canción) el tempo que SUENA desliza hasta el del punto siguiente de la
/// MISMA canción, y el audio con él (segmento inclinado de la envolvente de
/// tempo de Ableton).
///
/// Para que el audio deslice, los dos extremos tienen que ser puntos de
/// velocidad: una rampa que acaba en una marca que solo describe la grabación
/// conserva el ritmo (ver `warp_map`), así que el destino se convierte, sin
/// cambiar lo que suena. El arranque de la canción gana una marca si no la
/// tenía (el tempo base de la sesión no puede llevar rampa). Detrás del
/// destino nada cambia: allí rige su ritmo, igual que antes.
pub fn set_speed_ramp(
    song: &mut Song,
    source_seconds: f64,
    ramp: bool,
    new_id: &dyn Fn(&str) -> String,
) -> Result<(), SpeedEditError> {
    let index = region_index_at(song, source_seconds).ok_or(SpeedEditError::OutsideSong)?;
    let region = song.regions[index].clone();
    let at_start = source_seconds <= region.start_seconds + EPS;
    let at = if at_start { region.start_seconds } else { source_seconds };
    let marker_at = |song: &Song| {
        song.tempo_markers
            .iter()
            .position(|marker| (marker.start_seconds - at).abs() < EPS)
    };

    if !ramp {
        if let Some(position) = marker_at(song) {
            song.tempo_markers[position].ramp = false;
        }
        return Ok(());
    }

    let next_inside = song
        .tempo_markers
        .iter()
        .map(|marker| marker.start_seconds)
        .filter(|start| *start > at + EPS && *start < region.end_seconds - EPS)
        .fold(f64::INFINITY, f64::min);
    // Sin otro punto en la canción, la rampa va hasta el tempo con el que
    // arranca la SIGUIENTE canción y llega a él justo al final de esta: el
    // final de la canción acelera (o frena) hacia la siguiente.
    let crosses = !next_inside.is_finite();
    let next_song_start = song
        .regions
        .iter()
        .map(|other| other.start_seconds)
        .filter(|start| *start >= region.end_seconds - EPS)
        .fold(f64::INFINITY, f64::min);
    if crosses && !next_song_start.is_finite() {
        return Err(SpeedEditError::NoNextPoint);
    }

    ensure_region_warp(song, index);
    pin_next_region_tempo(song, &region, new_id);
    let next_at = if crosses {
        // Canciones con hueco: una marca en el final de esta, al tempo de la
        // siguiente, para que la rampa acabe ahí y no a medio hueco.
        let end = region.end_seconds;
        if !song
            .tempo_markers
            .iter()
            .any(|marker| (marker.start_seconds - end).abs() < EPS)
        {
            let bpm = effective_bpm_at(song, next_song_start);
            song.tempo_markers.push(TempoMarker {
                id: new_id("end"),
                start_seconds: end,
                bpm,
                ramp: false,
                source_bpm: None,
            });
        }
        end
    } else {
        next_inside
    };
    if at_start {
        if marker_at(song).is_none() {
            let bpm = effective_bpm_at(song, at);
            song.tempo_markers.push(TempoMarker {
                id: new_id("start"),
                start_seconds: at,
                bpm,
                ramp: false,
                source_bpm: None,
            });
        }
    } else if insert_speed_marker(song, at, new_id)?.is_none() {
        return Err(SpeedEditError::MarkerNotFound);
    }
    if !crosses {
        insert_speed_marker(song, next_at, new_id)?;
    }
    sort_markers(song);
    let position = marker_at(song).ok_or(SpeedEditError::MarkerNotFound)?;
    song.tempo_markers[position].ramp = true;
    Ok(())
}

/// Quita el cambio de velocidad de una marca: vuelve a describir la
/// grabación y el audio sigue al ritmo que traía. Su tempo grabado se
/// conserva (su `bpm` se recoloca como el de cualquier marca descriptiva).
pub fn clear_speed_marker(song: &mut Song, marker_id: &str) -> Result<(), SpeedEditError> {
    let position = song
        .tempo_markers
        .iter()
        .position(|marker| marker.id == marker_id)
        .ok_or(SpeedEditError::MarkerNotFound)?;
    let at = song.tempo_markers[position].start_seconds;
    let Some(index) = region_index_at(song, at) else {
        song.tempo_markers[position].source_bpm = None;
        return Ok(());
    };
    let region = song.regions[index].clone();
    let mut recorded = recorded_tempos(song, &region);
    let (_, own_recorded) = tempos_at(song, at);
    recorded.insert(marker_id.to_string(), own_recorded);
    song.tempo_markers[position].source_bpm = None;
    retarget_describing_markers(song, &region.id, &recorded)
}

/// Borra una marca de velocidad: el tramo que gobernaba pasa a sonar como el
/// anterior. Las marcas descriptivas conservan su tempo grabado.
pub fn delete_speed_marker(song: &mut Song, marker_id: &str) -> Result<(), SpeedEditError> {
    let position = song
        .tempo_markers
        .iter()
        .position(|marker| marker.id == marker_id)
        .ok_or(SpeedEditError::MarkerNotFound)?;
    let at = song.tempo_markers[position].start_seconds;
    let region = region_index_at(song, at).map(|index| song.regions[index].clone());
    let recorded = region
        .as_ref()
        .map(|region| recorded_tempos(song, region))
        .unwrap_or_default();
    song.tempo_markers.remove(position);
    match region {
        Some(region) => retarget_describing_markers(song, &region.id, &recorded),
        None => Ok(()),
    }
}

/// Mueve una marca de velocidad a otro punto de su canción. Conserva el tempo
/// que suena desde ella; su tempo grabado pasa a ser el de la grabación en el
/// punto nuevo (la grabación no se mueve).
pub fn move_speed_marker(
    song: &mut Song,
    marker_id: &str,
    to_source_seconds: f64,
) -> Result<(), SpeedEditError> {
    let position = song
        .tempo_markers
        .iter()
        .position(|marker| marker.id == marker_id)
        .ok_or(SpeedEditError::MarkerNotFound)?;
    let marker = song.tempo_markers[position].clone();
    if marker.source_bpm.is_none() {
        return Err(SpeedEditError::MarkerNotFound);
    }
    let from = region_index_at(song, marker.start_seconds).ok_or(SpeedEditError::OutsideSong)?;
    let to = region_index_at(song, to_source_seconds).ok_or(SpeedEditError::OutsideSong)?;
    if from != to || to_source_seconds <= song.regions[to].start_seconds + EPS {
        return Err(SpeedEditError::OutsideSong);
    }
    let region = song.regions[to].clone();
    let recorded = recorded_tempos(song, &region);
    // La grabación en el punto nuevo, sin esta marca (y con las descriptivas
    // ya recolocadas sin ella).
    song.tempo_markers.remove(position);
    retarget_describing_markers(song, &region.id, &recorded)?;
    let (_, recorded_there) = tempos_at(song, to_source_seconds);
    // Soltarlo encima de otra marca la sustituye: dos marcas en el mismo
    // instante dejarían el tempo de ahí a merced del orden.
    song.tempo_markers
        .retain(|other| (other.start_seconds - to_source_seconds).abs() >= EPS);
    song.tempo_markers.push(TempoMarker {
        start_seconds: to_source_seconds,
        source_bpm: marker.source_bpm.map(|_| recorded_there),
        ..marker
    });
    sort_markers(song);
    retarget_describing_markers(song, &region.id, &recorded)
}

/// Pone un cambio de tono audible en ese punto: desde ahí la canción suena a
/// `semitones` (transposición total), sin cambiar de velocidad. En el
/// arranque de la canción cambia su transposición entera. Activa el warp si
/// hacía falta. Devuelve el id del cambio (`None` en el arranque).
pub fn set_pitch_change(
    song: &mut Song,
    source_seconds: f64,
    semitones: i32,
    new_id: &dyn Fn(&str) -> String,
) -> Result<Option<String>, SpeedEditError> {
    if !(crate::validation::MIN_TRANSPOSE_SEMITONES..=crate::validation::MAX_TRANSPOSE_SEMITONES)
        .contains(&semitones)
    {
        return Err(SpeedEditError::SemitonesOutOfRange);
    }
    let index = region_index_at(song, source_seconds).ok_or(SpeedEditError::OutsideSong)?;
    ensure_region_warp(song, index);
    let region = &mut song.regions[index];
    let offset = source_seconds - region.start_seconds;
    if offset <= EPS {
        region.transpose_semitones = semitones;
        return Ok(None);
    }
    if let Some(existing) = region
        .pitch_changes
        .iter_mut()
        .find(|change| (change.offset_seconds - offset).abs() < EPS)
    {
        existing.semitones = semitones;
        return Ok(Some(existing.id.clone()));
    }
    let id = new_id("pitch");
    region.pitch_changes.push(PitchChange {
        id: id.clone(),
        offset_seconds: offset,
        semitones,
    });
    region
        .pitch_changes
        .sort_by(|a, b| a.offset_seconds.total_cmp(&b.offset_seconds));
    Ok(Some(id))
}

/// Cambia un cambio de tono existente: sus semitonos y/o su posición (dentro
/// de su canción, sin pasar a otra). Para el carril de tono.
pub fn update_pitch_change(
    song: &mut Song,
    change_id: &str,
    semitones: Option<i32>,
    to_source_seconds: Option<f64>,
) -> Result<(), SpeedEditError> {
    if let Some(semitones) = semitones {
        if !(crate::validation::MIN_TRANSPOSE_SEMITONES..=crate::validation::MAX_TRANSPOSE_SEMITONES)
            .contains(&semitones)
        {
            return Err(SpeedEditError::SemitonesOutOfRange);
        }
    }
    let region = song
        .regions
        .iter_mut()
        .find(|region| region.pitch_changes.iter().any(|c| c.id == change_id))
        .ok_or(SpeedEditError::MarkerNotFound)?;
    let length = region.end_seconds - region.start_seconds;
    let start = region.start_seconds;
    let change = region
        .pitch_changes
        .iter_mut()
        .find(|c| c.id == change_id)
        .ok_or(SpeedEditError::MarkerNotFound)?;
    if let Some(semitones) = semitones {
        change.semitones = semitones;
    }
    if let Some(at) = to_source_seconds {
        let offset = at - start;
        if offset <= EPS || offset >= length - EPS {
            return Err(SpeedEditError::OutsideSong);
        }
        change.offset_seconds = offset;
    }
    region
        .pitch_changes
        .sort_by(|a, b| a.offset_seconds.total_cmp(&b.offset_seconds));
    Ok(())
}

/// Borra un cambio de tono: desde ahí vuelve a sonar el tono anterior.
pub fn delete_pitch_change(song: &mut Song, change_id: &str) -> Result<(), SpeedEditError> {
    for region in &mut song.regions {
        if let Some(position) = region.pitch_changes.iter().position(|c| c.id == change_id) {
            region.pitch_changes.remove(position);
            return Ok(());
        }
    }
    Err(SpeedEditError::MarkerNotFound)
}

#[cfg(test)]
#[path = "tempo_automation_tests.rs"]
mod tests;
