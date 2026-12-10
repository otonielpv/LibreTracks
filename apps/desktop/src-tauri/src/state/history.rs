//! Undo/redo history on `DesktopSession`. Snapshots of the `Song` are pushed
//! onto an undo stack on each structural edit; `undo_action`/`redo_action` swap
//! between the stacks and reload the engine. The live-drag anchor and the
//! transpose-history grouping keep a burst of realtime edits collapsed into a
//! single undo entry. The history helpers here are `pub(super)` because the
//! arrangement/regions edits call them at mutation time.

use std::time::{Duration, Instant};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use libretracks_core::mix_scene::MixScene;
use libretracks_core::{AutomationCue, Song};

use super::{
    AudioChangeImpact, DesktopSession, TransposeHistoryGroup, TransposeHistoryTarget, UpdatePhase,
    MAX_TRACK_GAIN,
};

/// Lo que un paso cambió en la automatización: las cues y escenas que añadió y
/// las cues que quitó. Es un delta (por id) y no una foto de la lista, para que
/// deshacer solo quite lo del paso y no se lleve por delante lo que la persona
/// haya hecho a mano después (esas ediciones no apilan historial).
#[derive(Debug, Clone, Default)]
pub(crate) struct CueDelta {
    pub(super) added: Vec<AutomationCue>,
    pub(super) removed: Vec<AutomationCue>,
    pub(super) scenes_added: Vec<MixScene>,
}

impl CueDelta {
    /// Lo que cambia entre dos listas de cues (por id) y las escenas nuevas.
    pub(super) fn between(
        old_cues: &[AutomationCue],
        new_cues: &[AutomationCue],
        old_scenes: &[MixScene],
        new_scenes: &[MixScene],
    ) -> Self {
        Self {
            added: new_cues
                .iter()
                .filter(|cue| old_cues.iter().all(|old| old.id != cue.id))
                .cloned()
                .collect(),
            removed: old_cues
                .iter()
                .filter(|cue| new_cues.iter().all(|new| new.id != cue.id))
                .cloned()
                .collect(),
            scenes_added: new_scenes
                .iter()
                .filter(|scene| old_scenes.iter().all(|old| old.id != scene.id))
                .cloned()
                .collect(),
        }
    }

    /// Aplica el delta hacia delante (`reverse = false`: rehacer) o al revés
    /// (`reverse = true`: deshacer) sobre `cues` y `scenes`.
    fn apply(&self, cues: &mut Vec<AutomationCue>, scenes: &mut Vec<MixScene>, reverse: bool) {
        let (to_remove, to_add) = if reverse {
            (&self.added, &self.removed)
        } else {
            (&self.removed, &self.added)
        };
        cues.retain(|cue| to_remove.iter().all(|gone| gone.id != cue.id));
        for cue in to_add {
            if cues.iter().all(|present| present.id != cue.id) {
                cues.push(cue.clone());
            }
        }
        cues.sort_by(|left, right| left.at_seconds.total_cmp(&right.at_seconds));
        if reverse {
            scenes.retain(|scene| self.scenes_added.iter().all(|gone| gone.id != scene.id));
        } else {
            for scene in &self.scenes_added {
                if scenes.iter().all(|present| present.id != scene.id) {
                    scenes.push(scene.clone());
                }
            }
        }
    }
}

/// Una entrada de deshacer/rehacer: la canción y, solo cuando el paso también
/// cambió la automatización (colocar desde la biblioteca de cues), el delta de
/// cues. Sin él (`None`) deshacer no toca las cues, como siempre: las
/// ediciones de cues a mano no se deshacen. Una sola pila (plan `cue-library`,
/// paso 05).
#[derive(Debug, Clone)]
pub(crate) struct HistoryEntry {
    pub(super) song: Song,
    pub(super) cues: Option<CueDelta>,
}

impl From<Song> for HistoryEntry {
    fn from(song: Song) -> Self {
        Self { song, cues: None }
    }
}

impl DesktopSession {
    /// How many undo steps exist now. The assistant's compound tools read it
    /// before and call [`Self::collapse_undo_since`] after, so one tool is
    /// one undo step however many commands it ran (plan mcp-server, D11).
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    /// Merge every undo step pushed after `depth` into one: the oldest of
    /// them holds the state BEFORE the tool started, which is what undo must
    /// restore. A no-op when at most one step was added.
    pub fn collapse_undo_since(&mut self, depth: usize) {
        if self.undo_stack.len() > depth + 1 {
            self.undo_stack.truncate(depth + 1);
        }
    }

    pub(super) fn capture_live_history_anchor(&mut self) {
        if self.live_history_anchor.is_none() {
            self.live_history_anchor = self.engine.song().cloned();
        }
    }

    pub(super) fn push_history_entry(&mut self) {
        let history_entry = self
            .live_history_anchor
            .take()
            .or_else(|| self.engine.song().cloned());

        if let Some(song) = history_entry {
            self.undo_stack.push(song.into());
            if self.undo_stack.len() > 50 {
                self.undo_stack.remove(0);
            }
        }
    }

    /// Como [`Self::push_history_entry`], pero la entrada recuerda también el
    /// delta de cues del paso para que deshacer lo revierta (colocar cues, paso 05).
    pub(super) fn push_history_entry_with_cues(&mut self, delta: CueDelta) {
        self.push_history_entry();
        if let Some(entry) = self.undo_stack.last_mut() {
            entry.cues = Some(delta);
        }
    }

