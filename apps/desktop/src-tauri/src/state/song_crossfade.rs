//! Crossfade real entre dos canciones de un medley (plan crossfade, paso 03).
//!
//! `set_song_crossfade` trabaja sobre la forma de trabajo en memoria: parte de
//! la forma de fichero (`structural_song`: todas las uniones pegadas), pone o
//! quita `crossfade_seconds` en la entrante, y `persist_song_update_*`
//! (`reconcile_crossfades`) vuelve a solapar las uniones vigentes. Mover la
//! entrante y todo lo posterior es, por tanto, la MISMA primitiva que usan
//! `expand` y `collapse` (D1), en fotogramas, y las cues viajan con su canción.
//! Una sola entrada de historial (D16).

use libretracks_core::crossfade::{MAX_CROSSFADE_SECONDS, MIN_CROSSFADE_SECONDS};
use libretracks_core::crossfade_shape::{CrossfadeCurve, CrossfadeShape};
use libretracks_core::medley::{
    crossfade_window, flows_into_next, medley_groups, normalized_medley_name,
};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::{AudioChangeImpact, DesktopSession, UpdatePhase};

impl DesktopSession {
    /// Pone el crossfade de la canción `region_id` con la ANTERIOR del medley,
    /// en segundos; `None` o 0 lo quita (las canciones quedan pegadas).
    pub fn set_song_crossfade(
        &mut self,
        region_id: &str,
        seconds: Option<f64>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let seconds = seconds.filter(|value| *value != 0.0);
        if let Some(value) = seconds {
            if !value.is_finite() || value < 0.0 {
                return Err(DesktopError::AudioCommand(
                    "crossfade must be a finite, positive number of seconds".into(),
                ));
            }
        }
        let mut song = self.structural_song()?;
        let mut order: Vec<usize> = (0..song.regions.len()).collect();
        order.sort_by(|a, b| song.regions[*a].start_seconds.total_cmp(&song.regions[*b].start_seconds));
        let position = order
            .iter()
            .position(|index| song.regions[*index].id == region_id)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?;
        let index = order[position];

        if let Some(value) = seconds {
            let Some(before) = position.checked_sub(1).map(|p| order[p]) else {
                return Err(DesktopError::AudioCommand(
                    "no hay una canción anterior con la que hacer crossfade".into(),
                ));
            };
            if !flows_into_next(&song, &song.regions[before]) {
                return Err(DesktopError::AudioCommand(
                    "el crossfade solo existe entre dos canciones del mismo medley".into(),
                ));
            }
            let shortest = (song.regions[before].end_seconds - song.regions[before].start_seconds)
                .min(song.regions[index].end_seconds - song.regions[index].start_seconds);
            let max = MAX_CROSSFADE_SECONDS.min(0.5 * shortest);
            if value < MIN_CROSSFADE_SECONDS || value > max {
                return Err(DesktopError::AudioCommand(format!(
                    "el crossfade debe estar entre {MIN_CROSSFADE_SECONDS} y {max:.2} segundos"
                )));
            }
        }
        match seconds {
            Some(_) => song.regions[index].crossfade_seconds = seconds,
            None => song.regions[index].clear_crossfade(),
        }

        // Idempotente: mismo valor = misma sesión = sin historial.
        let current = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let mut probe = song.clone();
        libretracks_core::crossfade::reconcile_crossfades(current, &mut probe);
        if &probe == current {
            return Ok(self.snapshot());
        }

        self.persist_song_update_carrying_cues(
            song,
            audio,
            AudioChangeImpact::TimelineWindow,
            true,
            UpdatePhase::Commit,
        )?;
        Ok(self.snapshot())
    }
}

impl DesktopSession {
    /// Pone la forma (curva y punto de cruce) del crossfade de la canción
    /// `region_id` con la anterior. Estricto con lo que recibe (la tolerancia es
    /// solo al leer ficheros): una curva desconocida o un cruce no finito son
    /// un error; un cruce fuera de rango se acota. La forma por defecto deja
    /// `None`. Un paso de deshacer; el mismo valor no deja historial.
    pub fn set_song_crossfade_shape(
        &mut self,
        region_id: &str,
        curve: &str,
        crossing: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let curve = CrossfadeCurve::from_name(curve).ok_or_else(|| {
            DesktopError::AudioCommand(format!("curva de crossfade desconocida: {curve}"))
        })?;
        if !crossing.is_finite() {
            return Err(DesktopError::AudioCommand(
                "el cruce del crossfade debe ser un numero finito".into(),
            ));
        }
        let mut song = self.structural_song()?;
        let region = song
            .regions
            .iter_mut()
            .find(|region| region.id == region_id)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?;
        if region.crossfade_seconds.is_none() {
            return Err(DesktopError::AudioCommand("esta union no tiene crossfade".into()));
        }
        region.crossfade_shape = CrossfadeShape::normalized(curve, crossing);

        // Idempotente: mismo valor = misma sesión = sin historial.
        let current = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let mut probe = song.clone();
        libretracks_core::crossfade::reconcile_crossfades(current, &mut probe);
        if &probe == current {
            return Ok(self.snapshot());
        }

        self.persist_song_update_carrying_cues(
            song,
            audio,
            AudioChangeImpact::TimelineWindow,
            true,
            UpdatePhase::Commit,
        )?;
        Ok(self.snapshot())
    }
}

