//! Song volume from an automation cue (`AutomationAction::SetSongVolume`).
//!
//! It is the song's own fader moved by a cue: the target goes to the model at
//! once, like a track's mix, with no undo entry, and the engine walks there
//! sample by sample. The song is the one the cue sits in, whatever the
//! playhead is on.

use libretracks_core::Song;

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;

use super::DesktopSession;

/// The song a cue at `seconds` belongs to. Inside a crossfade two songs share
/// the spot and it belongs to the one coming in.
pub(crate) fn song_region_id_at(song: &Song, seconds: f64) -> Option<String> {
    song.regions
        .iter()
        .filter(|region| seconds >= region.start_seconds && seconds < region.end_seconds)
        .max_by(|left, right| left.start_seconds.total_cmp(&right.start_seconds))
        .map(|region| region.id.clone())
}

impl DesktopSession {
    pub(super) fn apply_song_volume(
        &mut self,
        anchor_seconds: f64,
        volume: f64,
        ramp_seconds: f64,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        let Some(region_id) = self
            .engine
            .song()
            .and_then(|song| song_region_id_at(song, anchor_seconds))
        else {
            return Ok(());
        };
        audio.ramp_live_region_master_gain(&region_id, volume as f32, ramp_seconds)?;
        let song = self.engine.song_mut()?;
        if let Some(region) = song.regions.iter_mut().find(|region| region.id == region_id) {
            region.master.gain = volume;
        }
        self.bump_mix_revision();
        Ok(())
    }
}
