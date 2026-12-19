//! Automatización de tempo que cambia la velocidad del audio: los puntos del
//! carril de tempo (marcas con `source_bpm`). La lógica vive en
//! `libretracks_core::tempo_automation`; aquí se convierten las posiciones de
//! vista (lo que manda el frontend) a fuente, se realinean las canciones
//! siguientes y se publica el cambio al motor como cualquier edición de tempo.

use libretracks_core::tempo_automation::{self, SpeedEditError};
use libretracks_core::{source_seconds_at_view, Song};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::{
    realign_regions_after_warp_tempo_change, song_has_active_warp, timestamp_suffix,
    AudioChangeImpact, DesktopSession, UpdatePhase,
};

pub(super) fn speed_error(error: SpeedEditError) -> DesktopError {
    DesktopError::AudioCommand(
        match error {
            SpeedEditError::OutsideSong => "tempo automation only works inside a song",
            SpeedEditError::BpmOutOfRange => "song bpm must be between 20.0 and 300.0",
            SpeedEditError::MarkerNotFound => "tempo marker not found",
            SpeedEditError::NoNextPoint => "a tempo ramp needs a next point in the same song",
            SpeedEditError::SemitonesOutOfRange => "transpose semitones must be between -12 and 12",
        }
        .into(),
    )
}

pub(super) fn new_marker_id(kind: &str) -> String {
    format!("tempo_marker_{}_{kind}", timestamp_suffix())
}

/// Dónde se edita la velocidad: un punto (marca) o el arranque de una canción.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedPointRef {
    #[serde(default)]
    pub marker_id: Option<String>,
    #[serde(default)]
    pub region_id: Option<String>,
}

fn source_position(song: &Song, point: &SpeedPointRef) -> Result<f64, DesktopError> {
    if let Some(marker_id) = &point.marker_id {
        return song
            .tempo_markers
            .iter()
            .find(|marker| &marker.id == marker_id)
            .map(|marker| marker.start_seconds)
            .ok_or_else(|| DesktopError::AudioCommand("tempo marker not found".into()));
    }
    if let Some(region_id) = &point.region_id {
        return song
            .regions
            .iter()
            .find(|region| &region.id == region_id)
            .map(|region| region.start_seconds)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.clone()));
    }
    Err(DesktopError::AudioCommand("missing tempo point".into()))
}

impl DesktopSession {
    pub(super) fn commit_speed_edit(
        &mut self,
        previous_song: &Song,
        mut song: Song,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        realign_regions_after_warp_tempo_change(previous_song, &mut song);
        let impact = if song_has_active_warp(&song) {
            AudioChangeImpact::TimelineWindow
        } else {
            AudioChangeImpact::TransportOnly
        };
        // Realinear traslada las canciones siguientes: sus cues van con ellas.
        self.persist_song_update_carrying_cues(song, audio, impact, true, UpdatePhase::Commit)?;
        Ok(self.snapshot())
    }

    /// Añade un punto de velocidad en `view_seconds` sin cambiar lo que suena
    /// (luego se arrastra). Si ya hay una marca ahí, la convierte. Opcionalmente
    /// le pone ya un tempo (`bpm`), en un solo paso de deshacer.
    pub fn insert_song_speed_point(
        &mut self,
        view_seconds: f64,
        bpm: Option<f64>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        let source = source_seconds_at_view(&song, view_seconds).max(0.0);
        tempo_automation::insert_speed_marker(&mut song, source, &new_marker_id)
            .map_err(speed_error)?;
        if let Some(bpm) = bpm {
            tempo_automation::set_speed_bpm(&mut song, source, bpm, &new_marker_id)
                .map_err(speed_error)?;
        }
        self.commit_speed_edit(&previous_song, song, audio)
    }

    /// El tempo que suena desde un punto de velocidad o desde el arranque de
    /// una canción: el audio cambia de velocidad hasta el siguiente punto.
    pub fn set_song_speed_bpm(
        &mut self,
        point: &SpeedPointRef,
        bpm: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        let source = source_position(&song, point)?;
        tempo_automation::set_speed_bpm(&mut song, source, bpm, &new_marker_id)
            .map_err(speed_error)?;
        self.commit_speed_edit(&previous_song, song, audio)
    }

    /// Rampa del carril de tempo desde un punto (marca o arranque de canción)
    /// hasta el siguiente de la misma canción: el audio desliza de un tempo al
    /// otro. Un solo paso de deshacer.
    pub fn set_song_speed_ramp(
        &mut self,
        point: &SpeedPointRef,
        ramp: bool,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        let source = source_position(&song, point)?;
        tempo_automation::set_speed_ramp(&mut song, source, ramp, &new_marker_id)
            .map_err(speed_error)?;
        self.commit_speed_edit(&previous_song, song, audio)
    }