/// Cómo se resuelve arrastrar una canción `delta` segundos de la forma de
/// TRABAJO (lo que ve el usuario) a la forma de fichero (donde trabaja
/// `move_song_region`).
pub(super) enum SongMovePlan {
    /// Soltada encima (o, en un medley, al borde) de la anterior: se pega a
    /// ella en el fichero, las dos pasan a ser del mismo medley y se pone el
    /// crossfade (`None` = pegadas sin crossfade). Ver `glue_junction`.
    Junction { previous_id: String, seconds: Option<f64> },
    /// Movimiento normal, ya traducido a la forma de fichero.
    Move { file_delta: f64 },
}

/// Margen para «soltada justo en el borde de la anterior» (el snap del
/// frontend redondea).
const EDGE_TOLERANCE_SECONDS: f64 = 1e-3;

impl DesktopSession {
    /// Traduce un arrastre de canción a la forma de fichero. En la de fichero
    /// una entrante con crossfade está `N` segundos más tarde de lo que se ve:
    /// aplicar ahí el delta de la vista la dejaba `N` más allá de donde se
    /// soltó. Soltarla encima de la anterior de su medley pone el crossfade
    /// con ese solape (acotado a D2); más allá del borde, se mueve y lo pierde.
    pub(super) fn plan_song_move(
        &self,
        region_id: &str,
        delta_seconds: f64,
    ) -> Result<SongMovePlan, DesktopError> {
        let working = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let region = working
            .regions
            .iter()
            .find(|region| region.id == region_id)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?;
        let previous = working
            .regions
            .iter()
            .filter(|other| other.id != region.id && other.start_seconds < region.start_seconds)
            .max_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
        let Some(previous) = previous else {
            return Ok(SongMovePlan::Move { file_delta: delta_seconds });
        };
        let own_overlap = crossfade_window(previous, region)
            .map(|(from, to)| to - from)
            .unwrap_or(0.0);
        let overlap = previous.end_seconds - (region.start_seconds + delta_seconds);
        let shortest = (previous.end_seconds - previous.start_seconds)
            .min(region.end_seconds - region.start_seconds);
        let max = MAX_CROSSFADE_SECONDS.min(0.5 * shortest);
        let seconds = (overlap >= MIN_CROSSFADE_SECONDS && max >= MIN_CROSSFADE_SECONDS)
            .then(|| round_to_millis(overlap.min(max)));
        let previous_id = previous.id.clone();
        if flows_into_next(working, previous) {
            if overlap > -EDGE_TOLERANCE_SECONDS {
                return Ok(SongMovePlan::Junction { previous_id, seconds });
            }
        } else if seconds.is_some() {
            // Encima de una canción que no es de su medley: crossfade ⇒ medley.
            return Ok(SongMovePlan::Junction { previous_id, seconds });
        } else if overlap > 0.0 {
            // Montada menos del mínimo: queda pegada, como siempre.
            return Ok(SongMovePlan::Move { file_delta: delta_seconds + overlap });
        }
        Ok(SongMovePlan::Move { file_delta: delta_seconds - own_overlap })
    }
}

impl DesktopSession {
    /// Pega `region_id` a la anterior (`previous_id`) en la forma de fichero,
    /// las deja en el mismo medley y pone su crossfade (`None` = sin), todo en
    /// UNA edición (D16). Con hueco entre ellas, la entrante se traslada como
    /// en `move_song_region` (clips, marcas y cues con ella). El nombre es el
    /// del medley de la anterior, si tiene; si no, el de la movida (la anterior
    /// se une a él); si ninguna tiene, uno nuevo. Si la movida ya era de otro
    /// medley, sus compañeras se unen con ella, para no partir su medley.
    pub(super) fn glue_junction(
        &mut self,
        region_id: &str,
        previous_id: &str,
        seconds: Option<f64>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.structural_song()?;
        let find = |song: &libretracks_core::Song, id: &str| {
            song.regions
                .iter()
                .find(|region| region.id == id)
                .cloned()
                .ok_or_else(|| DesktopError::RegionNotFound(id.to_string()))
        };
        let previous = find(&song, previous_id)?;
        let region = find(&song, region_id)?;
        let glue = previous.end_seconds - region.start_seconds;
        if glue.abs() > 1e-9 {
            super::regions::translate_song_region(&mut song, region_id, glue)?;
            // Sin el error de redondeo de la resta: pegadas de verdad.
            if let Some(moved) = song.regions.iter_mut().find(|r| r.id == region_id) {
                if (moved.start_seconds - previous.end_seconds).abs() < 1e-6 {
                    moved.start_seconds = previous.end_seconds;
                }
            }
        }
        let previous_name = normalized_medley_name(previous.medley.as_deref());
        let own_name = normalized_medley_name(region.medley.as_deref());
        let name = previous_name
            .or_else(|| own_name.clone())
            .unwrap_or_else(|| fresh_medley_name(&song));
        let mut members: Vec<String> = vec![previous_id.to_string(), region_id.to_string()];
        if own_name.as_ref().is_some_and(|own| own != &name) {
            if let Some((_, ids)) = medley_groups(&song)
                .into_iter()
                .find(|(_, ids)| ids.iter().any(|id| id == region_id))
            {
                members.extend(ids);
            }
        }
        for region in &mut song.regions {
            if members.contains(&region.id) {
                region.medley = Some(name.clone());
            }
            if region.id == region_id {
                match seconds {
                    Some(_) => region.crossfade_seconds = seconds,
                    None => region.clear_crossfade(),
                }
            }
        }
        // Idempotente: lo mismo otra vez = sin historial.
        let current = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let mut probe = song.clone();
        libretracks_core::crossfade::reconcile_crossfades(current, &mut probe);
        if &probe == current {
            return Ok(self.snapshot());
        }
        self.persist_song_update_carrying_cues(
            song,
            audio,
            AudioChangeImpact::TimelineWindow,
            true,
            UpdatePhase::Commit,
        )?;
        Ok(self.snapshot())
    }

