//! Biblioteca de cues: sacar de la sesión abierta los clips MIDI y los cues de
//! automatización como elementos portables (plan `cue-library`, paso 02).
//!
//! No guarda nada: devuelve los [`CueItem`] y guardar es otro comando
//! (`save_cue_item`), de modo que la interfaz puede dejar elegir grupo y
//! nombre antes.

use libretracks_core::cue_library::{automation_cue_to_item, midi_clip_to_item, CueItem};
use libretracks_project::cue_library::new_entry_id;

use crate::infra::error::DesktopError;

use super::DesktopSession;

impl DesktopSession {
    /// Los clips MIDI y los cues de automatización pedidos, como elementos
    /// sin ids de esta sesión (D4). Primero los clips, en el orden dado, y
    /// después los cues. Un id que no existe es un error: no se devuelve la
    /// mitad en silencio.
    pub fn capture_cue_items(
        &self,
        clip_ids: &[String],
        cue_ids: &[String],
    ) -> Result<Vec<CueItem>, DesktopError> {
        let song = self.engine.song().ok_or(DesktopError::NoSongLoaded)?;
        let mut items = Vec::with_capacity(clip_ids.len() + cue_ids.len());
        for id in clip_ids {
            let clip = song
                .midi_clips
                .iter()
                .find(|clip| &clip.id == id)
                .ok_or_else(|| DesktopError::ClipNotFound(id.clone()))?;
            items.push(midi_clip_to_item(song, clip, &new_entry_id("item"), ""));
        }
        for id in cue_ids {
            let cue = self
                .automation
                .cues
                .iter()
                .find(|cue| &cue.id == id)
                .ok_or_else(|| DesktopError::CueNotFound(id.clone()))?;
            items.push(automation_cue_to_item(
                song,
                &self.automation.mix_scenes,
                cue,
                &new_entry_id("item"),
                "",
            ));
        }
        Ok(items)
    }
}
