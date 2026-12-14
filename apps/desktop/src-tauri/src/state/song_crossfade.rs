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
use libretracks_core::medley::flows_into_next;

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
        song.regions[index].crossfade_seconds = seconds;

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

#[cfg(test)]
#[path = "song_crossfade_tests.rs"]
mod tests;
