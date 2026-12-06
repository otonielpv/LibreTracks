//! Los datos de una canción recién cargada que pide el diálogo «Datos de la
//! canción»: su tempo, su compás y su escala (mayor o menor), los de la
//! GRABACIÓN. Con ellos se sabe cómo transponer (la escala da el punto de
//! partida) y la cuadrícula cae en su pulso. Un solo paso de deshacer.

use libretracks_core::{KeyMap, Song, TempoMarker, TimeSignatureMarker};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::{
    realign_regions_after_warp_tempo_change, timestamp_suffix, validate_time_signature,
    AudioChangeImpact, DesktopSession, UpdatePhase,
};

const EPS: f64 = 0.0001;

/// Aplica los datos a la canción. `bpm` describe la grabación: no estira el
/// audio (si la canción ya tiene warp, su tempo original no se toca aquí).
pub(super) fn apply_song_region_info(
    song: &mut Song,
    region_id: &str,
    bpm: Option<f64>,
    signature: Option<&str>,
    key: Option<Option<String>>,
) -> Result<bool, DesktopError> {
    let region = song
        .regions
        .iter()
        .find(|region| region.id == region_id)
        .cloned()
        .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?;
    let start = region.start_seconds;
    let mut tempo_changed = false;

    if let Some(bpm) = bpm {
        if !bpm.is_finite() || !(20.0..=300.0).contains(&bpm) {
            return Err(DesktopError::AudioCommand(
                "song bpm must be between 20.0 and 300.0".into(),
            ));
        }
        if !region.warp_enabled {
            // La canción siguiente conserva su tempo si lo heredaba de esta.
            libretracks_core::tempo_automation::pin_next_region_tempo(song, &region, &|kind| {
                format!("tempo_marker_{}_{kind}", timestamp_suffix())
            });
            if start <= EPS {
                song.bpm = bpm;
            } else if let Some(marker) = song
                .tempo_markers
                .iter_mut()
                .find(|marker| (marker.start_seconds - start).abs() < EPS)
            {
                marker.bpm = bpm;
            } else {
                song.tempo_markers.push(TempoMarker {
                    id: format!("tempo_marker_{}", timestamp_suffix()),
                    start_seconds: start,
                    bpm,
                    ramp: false,
                    source_bpm: None,
                });
                song.tempo_markers
                    .sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
            }
            tempo_changed = true;
        }
    }

    if let Some(signature) = signature {
        validate_time_signature(signature)?;
        pin_next_region_signature(song, &region);
        if start <= EPS {
            song.time_signature = signature.to_string();
        } else if let Some(marker) = song
            .time_signature_markers
            .iter_mut()
            .find(|marker| (marker.start_seconds - start).abs() < EPS)
        {
            marker.signature = signature.to_string();
        } else {
            song.time_signature_markers.push(TimeSignatureMarker {
                id: format!("time_signature_marker_{}", timestamp_suffix()),
                start_seconds: start,
                signature: signature.to_string(),
            });
            song.time_signature_markers
                .sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
        }
        tempo_changed = true;
    }

    if let Some(key) = key {
        let key = key
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if let Some(region) = song.regions.iter_mut().find(|region| region.id == region_id) {
            region.set_key_map(KeyMap {
                key,
                changes: region.key_changes.clone(),
            });
        }
    }
    Ok(tempo_changed)
}

/// Como `pin_next_region_tempo`, con el compás: la canción siguiente conserva
/// el suyo si lo heredaba de esta.
fn pin_next_region_signature(song: &mut Song, region: &libretracks_core::SongRegion) {
    let next_start = song
        .regions
        .iter()
        .map(|other| other.start_seconds)
        .filter(|start| *start >= region.end_seconds - EPS)
        .fold(f64::INFINITY, f64::min);
    if !next_start.is_finite()
        || song
            .time_signature_markers
            .iter()
            .any(|marker| (marker.start_seconds - next_start).abs() < EPS)
    {
        return;
    }
    let signature = song
        .time_signature_markers
        .iter()
        .filter(|marker| marker.start_seconds <= next_start + EPS)
        .max_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds))
        .map(|marker| marker.signature.clone())
        .unwrap_or_else(|| song.time_signature.clone());
    song.time_signature_markers.push(TimeSignatureMarker {
        id: format!("time_signature_marker_{}_next", timestamp_suffix()),
        start_seconds: next_start,
        signature,
    });
    song.time_signature_markers
        .sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
}

impl DesktopSession {
    /// Tempo, compás y escala de la grabación de una canción (el diálogo que
    /// sale al cargarla). Cada dato es opcional; un solo paso de deshacer.
    pub fn set_song_region_info(
        &mut self,
        region_id: &str,
        bpm: Option<f64>,
        signature: Option<String>,
        key: Option<Option<String>>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        let tempo_changed =
            apply_song_region_info(&mut song, region_id, bpm, signature.as_deref(), key)?;
        if tempo_changed {
            realign_regions_after_warp_tempo_change(&previous_song, &mut song);
        }
        let impact = if tempo_changed {
            AudioChangeImpact::TimelineWindow
        } else {
            AudioChangeImpact::TransportOnly
        };
        self.persist_song_update_carrying_cues(song, audio, impact, true, UpdatePhase::Commit)?;
        Ok(self.snapshot())
    }
}
