//! Crear un medley: varias canciones del setlist que suenan de corrido.
//!
//! El asistente de medley no inventa estructuras nuevas: combina lo que la
//! sesión ya sabe hacer, en un solo paso de deshacer.
//!
//! 1. Las secciones elegidas de cada canción se escriben como un arreglo
//!    («Medley: nombre»), así que el original queda guardado y se puede volver
//!    a él desde el editor de arreglos.
//! 2. Las canciones se ponen seguidas en el orden del medley.
//! 3. Cada una se transpone lo que el asistente calculó (el frontend propone
//!    los semitonos para enlazar tonos; aquí solo se aplican).
//! 4. Con un tempo común, cada canción ARRANCA a ese tempo (un punto de
//!    velocidad en su inicio: el audio cambia de velocidad, no de tono).
//! 5. Todas llevan el nombre del medley: el motor no hace la pausa ni el vamp
//!    entre canciones del mismo medley.
//! 6. Se quitan los huecos entre ellas: una empieza donde acaba la anterior.

use libretracks_core::medley::normalized_medley_name;
use libretracks_core::{tempo_automation, Arrangement, ArrangementBlock, Song};
use serde::Deserialize;

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::view::{song_structure_to_summary, StructureSectionSummary};
use crate::models::TransportSnapshot;

use super::song_structure::capture_into;
use super::tempo_automation::{new_marker_id, speed_error};
use super::{
    realign_regions_after_warp_tempo_change, sort_song_regions, AudioChangeImpact, DesktopSession,
    UpdatePhase,
};

/// Una canción del medley.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MedleySongPlan {
    pub region_id: String,
    /// Secciones (ids de marca del original) que suenan, en orden. `None` =
    /// la canción tal como está ahora (con su arreglo, si tiene uno aplicado).
    #[serde(default)]
    pub section_marker_ids: Option<Vec<String>>,
    /// Transposición total de la canción en el medley. `None` = no se toca.
    #[serde(default)]
    pub transpose_semitones: Option<i32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MedleyPlan {
    pub name: String,
    pub songs: Vec<MedleySongPlan>,
    /// Tempo con el que arranca cada canción. `None` = cada una el suyo.
    #[serde(default)]
    pub target_bpm: Option<f64>,
    /// Quitar los huecos entre canciones (por defecto, sí).
    #[serde(default = "default_true")]
    pub close_gaps: bool,
    /// Fundido entre canciones, en segundos (plan crossfade, paso 01). `None`
    /// = no se toca; `0` = quita los fundidos de las uniones.
    #[serde(default)]
    pub crossfade_seconds: Option<f64>,
    /// Crossfade con solape entre canciones, en segundos (plan crossfade, paso
    /// 03): la siguiente empieza mientras la anterior acaba. `None` = no se
    /// toca; `0` = quita los solapes de las uniones.
    #[serde(default)]
    pub overlap_seconds: Option<f64>,
}

fn default_true() -> bool {
    true
}

/// Huecos más cortos que esto ya cuentan como canciones pegadas.
const GAP_EPS: f64 = 1e-4;