    /// La unión ANTES de `region_id` desde el Setlist, en un solo deshacer:
    /// `"stop"` parte el medley ahí; `"medley"` pega las dos y las enlaza sin
    /// crossfade; `"crossfade"` igual, con `seconds` acotados a D2.
    pub fn set_song_junction(
        &mut self,
        region_id: &str,
        mode: &str,
        seconds: Option<f64>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if mode == "stop" {
            return self.split_song_medley(region_id, audio);
        }
        if mode != "medley" && mode != "crossfade" {
            return Err(DesktopError::AudioCommand(format!("unión desconocida: {mode}")));
        }
        let song = self.structural_song()?;
        let mut order: Vec<&libretracks_core::SongRegion> = song.regions.iter().collect();
        order.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
        let index = order
            .iter()
            .position(|region| region.id == region_id)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?;
        let Some(previous) = index.checked_sub(1).map(|before| order[before]) else {
            return Err(DesktopError::AudioCommand(
                "la primera canción no tiene unión anterior".into(),
            ));
        };
        let region = order[index];
        let seconds = if mode == "crossfade" {
            let shortest = (previous.end_seconds - previous.start_seconds)
                .min(region.end_seconds - region.start_seconds);
            let max = MAX_CROSSFADE_SECONDS.min(0.5 * shortest);
            let value = seconds.unwrap_or(4.0);
            if max < MIN_CROSSFADE_SECONDS || !value.is_finite() {
                return Err(DesktopError::AudioCommand(
                    "estas canciones son demasiado cortas para un crossfade".into(),
                ));
            }
            Some(round_to_millis(value.clamp(MIN_CROSSFADE_SECONDS, max)))
        } else {
            None
        };
        let previous_id = previous.id.clone();
        self.glue_junction(region_id, &previous_id, seconds, audio)
    }

    /// Parte el medley justo antes de `region_id`: desde ella sigue otro
    /// medley (o ninguno si queda sola) y la anterior deja de enlazar con ella;
    /// el crossfade de esa unión se va con el enlace. Los tempos no se tocan.
    fn split_song_medley(
        &mut self,
        region_id: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.structural_song()?;
        let Some((_, ids)) = medley_groups(&song)
            .into_iter()
            .find(|(_, ids)| ids.iter().any(|id| id == region_id))
        else {
            if song.regions.iter().any(|region| region.id == region_id) {
                return Ok(self.snapshot());
            }
            return Err(DesktopError::RegionNotFound(region_id.to_string()));
        };
        let cut = ids.iter().position(|id| id == region_id).unwrap_or(0);
        if cut == 0 {
            return Ok(self.snapshot());
        }
        let (head, tail) = ids.split_at(cut);
        let tail_name = (tail.len() > 1).then(|| fresh_medley_name(&song));
        for region in &mut song.regions {
            if head.len() == 1 && head.contains(&region.id) {
                region.medley = None;
            }
            if tail.contains(&region.id) {
                region.medley = tail_name.clone();
            }
            if region.id == region_id {
                region.clear_crossfade();
            }
        }
        self.persist_song_update_carrying_cues(
            song,
            audio,
            AudioChangeImpact::TimelineWindow,
            true,
            UpdatePhase::Commit,
        )?;
        Ok(self.snapshot())
    }
}

/// «Medley», o «Medley 2», «Medley 3»… si ya hay uno con ese nombre (dos
/// medleys seguidos con el mismo nombre se fundirían en uno).
fn fresh_medley_name(song: &libretracks_core::Song) -> String {
    let taken = |candidate: &str| {
        song.regions
            .iter()
            .any(|region| normalized_medley_name(region.medley.as_deref()).as_deref() == Some(candidate))
    };
    let base = "Medley";
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| base.to_string())
}

/// El solape sale de posiciones de la vista (snap, píxeles): se guarda en
/// milisegundos para no escribir `2.0000000001` en la sesión.
fn round_to_millis(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

#[cfg(test)]
#[path = "song_crossfade_tests.rs"]
mod tests;
