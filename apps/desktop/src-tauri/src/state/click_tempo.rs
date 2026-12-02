//! «Ajustar el clic al tempo de la pista»: la otra mitad del tempo.
//!
//! Los puntos de velocidad (`tempo_automation`) cambian cómo suena el audio.
//! Esto hace lo contrario: dice a qué tempo está grabada la pista desde un
//! punto para que la cuadrícula, el clic y la voz guía la sigan, y NUNCA
//! cambia la velocidad del audio, tenga la canción warp o no:
//!
//! - una marca normal en mitad de la canción ya solo describe (ver
//!   `warp_map`);
//! - en el ARRANQUE de una canción con warp, el tempo de arranque es lo que
//!   fija la velocidad (tempo / `warp_source_bpm`): se cambian los dos en la
//!   misma proporción, así que la velocidad no se mueve;
//! - sobre un punto de velocidad, igual: su tempo y su `source_bpm` en la
//!   misma proporción.

use libretracks_core::{source_seconds_at_view, Song, TempoMarker};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::{timestamp_suffix, DesktopSession};

const SAME_POINT: f64 = 1e-4;

impl DesktopSession {
    /// Marca de tempo «solo clic» en `view_seconds`. Un paso de deshacer.
    pub fn set_song_click_tempo_at(
        &mut self,
        view_seconds: f64,
        bpm: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if !bpm.is_finite() || !(20.0..=300.0).contains(&bpm) {
            return Err(DesktopError::AudioCommand(
                "song bpm marker must be between 20.0 and 300.0".into(),
            ));
        }
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous = song.clone();
        let source = source_seconds_at_view(&song, view_seconds.max(0.0)).max(0.0);
        apply_click_tempo(&mut song, source, bpm);
        if song == previous {
            return Ok(self.snapshot());
        }
        self.commit_speed_edit(&previous, song, audio)
    }
}

/// El tempo que rige justo en `source` según las marcas (sin rampas: el de la
/// última marca en o antes de ese punto, o el de la canción).
fn governing_bpm(song: &Song, source: f64) -> f64 {
    song.tempo_markers
        .iter()
        .filter(|marker| marker.start_seconds <= source + SAME_POINT)
        .max_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds))
        .map(|marker| marker.bpm)
        .unwrap_or(song.bpm)
}

pub(super) fn apply_click_tempo(song: &mut Song, source: f64, bpm: f64) {
    // Sobre un punto de velocidad: describir de otra forma sin cambiar la
    // velocidad (tempo y grabado en la misma proporción).
    if let Some(marker) = song
        .tempo_markers
        .iter_mut()
        .find(|marker| (marker.start_seconds - source).abs() < SAME_POINT && marker.source_bpm.is_some())
    {
        let factor = bpm / marker.bpm;
        marker.bpm = bpm;
        marker.source_bpm = marker.source_bpm.map(|recorded| recorded * factor);
        return;
    }

    // El arranque de una canción con warp: su tempo fija la velocidad.
    let warped_start = song
        .regions
        .iter()
        .position(|region| region.warp_enabled && (region.start_seconds - source).abs() < SAME_POINT);
    if let Some(index) = warped_start {
        let start = song.regions[index].start_seconds;
        let old_bpm = governing_bpm(song, start);
        if let Some(recorded) = song.regions[index].warp_source_bpm {
            song.regions[index].warp_source_bpm = Some(recorded * bpm / old_bpm);
        }
        set_describing_marker(song, start, bpm);
        return;
    }

    set_describing_marker(song, source, bpm);
}

/// Pone (o cambia) la marca que describe el tempo en `source`; en el 0, el
/// tempo de la canción.
fn set_describing_marker(song: &mut Song, source: f64, bpm: f64) {
    if let Some(marker) = song
        .tempo_markers
        .iter_mut()
        .find(|marker| (marker.start_seconds - source).abs() < SAME_POINT)
    {
        marker.bpm = bpm;
        return;
    }
    if source <= SAME_POINT {
        song.bpm = bpm;
        return;
    }
    song.tempo_markers.push(TempoMarker {
        id: format!("tempo_marker_{}", timestamp_suffix()),
        start_seconds: source,
        bpm,
        ramp: false,
        source_bpm: None,
    });
    song.tempo_markers
        .sort_by(|left, right| left.start_seconds.total_cmp(&right.start_seconds));
}

#[cfg(test)]
#[path = "click_tempo_tests.rs"]
mod tests;
