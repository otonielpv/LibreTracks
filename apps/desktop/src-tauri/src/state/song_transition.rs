//! Fundido entre dos canciones de un medley (plan crossfade, paso 01).
//!
//! Es la reserva del crossfade real: sin solape y sin tocar el motor. Baja la
//! saliente con su `fade_out_seconds` y sube la entrante con su
//! `fade_in_seconds`, los dos con la misma duración. Es un valle, no un cruce,
//! pero suena igual en todas las versiones y dispositivos.

use libretracks_core::medley::{flows_into_next, next_region};
use libretracks_core::Song;

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::{AudioChangeImpact, DesktopSession};

/// Tope de la duración, en segundos (el mismo de los fundidos de canción).
pub const MAX_TRANSITION_FADE_SECONDS: f64 = 30.0;

/// Fija (o quita, con 0) el fundido entre `from_id` y `to_id`, que tienen que
/// ser dos canciones seguidas del mismo medley. Cada fundido se recorta al
/// largo de su canción.
pub(super) fn apply_transition_fade(
    song: &mut Song,
    from_id: &str,
    to_id: &str,
    seconds: f64,
) -> Result<(), DesktopError> {
    if !seconds.is_finite() || !(0.0..=MAX_TRANSITION_FADE_SECONDS).contains(&seconds) {
        return Err(DesktopError::AudioCommand(format!(
            "transition fade must be between 0 and {MAX_TRANSITION_FADE_SECONDS} seconds"
        )));
    }
    let from = song
        .regions
        .iter()
        .find(|region| region.id == from_id)
        .ok_or_else(|| DesktopError::RegionNotFound(from_id.to_string()))?;
    let next_id = next_region(song, from).map(|next| next.id.clone());
    if !song.regions.iter().any(|region| region.id == to_id) {
        return Err(DesktopError::RegionNotFound(to_id.to_string()));
    }
    if next_id.as_deref() != Some(to_id) || !flows_into_next(song, from) {
        return Err(DesktopError::AudioCommand(
            "the songs are not consecutive songs of the same medley".into(),
        ));
    }
    for (id, is_out) in [(from_id, true), (to_id, false)] {
        if let Some(region) = song.regions.iter_mut().find(|region| region.id == id) {
            let length = (region.end_seconds - region.start_seconds).max(0.0);
            let value = seconds.min(length);
            if is_out {
                region.master.fade_out_seconds = value;
            } else {
                region.master.fade_in_seconds = value;
            }
        }
    }
    Ok(())
}

impl DesktopSession {
    /// Un solo paso de deshacer.
    pub fn set_song_transition_fade(
        &mut self,
        from_id: &str,
        to_id: &str,
        seconds: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        apply_transition_fade(&mut song, from_id, to_id, seconds)?;
        if self.engine.song() == Some(&song) {
            return Ok(self.snapshot());
        }
        audio.update_live_song_regions(&song)?;
        self.persist_song_update(song, audio, AudioChangeImpact::MixerOnly, true)?;
        Ok(self.snapshot())
    }
}

#[cfg(test)]
#[path = "song_transition_tests.rs"]
mod tests;