    pub(super) fn should_record_transpose_history(
        &mut self,
        target: TransposeHistoryTarget,
    ) -> bool {
        let now = Instant::now();
        let should_group = self.transpose_history_group.as_ref().is_some_and(|group| {
            group.target == target
                && now.duration_since(group.recorded_at) <= Duration::from_millis(750)
        });

        self.transpose_history_group = Some(TransposeHistoryGroup {
            target,
            recorded_at: now,
        });

        !should_group
    }

    pub(super) fn update_loaded_track(
        &mut self,
        track_id: &str,
        name: Option<&str>,
        volume: Option<f64>,
        pan: Option<f64>,
        muted: Option<bool>,
        solo: Option<bool>,
        audio_to: Option<&str>,
    ) -> Result<(), DesktopError> {
        let track = self
            .engine
            .song_mut()?
            .tracks
            .iter_mut()
            .find(|track| track.id == track_id)
            .ok_or_else(|| DesktopError::TrackNotFound(track_id.to_string()))?;

        if let Some(name) = name {
            let trimmed_name = name.trim();
            if trimmed_name.is_empty() {
                return Err(DesktopError::AudioCommand(
                    "track name must not be empty".into(),
                ));
            }
            track.name = trimmed_name.to_string();
        }

        if let Some(volume) = volume {
            track.volume = volume.clamp(0.0, MAX_TRACK_GAIN);
        }

        if let Some(pan) = pan {
            track.pan = pan.clamp(-1.0, 1.0);
        }

        if let Some(muted) = muted {
            track.muted = muted;
        }

        if let Some(solo) = solo {
            track.solo = solo;
        }

        if let Some(audio_to) = audio_to {
            let trimmed = audio_to.trim();
            track.audio_to = if trimmed.is_empty() {
                "master".to_string()
            } else {
                trimmed.to_ascii_lowercase()
            };
        }

        self.transpose_history_group = None;

        Ok(())
    }

    pub fn undo_action(
        &mut self,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.live_history_anchor = None;
        self.transpose_history_group = None;
        let Some(previous) = self.undo_stack.pop() else {
            return Ok(self.snapshot());
        };

        let current_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        self.redo_stack.push(HistoryEntry {
            song: current_song,
            cues: previous.cues.clone(),
        });

        self.restore_history_entry(previous, true, audio)?;
        Ok(self.snapshot())
    }

    pub fn redo_action(
        &mut self,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.live_history_anchor = None;
        self.transpose_history_group = None;
        let Some(next) = self.redo_stack.pop() else {
            return Ok(self.snapshot());
        };

        let current_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        self.undo_stack.push(HistoryEntry {
            song: current_song,
            cues: next.cues.clone(),
        });
        if self.undo_stack.len() > 50 {
            self.undo_stack.remove(0);
        }

        self.restore_history_entry(next, false, audio)?;
        Ok(self.snapshot())
    }

    /// Devuelve la sesión al estado de la entrada. Con delta de cues se aplica
    /// (al revés al deshacer) junto a la canción (todo o nada); sin él las cues
    /// de automatización de las canciones que el deshacer devuelve a su sitio
    /// se arrastran, porque el historial sólo apilaba `Song`.
    fn restore_history_entry(
        &mut self,
        entry: HistoryEntry,
        reverse: bool,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        match entry.cues {
            Some(delta) => {
                let mut automation = self.automation.clone();
                delta.apply(&mut automation.cues, &mut automation.mix_scenes, reverse);
                self.persist_song_and_automation(
                    entry.song,
                    Some(automation),
                    audio,
                    AudioChangeImpact::StructureRebuild,
                    false,
                    UpdatePhase::Commit,
                )
            }
            None => self.persist_song_update_carrying_cues(
                entry.song,
                audio,
                AudioChangeImpact::StructureRebuild,
                false,
                // Undo/redo skips history because it IS the history; the
                // resulting state is settled, not a gesture in progress.
                UpdatePhase::Commit,
            ),
        }
    }
}

#[cfg(test)]
mod collapse_tests {
    use super::*;
    use libretracks_core::Song;

    fn titled(title: &str) -> Song {
        serde_json::from_value(serde_json::json!({
            "id": "s", "title": title, "artist": null, "key": null, "bpm": 120.0,
            "durationSeconds": 10.0, "tracks": [], "clips": [], "sectionMarkers": []
        }))
        .unwrap()
    }

    fn session_with(titles: &[&str]) -> DesktopSession {
        let mut session = DesktopSession::default();
        for title in titles {
            session.undo_stack.push(titled(title).into());
        }
        session
    }

    #[test]
    fn a_compound_tool_leaves_one_undo_step_holding_the_state_before_it() {
        let mut session = session_with(&["older", "before-tool", "mid-1", "mid-2", "mid-3"]);
        // The tool started when two steps existed.
        session.collapse_undo_since(2);
        assert_eq!(session.undo_depth(), 3);
        assert_eq!(session.undo_stack[2].song.title, "mid-1");
        assert_eq!(session.undo_stack[1].song.title, "before-tool");
    }

    #[test]
    fn one_or_no_new_steps_are_left_alone() {
        let mut session = session_with(&["a", "b", "c"]);
        session.collapse_undo_since(2);
        assert_eq!(session.undo_depth(), 3);
        session.collapse_undo_since(3);
        assert_eq!(session.undo_depth(), 3);
    }
}