impl DesktopSession {
    /// Las secciones de una canción tal como las vería el editor de arreglos,
    /// SIN capturar nada: si la canción aún no tiene original, se calcula
    /// sobre una copia. Para elegir secciones en el asistente de medley.
    pub fn song_sections_preview(
        &self,
        region_id: &str,
    ) -> Result<Vec<StructureSectionSummary>, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let has_structure = song
            .regions
            .iter()
            .find(|region| region.id == region_id)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?
            .structure
            .is_some();
        if !has_structure {
            capture_into(&mut song, &self.automation.cues, region_id)?;
        }
        let region = song
            .regions
            .iter()
            .find(|region| region.id == region_id)
            .ok_or_else(|| DesktopError::RegionNotFound(region_id.to_string()))?;
        Ok(region
            .structure
            .as_ref()
            .map(|structure| song_structure_to_summary(&song, region, structure).sections)
            .unwrap_or_default())
    }

    /// Crea (o rehace) un medley con `plan`. Todo es un solo paso de deshacer;
    /// si algo falla a medias, la sesión vuelve a como estaba.
    pub fn create_medley(
        &mut self,
        plan: MedleyPlan,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let before = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let name = validate_plan(&before, &plan)?;

        let outcome = self.build_medley(&plan, &name, audio);
        let changed = self.collapse_history_since(&before);
        match outcome {
            Ok(()) => Ok(self.snapshot()),
            Err(error) => {
                if changed {
                    // Lo que se hizo antes del fallo es un solo paso: deshacerlo.
                    self.undo_action(audio)?;
                    self.redo_stack.clear();
                }
                Err(error)
            }
        }
    }

    /// Pone (o quita, con `None`) el nombre de medley de varias canciones. Un
    /// paso de deshacer. «Deshacer medley» lo quita de todas las suyas.
    pub fn set_songs_medley(
        &mut self,
        region_ids: &[String],
        name: Option<&str>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self.structural_song()?;
        let previous = song.clone();
        let name = normalized_medley_name(name);
        for id in region_ids {
            let region = song
                .regions
                .iter_mut()
                .find(|region| &region.id == id)
                .ok_or_else(|| DesktopError::RegionNotFound(id.clone()))?;
            region.medley = name.clone();
        }
        if name.is_none() {
            // Deshacer el medley también devuelve cada canción a su tempo
            // grabado: el tempo común del medley era parte de él.
            for id in region_ids {
                let start = song
                    .regions
                    .iter()
                    .find(|region| &region.id == id)
                    .map(|region| region.start_seconds)
                    .ok_or_else(|| DesktopError::RegionNotFound(id.clone()))?;
                let (sounding, recorded) = tempo_automation::tempos_at(&song, start);
                if (sounding - recorded).abs() > 1e-6 {
                    tempo_automation::set_speed_bpm(&mut song, start, recorded, &new_marker_id)
                        .map_err(speed_error)?;
                }
            }
            realign_regions_after_warp_tempo_change(&previous, &mut song);
        }
        if song == previous {
            return Ok(self.snapshot());
        }
        // El motor lee el medley en las regiones (`flows_into_next`): con
        // TimelineWindow se las manda en vivo, y parado entran en el próximo
        // Play porque la firma de sesión incluye el medley. TransportOnly
        // (lo que daría commit_speed_edit sin warp) solo manda el tempo.
        self.persist_song_update_carrying_cues(
            song,
            audio,
            AudioChangeImpact::TimelineWindow,
            true,
            UpdatePhase::Commit,
        )?;
        Ok(self.snapshot())
    }

    fn build_medley(
        &mut self,
        plan: &MedleyPlan,
        name: &str,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        // 0. Con tempo común, la guardia del arreglo rechaza el punto de
        //    velocidad en una canción con arreglo aplicado (cambia el tempo de
        //    su contenido). Se vuelve antes al original, se pone el tempo y
        //    el arreglo se aplica después: aplicarlo recaptura el original,
        //    que ya lleva el tempo nuevo.
        let mut reapply: Vec<(String, String)> = Vec::new();
        if plan.target_bpm.is_some() {
            for entry in &plan.songs {
                let applied = self
                    .current_song()?
                    .regions
                    .iter()
                    .find(|region| region.id == entry.region_id)
                    .and_then(|region| region.structure.as_ref())
                    .and_then(|structure| structure.applied_arrangement_id.clone());
                if let Some(applied) = applied {
                    self.apply_song_arrangement(&entry.region_id, None, audio)?;
                    reapply.push((entry.region_id.clone(), applied));
                }
            }
        }

        // 1. Tempo de arranque y nombre del medley, en una edición (antes que
        //    los arreglos: ver el paso 0).
        let mut song = self.current_song()?;
        let previous = song.clone();
        for entry in &plan.songs {
            if let Some(bpm) = plan.target_bpm {
                let start = song
                    .regions
                    .iter()
                    .find(|region| region.id == entry.region_id)
                    .map(|region| region.start_seconds)
                    .ok_or_else(|| DesktopError::RegionNotFound(entry.region_id.clone()))?;
                tempo_automation::insert_speed_marker(&mut song, start, &new_marker_id)
                    .map_err(speed_error)?;
                tempo_automation::set_speed_bpm(&mut song, start, bpm, &new_marker_id)
                    .map_err(speed_error)?;
            }
            if let Some(region) = song
                .regions
                .iter_mut()
                .find(|region| region.id == entry.region_id)
            {
                region.medley = Some(name.to_string());
            }
        }
        if song != previous {
            // Como commit_speed_edit, pero siempre con TimelineWindow: el
            // nombre del medley tiene que llegar a las regiones del motor
            // aunque la canción no tenga warp (ver set_songs_medley).
            realign_regions_after_warp_tempo_change(&previous, &mut song);
            self.persist_song_update_carrying_cues(
                song,
                audio,
                AudioChangeImpact::TimelineWindow,
                true,
                UpdatePhase::Commit,
            )?;
        }

        // 2. Secciones elegidas → arreglo «Medley: nombre», aplicado. Las
        //    que no eligen secciones recuperan el arreglo que tenían.
        for entry in &plan.songs {
            let previous = reapply
                .iter()
                .find(|(id, _)| id == &entry.region_id)
                .map(|(_, arrangement)| arrangement.as_str());
            let Some(sections) = entry
                .section_marker_ids
                .as_ref()
                .filter(|sections| !sections.is_empty())
            else {
                if let Some(arrangement) = previous {
                    self.apply_song_arrangement(&entry.region_id, Some(arrangement), audio)?;
                }
                continue;
            };
            if self.applied_blocks_are(&entry.region_id, sections) {
                continue;
            }
            let arrangement = Arrangement {
                id: format!("medley_{}", entry.region_id),
                name: format!("Medley: {name}"),
                blocks: sections
                    .iter()
                    .enumerate()
                    .map(|(index, section)| ArrangementBlock {
                        id: format!("medley_block_{index}_{section}"),
                        section_marker_id: section.clone(),
                        content: None,
                    })
                    .collect(),
            };
            self.save_song_arrangement(&entry.region_id, arrangement, true, audio)?;
        }

        // 3. Seguidas, en el orden del medley, donde estaba la primera.
        let start_index = {
            let song = self.current_song()?;
            let mut regions = song.regions.clone();
            sort_song_regions(&mut regions);
            regions
                .iter()
                .position(|region| plan.songs.iter().any(|entry| entry.region_id == region.id))
                .unwrap_or(0)
        };
        for (offset, entry) in plan.songs.iter().enumerate() {
            self.reorder_song_region(&entry.region_id, start_index + offset, audio)?;
        }

        // 4. Transposición de cada canción.
        for entry in &plan.songs {
            let Some(semitones) = entry.transpose_semitones else {
                continue;
            };
            let current = self
                .current_song()?
                .regions
                .iter()
                .find(|region| region.id == entry.region_id)
                .map(|region| region.transpose_semitones);
            if current != Some(semitones) {
                self.update_song_region_transpose(&entry.region_id, semitones, audio)?;
            }
        }

        // 5. Sin huecos: cada una empieza donde acaba la anterior.
        if plan.close_gaps {
            for pair in plan.songs.windows(2) {
                let song = self.current_song()?;
                let end_of = |id: &str| {
                    song.regions
                        .iter()
                        .find(|region| region.id == id)
                        .map(|region| (region.start_seconds, region.end_seconds))
                };
                let (Some((_, previous_end)), Some((start, _))) =
                    (end_of(&pair[0].region_id), end_of(&pair[1].region_id))
                else {
                    continue;
                };
                let gap = start - previous_end;
                if gap > GAP_EPS {
                    self.move_song_region(&pair[1].region_id, -gap, audio)?;
                }
            }
        }
        // 6. Fundido entre canciones: la saliente baja y la entrante sube.
        if let Some(seconds) = plan.crossfade_seconds {
            for pair in plan.songs.windows(2) {
                self.set_song_transition_fade(&pair[0].region_id, &pair[1].region_id, seconds, audio)?;
            }
        }
        // 7. Crossfade con solape, después de pegar: cada unión adelanta lo
        //    que sigue, así que se aplican en orden.
        if let Some(seconds) = plan.overlap_seconds {
            for pair in plan.songs.windows(2) {
                self.set_song_crossfade(&pair[1].region_id, Some(seconds), audio)?;
            }
        }
        Ok(())
    }

    fn current_song(&self) -> Result<Song, DesktopError> {
        // Forma de fichero (crossfades cerrados): el asistente razona con
        // canciones pegadas; persistir vuelve a abrir las ventanas vigentes.
        self.structural_song()
    }

    /// `true` si la canción ya tiene aplicado un arreglo con exactamente
    /// esas secciones (rehacer el medley no crea arreglos de más).
    fn applied_blocks_are(&self, region_id: &str, sections: &[String]) -> bool {
        let Some(song) = self.engine.song() else {
            return false;
        };
        let Some(structure) = song
            .regions
            .iter()
            .find(|region| region.id == region_id)
            .and_then(|region| region.structure.as_ref())
        else {
            return false;
        };
        let Some(applied) = structure.applied_arrangement_id.as_deref() else {
            return false;
        };
        structure
            .arrangements
            .iter()
            .find(|arrangement| arrangement.id == applied)
            .is_some_and(|arrangement| {
                arrangement
                    .blocks
                    .iter()
                    .map(|block| &block.section_marker_id)
                    .eq(sections.iter())
            })
    }

    /// Junta en UNA entrada de deshacer todo lo apilado desde `before`: quita
    /// las entradas de los pasos intermedios y deja solo la de `before`.
    /// Devuelve si la sesión cambió.
    fn collapse_history_since(&mut self, before: &Song) -> bool {
        let changed = self.engine.song().is_some_and(|song| song != before);
        if let Some(index) = self.undo_stack.iter().rposition(|entry| &entry.song == before) {
            self.undo_stack.truncate(index);
        }
        if changed {
            self.undo_stack.push(before.clone().into());
            if self.undo_stack.len() > 50 {
                self.undo_stack.remove(0);
            }
        }
        changed
    }
}