    /// Convierte una marca en punto de velocidad (`true`) o la deja solo
    /// describiendo la grabación (`false`). Convertir no cambia lo que suena;
    /// quitarlo devuelve el audio al ritmo anterior.
    pub fn set_song_tempo_marker_speed(
        &mut self,
        marker_id: &str,
        changes_speed: bool,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        let marker = song
            .tempo_markers
            .iter()
            .find(|marker| marker.id == marker_id)
            .cloned()
            .ok_or_else(|| DesktopError::AudioCommand("tempo marker not found".into()))?;
        if marker.source_bpm.is_some() == changes_speed {
            return Ok(self.snapshot());
        }
        if changes_speed {
            tempo_automation::insert_speed_marker(&mut song, marker.start_seconds, &new_marker_id)
                .map_err(speed_error)?;
        } else {
            tempo_automation::clear_speed_marker(&mut song, marker_id).map_err(speed_error)?;
        }
        self.commit_speed_edit(&previous_song, song, audio)
    }

    /// «Desde aquí»: el tempo (`bpm`, cambia la velocidad del audio) y/o el
    /// tono (`semitones`, transposición total, sin cambiar la velocidad) que
    /// suenan desde `view_seconds`. Un solo paso de deshacer.
    pub fn apply_song_changes_at(
        &mut self,
        view_seconds: f64,
        bpm: Option<f64>,
        semitones: Option<i32>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        let source = source_seconds_at_view(&song, view_seconds).max(0.0);
        if let Some(bpm) = bpm {
            tempo_automation::insert_speed_marker(&mut song, source, &new_marker_id)
                .map_err(speed_error)?;
            tempo_automation::set_speed_bpm(&mut song, source, bpm, &new_marker_id)
                .map_err(speed_error)?;
        }
        if let Some(semitones) = semitones {
            tempo_automation::set_pitch_change(&mut song, source, semitones, &new_marker_id)
                .map_err(speed_error)?;
        }
        self.commit_speed_edit(&previous_song, song, audio)
    }

    /// Cambia los semitonos y/o la posición (vista) de un cambio de tono. Un
    /// paso de deshacer. Para el carril de tono.
    pub fn update_song_pitch_change(
        &mut self,
        change_id: &str,
        semitones: Option<i32>,
        view_seconds: Option<f64>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        let source = view_seconds.map(|view| source_seconds_at_view(&song, view).max(0.0));
        tempo_automation::update_pitch_change(&mut song, change_id, semitones, source)
            .map_err(speed_error)?;
        self.commit_speed_edit(&previous_song, song, audio)
    }

    /// Borra un cambio de tono: desde ahí vuelve el tono anterior.
    pub fn delete_song_pitch_change(
        &mut self,
        change_id: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        tempo_automation::delete_pitch_change(&mut song, change_id).map_err(speed_error)?;
        self.commit_speed_edit(&previous_song, song, audio)
    }

    /// Mueve un punto de velocidad a `view_seconds` (dentro de su canción) y,
    /// con `bpm`, le pone ese tempo en el mismo paso de deshacer.
    pub fn move_song_speed_point(
        &mut self,
        marker_id: &str,
        view_seconds: f64,
        bpm: Option<f64>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.engine.song().cloned().ok_or(DesktopError::NoSongLoaded)?;
        let previous_song = song.clone();
        // Vista → fuente contra la canción de antes del cambio, como el resto
        // de ediciones de marcas.
        let source = source_seconds_at_view(&song, view_seconds).max(0.0);
        tempo_automation::move_speed_marker(&mut song, marker_id, source).map_err(speed_error)?;
        // Mover y cambiar el tempo en el mismo arrastre: un solo paso.
        if let Some(bpm) = bpm {
            tempo_automation::set_speed_bpm(&mut song, source, bpm, &new_marker_id)
                .map_err(speed_error)?;
        }
        self.commit_speed_edit(&previous_song, song, audio)
    }
}

/// Borrar una marca de velocidad conserva el tempo grabado de las marcas que
/// la describen (ver `delete_speed_marker`). Lo usa `delete_song_tempo_marker`.
pub(super) fn delete_speed_marker_in(song: &mut Song, marker_id: &str) -> Result<(), DesktopError> {
    tempo_automation::delete_speed_marker(song, marker_id).map_err(speed_error)
}

/// Cambiar el tempo de una marca de velocidad desde el menú de siempre
/// («Cambiar BPM») es mover su punto: el audio cambia de velocidad.
pub(super) fn set_speed_marker_bpm_in(
    song: &mut Song,
    marker_start: f64,
    bpm: f64,
) -> Result<(), DesktopError> {
    tempo_automation::set_speed_bpm(song, marker_start, bpm, &new_marker_id).map_err(speed_error)
}