/// Nombre normalizado del medley, o el error que verá el usuario.
fn validate_plan(song: &Song, plan: &MedleyPlan) -> Result<String, DesktopError> {
    let name = normalized_medley_name(Some(&plan.name))
        .ok_or_else(|| DesktopError::AudioCommand("el medley necesita un nombre".into()))?;
    if plan.songs.len() < 2 {
        return Err(DesktopError::AudioCommand(
            "un medley necesita al menos dos canciones".into(),
        ));
    }
    for (index, entry) in plan.songs.iter().enumerate() {
        if !song.regions.iter().any(|region| region.id == entry.region_id) {
            return Err(DesktopError::RegionNotFound(entry.region_id.clone()));
        }
        if plan.songs[..index]
            .iter()
            .any(|other| other.region_id == entry.region_id)
        {
            return Err(DesktopError::AudioCommand(
                "una canción aparece dos veces en el medley".into(),
            ));
        }
    }
    if let Some(seconds) = plan.crossfade_seconds {
        if !seconds.is_finite() || !(0.0..=30.0).contains(&seconds) {
            return Err(DesktopError::AudioCommand(
                "crossfade must be between 0 and 30 seconds".into(),
            ));
        }
    }
    if let Some(seconds) = plan.overlap_seconds {
        if !seconds.is_finite() || !(0.0..=30.0).contains(&seconds) {
            return Err(DesktopError::AudioCommand(
                "overlap must be between 0 and 30 seconds".into(),
            ));
        }
    }
    if let Some(bpm) = plan.target_bpm {
        if !(20.0..=300.0).contains(&bpm) || !bpm.is_finite() {
            return Err(DesktopError::AudioCommand(
                "song bpm must be between 20.0 and 300.0".into(),
            ));
        }
    }
    Ok(name)
}

#[cfg(test)]
#[path = "medley_tests.rs"]
mod tests;
