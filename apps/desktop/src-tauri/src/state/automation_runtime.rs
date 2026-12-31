//! Automation runtime for `DesktopSession`: cue upsert/delete, mix scenes,
//! automation-track management, and the playback-time scheduling of jumps,
//! timed actions and mix ramps.
//!
//! Split out of `state/mod.rs` as a sibling `impl DesktopSession` block; the
//! session fields it touches (`automation`, `pending_automation_jump`,
//! `active_automation_job`, `active_mix_ramps`, `automation_run_counts`, …) are
//! `pub(super)` so this module can reach them without changing any behavior.

use libretracks_audio::{
    ActiveVamp, JumpTrigger, PendingMarkerJump, PlaybackState, TransitionType,
};
use libretracks_core::lead_time::has_lead;
use libretracks_core::mix_scene::{active_song_track_ids, resolve_scene, TrackMix};
use libretracks_core::{source_seconds_at_view, warp_timeline_seconds_at, Song};
use lt_audio_engine_v2::{JumpTarget as NativeJumpTarget, JumpTargetKind as NativeJumpTargetKind};

use crate::audio::engine::{jump_debug_logging_enabled, AudioController};
use crate::audio::automation::{
    save_automation, AutomationAction, AutomationCue, AutomationJumpTarget,
    AutomationTransitionMode, MixScene, SceneMode,
};
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::{
    automation_target_source_seconds, validate_automation_cue, ActiveAutomationJob, ActiveMixRamp,
    AudioChangeImpact, DesktopSession, PendingAutomationJump, UpdatePhase,
};

/// Margin a jump needs ahead of the playhead to be armed natively: the native
/// scheduler only fires trigger frames it has not rendered past yet, so a jump
/// whose instant the landing already reached is armed this far ahead instead
/// (otherwise it would never fire and would hold every later cue hostage).
const LANDING_JUMP_MARGIN_SECONDS: f64 = 0.05;

/// The song (region) strictly under `position_seconds`; `None` between
/// songs. The same notion as `active_song_track_ids`.
pub(super) fn region_at(song: &Song, position_seconds: f64) -> Option<String> {
    song.regions
        .iter()
        .find(|region| {
            position_seconds >= region.start_seconds && position_seconds < region.end_seconds
        })
        .map(|region| region.id.clone())
}

/// A track's mix as the scene logic sees it.
pub(super) fn track_mix_of(song: &Song, track_id: &str) -> Option<TrackMix> {
    song.tracks
        .iter()
        .find(|track| track.id == track_id)
        .map(|track| TrackMix {
            volume: track.volume,
            pan: track.pan,
            muted: track.muted,
            solo: track.solo,
            eq: track.eq.clone(),
        })
}

pub(super) fn native_region_jump_trigger_view_seconds(
    source_song: &Song,
    pending_jump: &PendingMarkerJump,
) -> f64 {
    let execute_at_view_seconds =
        warp_timeline_seconds_at(source_song, pending_jump.execute_at_seconds);
    match (&pending_jump.trigger, &pending_jump.transition) {
        // "Immediate + fade" means start fading now and land when that fade
        // finishes. Scheduling at execute_at itself races a frame that is
        // already being rendered, so the native mixer can miss the jump.
        (JumpTrigger::Immediate, TransitionType::FadeOut { duration_seconds }) => {
            execute_at_view_seconds + (*duration_seconds).max(0.0)
        }
        _ => execute_at_view_seconds,
    }
}

/// Seconds of fade out to start now for a programmed jump, or `None` when it
/// is not due (or has no fade). The fade ends on `execute_at`; when the jump
/// was armed inside its own window the fade is shortened to what is left.
/// "Immediate" fades from the click (`start_immediate_jump_fade`), not here.
pub(super) fn scheduled_jump_fade_out_due(
    position_seconds: f64,
    pending_jump: &PendingMarkerJump,
) -> Option<f64> {
    let TransitionType::FadeOut { duration_seconds } = pending_jump.transition else {
        return None;
    };
    if pending_jump.trigger == JumpTrigger::Immediate {
        return None;
    }
    let duration_seconds = duration_seconds.max(0.0);
    let execute_at = pending_jump.execute_at_seconds;
    let fade_start = (execute_at - duration_seconds).max(0.0);
    if position_seconds + 0.001 < fade_start || position_seconds >= execute_at {
        return None;
    }
    Some((execute_at - position_seconds).clamp(0.0, duration_seconds))
}

impl DesktopSession {
    /// The automation cues of the open session (read only, for the assistant).
    pub fn automation_cue_list(&self) -> &[AutomationCue] {
        &self.automation.cues
    }

    pub fn upsert_automation_cue(
        &mut self,
        mut cue: AutomationCue,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        // Plan cue-library, D7: editar, mover o duplicar a mano lo desvincula de la
        // biblioteca; colocar desde ella no pasa por aquí (`place_cue_items`).
        cue.origin = None;
        cue.at_seconds = source_seconds_at_view(&song, cue.at_seconds);
        // Normalize any frame-target jump's seconds from view → source space.
        for action in &mut cue.actions {
            if let AutomationAction::Jump {
                target: AutomationJumpTarget::Frame { seconds },
                ..
            } = action
            {
                *seconds = source_seconds_at_view(&song, *seconds);
            }
        }
        validate_automation_cue(&song, &self.automation, &cue)?;
        cue.name = cue.name.trim().to_string();
        if cue.name.is_empty() {
            cue.name = "Automation cue".into();
        }

        let mut cues = self.automation.cues.clone();
        if let Some(existing) = cues.iter_mut().find(|existing| existing.id == cue.id) {
            *existing = cue;
        } else {
            cues.push(cue);
        }
        cues.sort_by(|left, right| {
            left.at_seconds
                .partial_cmp(&right.at_seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // Creating a cue implies the automation track is present: a cue with no
        // visible lane would be a ghost jump. Keep the two invariants together.
        self.commit_cue_edit(song, cues, true, audio)?;
        Ok(self.snapshot())
    }

    /// Guarda la lista de cues tras una edición. Si la edición cae en una
    /// canción con arreglo aplicado, se queda en su bloque
    /// (`absorb_cue_edits`) y la canción y las cues se persisten juntas, como
    /// un paso de deshacer; si no, como siempre.
    fn commit_cue_edit(
        &mut self,
        mut song: Song,
        mut cues: Vec<AutomationCue>,
        track_present: bool,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if self.reference.is_some() {
            super::reference_guard::check_cues(&cues)?;
        } else if !self.reference_regions.is_empty() {
            super::reference_guard::check_cues_in_regions(&self.reference_regions, &song, &cues)?;
        }
        let in_arrangement = super::structure_guard::absorb_cue_edits(
            &mut song,
            &self.automation.cues,
            &mut cues,
        )?;
        if !in_arrangement {
            self.automation.cues = cues;
            if track_present {
                self.automation.track_present = true;
            }
            return self.persist_automation(audio);
        }
        let mut automation = self.automation.clone();
        automation.cues = cues;
        if track_present {
            automation.track_present = true;
        }
        self.persist_song_and_automation(
            song,
            Some(automation),
            audio,
            AudioChangeImpact::TimelineWindow,
            true,
            UpdatePhase::Commit,
        )
    }

    /// Turn the automation lane on or off without deleting its cues.
    ///
    /// Disabling cancels anything already armed, so a jump scheduled a moment
    /// ago doesn't still fire after the user switched the lane off.
    pub fn set_automation_track_enabled(
        &mut self,
        enabled: bool,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if self.automation.track_enabled == enabled {
            return Ok(self.snapshot());
        }
        self.automation.track_enabled = enabled;
        if !enabled {
            self.pending_automation_jump = None;
            self.active_automation_job = None;
            self.cancel_native_scheduled_jumps(audio)?;
        }
        self.persist_automation(audio)?;
        if enabled {
            self.schedule_next_automation_jump(audio)?;
        }
        Ok(self.snapshot())
    }

    pub fn add_automation_track(
        &mut self,
        after_track_id: Option<String>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let after_track_id = after_track_id.filter(|id| !id.trim().is_empty());
        if !self.automation.track_present || self.automation.track_after_id != after_track_id {
            self.automation.track_present = true;
            self.automation.track_after_id = after_track_id;
            self.persist_automation(audio)?;
        }
        Ok(self.snapshot())
    }

    pub fn remove_automation_track(
        &mut self,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        // Removing the track clears every cue: without a visible lane the cues
        // would keep firing as ghost jumps. The runtime scheduler iterates over
        // `cues`, so an empty list means nothing is armed.
        self.automation.track_present = false;
        self.automation.track_after_id = None;
        self.automation.cues.clear();
        self.persist_automation(audio)?;
        Ok(self.snapshot())
    }

    pub fn set_automation_track_position(
        &mut self,
        after_track_id: Option<String>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.automation.track_after_id = after_track_id.filter(|id| !id.trim().is_empty());
        self.persist_automation(audio)?;
        Ok(self.snapshot())
    }

    pub fn delete_automation_cue(
        &mut self,
        cue_id: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut cues = self.automation.cues.clone();
        cues.retain(|cue| cue.id != cue_id);
        if cues.len() != self.automation.cues.len() {
            if self
                .pending_automation_jump
                .as_ref()
                .is_some_and(|pending| pending.cue_id == cue_id)
            {
                self.pending_automation_jump = None;
                self.active_automation_job = None;
                self.cancel_native_scheduled_jumps(audio)?;
            }
            let song = self
                .engine
                .song()
                .cloned()
                .ok_or(DesktopError::NoSongLoaded)?;
            self.commit_cue_edit(song, cues, false, audio)?;
        }
        Ok(self.snapshot())
    }

    pub fn upsert_mix_scene(
        &mut self,
        mut scene: MixScene,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        scene.name = scene.name.trim().to_string();
        if scene.id.trim().is_empty() {
            return Err(DesktopError::AudioCommand(
                "mix scene id is required".into(),
            ));
        }
        if scene.name.is_empty() {
            scene.name = "Mix scene".into();
        }

        let scene_id = scene.id.clone();
        if let Some(existing) = self
            .automation
            .mix_scenes
            .iter_mut()
            .find(|existing| existing.id == scene.id)
        {
            *existing = scene;
        } else {
            self.automation.mix_scenes.push(scene);
        }
        self.persist_automation(audio)?;
        // Edited while engaged: the new rules apply now, keeping the values
        // saved for the tracks still in and restoring the ones that left.
        if self.scene_latches.is_engaged(&scene_id) {
            self.reresolve_engaged_scenes(Some(&scene_id), audio)?;
        }
        Ok(self.snapshot())
    }

    /// Put the scenes in this order: the editor's list, which is also the
    /// order of the `scene_slot:<n>` MIDI targets (D10). Ids not given keep
    /// their relative order at the end; unknown ids are ignored.
    pub fn reorder_mix_scenes(
        &mut self,
        scene_ids: &[String],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut rest = std::mem::take(&mut self.automation.mix_scenes);
        let mut ordered = Vec::with_capacity(rest.len());
        for scene_id in scene_ids {
            if let Some(index) = rest.iter().position(|scene| &scene.id == scene_id) {
                ordered.push(rest.remove(index));
            }
        }
        ordered.extend(rest);
        self.automation.mix_scenes = ordered;
        self.persist_automation(audio)?;
        Ok(self.snapshot())
    }

    pub fn delete_mix_scene(
        &mut self,
        scene_id: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        // Deleting an engaged scene restores its tracks first.
        if self.scene_latches.is_engaged(scene_id) {
            self.trigger_mix_scene_runtime(scene_id, SceneMode::Restore, None, audio)?;
        }
        let before = self.automation.mix_scenes.len();
        self.automation
            .mix_scenes
            .retain(|scene| scene.id != scene_id);
        if self.automation.mix_scenes.len() != before {
            for cue in &mut self.automation.cues {
                // Clear the deleted scene from jump actions, and drop any
                // ApplyScene actions that referenced it (a dangling scene id
                // would be a no-op at runtime, but we keep the model clean).
                for action in &mut cue.actions {
                    if let AutomationAction::Jump { mix_scene_id, .. } = action {
                        if mix_scene_id.as_deref() == Some(scene_id) {
                            *mix_scene_id = None;
                        }
                    }
                }
                cue.actions.retain(|action| {
                    !matches!(
                        action,
                        AutomationAction::ApplyScene { scene_id: id, .. } if id == scene_id
                    )
                });
            }
            self.persist_automation(audio)?;
        }
        Ok(self.snapshot())
    }

    fn persist_automation(&mut self, audio: &AudioController) -> Result<(), DesktopError> {
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        save_automation(&song_dir, &self.automation)
            .map_err(|error| DesktopError::AudioCommand(error.to_string()))?;
        self.project_revision = self.project_revision.saturating_add(1);
        self.pending_automation_jump = None;
        self.active_automation_job = None;
        self.cancel_native_scheduled_jumps(audio)?;
        self.schedule_next_automation_jump(audio)?;
        Ok(())
    }

    /// Cancel every live native jump and forget which vamp loop was scheduled.
    ///
    /// Always cancel through this rather than calling
    /// `audio.cancel_scheduled_jumps()` directly: `scheduled_native_vamp_loop`
    /// suppresses redundant reschedules, so a cancel that left it set would
    /// keep the vamp from ever re-arming its wrap.
    pub(super) fn cancel_native_scheduled_jumps(
        &mut self,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        self.scheduled_native_vamp_loop = None;
        audio.cancel_scheduled_jumps()
    }

    /// Program the vamp's wrap in the native scheduler, skipping the call when
    /// this exact loop is already scheduled.
    ///
    /// The guard matters because `schedule_jump_at_frame` cancels all live jumps
    /// before enqueuing. Re-sending the same loop every tick left recurring
    /// windows with no jump armed, so a wrap whose trigger frame landed in one
    /// of them was missed by the sample-exact native path and handled by the
    /// coarse Rust fallback instead. Scheduling once — as marker jumps do — is
    /// what keeps the wrap in time.
    pub(super) fn schedule_native_vamp_jump(
        &mut self,
        audio: &AudioController,
        source_song: &Song,
        active_vamp: &ActiveVamp,
    ) -> Result<(), DesktopError> {
        let loop_key = (active_vamp.start_seconds, active_vamp.end_seconds);
        if self.scheduled_native_vamp_loop == Some(loop_key) {
            return Ok(());
        }
        let trigger_seconds = warp_timeline_seconds_at(source_song, active_vamp.end_seconds);
        let target_seconds = Some(warp_timeline_seconds_at(
            source_song,
            active_vamp.start_seconds,
        ));
        if jump_debug_logging_enabled() {
            eprintln!(
                "[LT_JUMP_DEBUG][state] native_vamp_schedule source_start={:.9} source_end={:.9} view_trigger={:.9} view_target={:.9}",
                active_vamp.start_seconds,
                active_vamp.end_seconds,
                trigger_seconds,
                target_seconds.unwrap_or(trigger_seconds)
            );
        }
        audio.schedule_jump_at_frame(
            "__lt_vamp_loop__",
            NativeJumpTarget {
                kind: NativeJumpTargetKind::Frame,
                id: None,
                frame: None,
            },
            trigger_seconds,
            target_seconds,
            true,
        )?;
        self.scheduled_native_vamp_loop = Some(loop_key);
        Ok(())
    }

    /// Whether the cue can still fire this session (under its `max_runs` limit).
    pub(super) fn cue_has_runs_left(&self, cue: &AutomationCue) -> bool {
        match cue.max_runs {
            None => true,
            Some(max) => {
                self.automation_run_counts
                    .get(&cue.id)
                    .copied()
                    .unwrap_or(0)
                    < max
            }
        }
    }

    /// Record one firing of the cue for this session.
    pub(super) fn record_automation_cue_run(&mut self, cue_id: &str) {
        *self
            .automation_run_counts
            .entry(cue_id.to_string())
            .or_insert(0) += 1;
    }

    /// Drop run counts for cues at or after `position_seconds` so seeking before
    /// a cue makes it eligible to fire its full quota again. `None` clears all
    /// (used on stop).
    pub(super) fn reset_automation_run_counts(&mut self, before_position_seconds: Option<f64>) {
        match before_position_seconds {
            None => self.automation_run_counts.clear(),
            Some(position) => {
                let cues = &self.automation.cues;
                self.automation_run_counts.retain(|cue_id, _| {
                    cues.iter()
                        .find(|cue| &cue.id == cue_id)
                        // Keep the count only for cues still behind the playhead;
                        // cues at/after the new position get re-armed.
                        .map(|cue| cue.at_seconds < position - 0.001)
                        .unwrap_or(false)
                });
            }
        }
    }

    /// Re-arm automation and MIDI after the user moved the playhead with a
    /// jump: like a seek, cues at/after the landing point get their full quota
    /// back, the job that was in flight is dropped for the next one ahead, and
    /// whatever sits exactly on the landing point (a lyrics MIDI event on the
    /// chorus marker, a cue on it) fires.
    pub(super) fn land_after_user_jump(
        &mut self,
        audio: &AudioController,
        landing_seconds: f64,
    ) -> Result<(), DesktopError> {
        self.land_midi_cursor(landing_seconds);
        self.reset_automation_run_counts(Some(landing_seconds));
        self.active_mix_ramps.clear();
        self.pending_automation_jump = None;
        self.active_automation_job = None;
        self.settle_vamp_after_landing(landing_seconds, audio)?;
        self.arm_automation_from_landing(audio, landing_seconds, None)
    }

    /// Arm the next cue after the playhead LANDED somewhere (a jump, a vamp
    /// wrap, a seek, Play): unlike the steady-state arming, a cue sitting
    /// exactly on the landing point counts as ahead — a cue on the chorus
    /// marker has to fire when a jump lands on the chorus. `skip_cue_id` is the
    /// cue whose own jump caused the landing, so a cue targeting its own spot
    /// cannot re-fire itself forever.
    pub(super) fn arm_automation_from_landing(
        &mut self,
        audio: &AudioController,
        landing_seconds: f64,
        skip_cue_id: Option<&str>,
    ) -> Result<(), DesktopError> {
        self.released_vamp = None;
        self.land_automation_leads(landing_seconds);
        self.arm_next_automation_cue(audio, Some((landing_seconds, skip_cue_id)))
    }

    /// Arm the next automation cue (job). The terminal jump — if the job has one
    /// — is scheduled sample-exact in the native engine at its effective time
    /// (`at_seconds + Σ pre-jump waits`); the job's pre-jump mix actions fire as
    /// the playhead crosses each one's effective time. Jobs without a jump are
    /// tracked as an `active_automation_job` and fire purely from the timeline.
    pub(super) fn schedule_next_automation_jump(
        &mut self,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        self.arm_next_automation_cue(audio, None)
    }

    fn arm_next_automation_cue(
        &mut self,
        audio: &AudioController,
        landing: Option<(f64, Option<&str>)>,
    ) -> Result<(), DesktopError> {
        if self.engine.playback_state() != PlaybackState::Playing {
            return Ok(());
        }
        // The lane's on/off switch: cues stay authored but nothing arms.
        if !self.automation.track_enabled {
            return Ok(());
        }
        // A user jump waiting for its trigger (next marker, after N bars,
        // region end) or a vamp owns the native jump scheduler — arming
        // anything else would cancel it — and the playhead never gets past the
        // point where it moves the playhead. Cues before that point still have
        // to fire (a mute halfway to the programmed jump, a jump back in front
        // of the vamp), so they are armed as timeline-driven jobs with their
        // own jump left out: the jump the user asked for wins.
        let horizon_seconds = self
            .engine
            .pending_marker_jump()
            .map(|pending_jump| pending_jump.execute_at_seconds)
            .or_else(|| {
                self.engine
                    .active_vamp()
                    .map(|active_vamp| active_vamp.end_seconds)
            });

        let source_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let position_seconds = self.engine.position_seconds();

        // The next cue to arm is the earliest enabled cue still ahead of the
        // playhead. A cue's pre-jump actions may start firing once the playhead
        // is at/after at_seconds, so only arm cues strictly in the future here;
        // jobs already started are owned by pending_automation_jump / the active
        // job and re-armed on completion.
        let Some(cue) = self
            .automation
            .cues
            .iter()
            .filter(|cue| {
                cue.enabled
                    && match landing {
                        None => cue.at_seconds > position_seconds + 0.001,
                        // The skipped cue is only kept off the landing point: a
                        // cue that jumps back still has to fire on the next
                        // pass, as it always did.
                        Some((landing_seconds, skip_cue_id)) => {
                            cue.at_seconds > position_seconds + 0.001
                                || (cue.at_seconds >= landing_seconds - 0.001
                                    && skip_cue_id != Some(cue.id.as_str()))
                        }
                    }
                    // Skip cues that already hit their per-session run limit, so
                    // a "jump back" loop fires only the configured number of
                    // times and then the playhead passes through.
                    && self.cue_has_runs_left(cue)
                    && horizon_seconds.map_or(true, |horizon| cue.at_seconds < horizon)
                    // Cues with a lead fire their actions from their own walk
                    // (`advance_automation_lead_cues`); the slot only keeps the
                    // jump of the ones that have one, and only when that jump
                    // is not going to be stripped anyway.
                    && !(has_lead(cue.effective_lead())
                        && (cue.jump_action().is_none() || horizon_seconds.is_some()))
            })
            .min_by(|left, right| {
                left.at_seconds
                    .partial_cmp(&right.at_seconds)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .cloned()
        else {
            self.pending_automation_jump = None;
            self.active_automation_job = None;
            return Ok(());
        };

        // A cue with a lead keeps only its jump here: its actions go out from
        // the lead walk, `lead` ahead of the section.
        let timed_actions = if has_lead(cue.effective_lead()) {
            Vec::new()
        } else {
            cue.timed_pre_jump_actions()
        };

        let jump_action = if horizon_seconds.is_some() {
            None
        } else {
            cue.jump_action().cloned()
        };
        let Some(AutomationAction::Jump {
            target,
            transition,
            mix_scene_id,
        }) = jump_action
        else {
            // Pure mix/scene/wait job: nothing to schedule natively. Track it so
            // the per-tick advance fires its actions on time.
            self.pending_automation_jump = None;
            self.active_automation_job = Some(ActiveAutomationJob {
                cue_id: cue.id.clone(),
                timed_actions: timed_actions
                    .into_iter()
                    .map(|(offset, action)| (cue.at_seconds + offset, action))
                    .collect(),
                fired_count: 0,
            });
            return Ok(());
        };

        // Job with a terminal jump. Effective jump time accounts for waits.
        self.active_automation_job = None;
        let mut execute_at_seconds = cue.at_seconds + cue.pre_jump_wait_seconds();
        if landing.is_some() {
            // A jump sitting on the landing point fires right after landing.
            execute_at_seconds =
                execute_at_seconds.max(position_seconds + LANDING_JUMP_MARGIN_SECONDS);
        }
        let target_seconds = automation_target_source_seconds(&source_song, &target)?;
        let trigger_seconds = warp_timeline_seconds_at(&source_song, execute_at_seconds);
        let target_view_seconds = Some(warp_timeline_seconds_at(&source_song, target_seconds));
        let native_target = match &target {
            AutomationJumpTarget::Marker { marker_id } => NativeJumpTarget {
                kind: NativeJumpTargetKind::Marker,
                id: Some(marker_id.clone()),
                frame: None,
            },
            AutomationJumpTarget::Region { region_id } => NativeJumpTarget {
                kind: NativeJumpTargetKind::Region,
                id: Some(region_id.clone()),
                frame: None,
            },
            AutomationJumpTarget::Frame { .. } => NativeJumpTarget {
                kind: NativeJumpTargetKind::Frame,
                id: None,
                frame: None,
            },
        };

        self.last_native_scheduled_jump_executed_count = audio
            .engine_snapshot()
            .map(|snapshot| snapshot.pitch.mixer_scheduled_jump_executed_count)
            .unwrap_or(self.last_native_scheduled_jump_executed_count);
        audio.schedule_jump_at_frame(
            &cue.id,
            native_target,
            trigger_seconds,
            target_view_seconds,
            transition.mode == AutomationTransitionMode::FadeOut,
        )?;
        self.pending_automation_jump = Some(PendingAutomationJump {
            cue_id: cue.id,
            cue_name: cue.name,
            execute_at_seconds,
            target,
            mix_scene_id,
            fade_out_seconds: (transition.mode == AutomationTransitionMode::FadeOut)
                .then_some(transition.duration_seconds.unwrap_or(0.35).max(0.0)),
            fade_started: false,
            timed_actions: timed_actions
                .into_iter()
                .map(|(offset, action)| (cue.at_seconds + offset, action))
                .collect(),
            fired_count: 0,
        });

        Ok(())
    }

    /// Mirror a mix field an automation action just sent to the engine into the
    /// Rust model, so both halves agree.
    ///
    /// Without this the two drift apart and the UI cannot recover: the track
    /// header toggles send `!model.muted`, so a track the engine has muted but
    /// the model still calls unmuted computes `!false` and re-sends "mute"
    /// forever — the button looks dead and only a restart (which reloads the
    /// model from disk) brings the audio back. Field-reported for mute; solo
    /// and volume/pan share the same shape.
    ///
    /// This deliberately does NOT push an undo entry or bump the project
    /// revision: automation is playback state, not a user edit, and
    /// `commit_track_mix_model_and_command` (the UI path) owns that behaviour.
    pub(super) fn mirror_track_mix_into_model(
        &mut self,
        track_id: &str,
        volume: Option<f64>,
        pan: Option<f64>,
        muted: Option<bool>,
        solo: Option<bool>,
    ) {
        let Ok(song) = self.engine.song_mut() else {
            return;
        };
        let Some(track) = song.tracks.iter_mut().find(|track| track.id == track_id) else {
            return;
        };
        if let Some(volume) = volume {
            track.volume = volume.clamp(0.0, 1.0);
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
    }

    /// Tell the UI the mix in the model changed under it (see
    /// `DesktopSession::mix_revision`).
    pub(super) fn bump_mix_revision(&mut self) {
        self.mix_revision = self.mix_revision.wrapping_add(1);
    }

    /// Apply a single non-jump job action immediately (mute/solo/mix/scene).
    #[cfg(test)]
    pub(super) fn apply_automation_action(
        &mut self,
        action: &AutomationAction,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        self.apply_automation_action_at(action, None, audio)
    }

    /// Where a cue sits, which is what says the song its song volume moves:
    /// with a lead it fires while the previous song is still playing.
    pub(super) fn automation_cue_anchor(&self, cue_id: &str) -> Option<f64> {
        self.automation
            .cues
            .iter()
            .find(|cue| cue.id == cue_id)
            .map(|cue| cue.at_seconds)
    }

    /// Apply a single non-jump action of the cue at `anchor_seconds` (`None` =
    /// the playhead).
    pub(super) fn apply_automation_action_at(
        &mut self,
        action: &AutomationAction,
        anchor_seconds: Option<f64>,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        match action {
            AutomationAction::SetTrackMute { track_id, muted } => {
                audio.update_live_track_mix(track_id, None, None, Some(*muted), None, None)?;
                self.mirror_track_mix_into_model(track_id, None, None, Some(*muted), None);
                self.bump_mix_revision();
            }
            AutomationAction::SetTrackSolo { track_id, solo } => {
                audio.update_live_track_mix(track_id, None, None, None, Some(*solo), None)?;
                self.mirror_track_mix_into_model(track_id, None, None, None, Some(*solo));
                self.bump_mix_revision();
            }
            AutomationAction::SetTrackMix {
                track_id,
                volume,
                pan,
                ramp_seconds,
            } => {
                let ramp = ramp_seconds.unwrap_or(0.0);
                if ramp > 0.0 {
                    // Register a stepped ramp from the track's current value to
                    // the target; advance_mix_ramps interpolates per tick.
                    let (cur_vol, cur_pan) = self
                        .engine
                        .song()
                        .and_then(|song| song.tracks.iter().find(|t| &t.id == track_id))
                        .map(|t| (t.volume, t.pan))
                        .unwrap_or((1.0, 0.0));
                    self.active_mix_ramps.retain(|r| &r.track_id != track_id);
                    self.active_mix_ramps.push(ActiveMixRamp {
                        track_id: track_id.clone(),
                        start_position_seconds: self.engine.position_seconds(),
                        duration_seconds: ramp,
                        volume: volume.map(|to| (cur_vol, to)),
                        pan: pan.map(|to| (cur_pan, to)),
                    });
                } else {
                    audio.update_live_track_mix(track_id, *volume, *pan, None, None, None)?;
                    self.mirror_track_mix_into_model(track_id, *volume, *pan, None, None);
                    self.bump_mix_revision();
                }
            }
            AutomationAction::SetTrackEq {
                track_id,
                eq,
                ramp_seconds,
            } => {
                self.apply_track_eq_from_automation(
                    track_id,
                    eq.clone(),
                    ramp_seconds.unwrap_or(0.0),
                    audio,
                )?;
            }
            AutomationAction::SetTrackEqEnabled { track_id, enabled } => {
                let current = self
                    .engine
                    .song()
                    .and_then(|song| song.tracks.iter().find(|t| &t.id == track_id))
                    .map(|t| t.eq.clone());
                if let Some(current) = current {
                    let next = match current {
                        Some(mut eq) => Some({
                            eq.enabled = *enabled;
                            eq
                        }),
                        None if *enabled => Some(libretracks_core::TrackEq::default()),
                        None => None,
                    };
                    self.apply_track_eq_from_automation(track_id, next, 0.0, audio)?;
                }
            }
            AutomationAction::SetSongVolume {
                volume,
                ramp_seconds,
            } => {
                let anchor = anchor_seconds.unwrap_or_else(|| self.engine.position_seconds());
                self.apply_song_volume(anchor, *volume, ramp_seconds.unwrap_or(0.0), audio)?;
            }
            AutomationAction::ApplyScene {
                scene_id,
                ramp_seconds,
                mode,
            } => {
                self.trigger_mix_scene_runtime(
                    scene_id,
                    *mode,
                    Some(ramp_seconds.unwrap_or(0.0)),
                    audio,
                )?;
            }
            AutomationAction::SetPad {
                enabled,
                pad_id,
                pad_key,
                volume,
                output,
                fade_in_seconds,
                fade_out_seconds,
            } => {
                audio.set_pad_automation_realtime(
                    *enabled,
                    pad_id,
                    *pad_key,
                    *volume,
                    output,
                    fade_in_seconds.unwrap_or(0.0),
                    fade_out_seconds.unwrap_or(0.0),
                )?;
            }
            AutomationAction::SetMetronome {
                enabled,
                accent_enabled,
                accent_preset,
                beat_preset,
                subdivision,
                subdivision_preset,
                output,
            } => {
                audio.set_metronome_automation_realtime(|settings| {
                    if let Some(enabled) = enabled {
                        settings.metronome_enabled = *enabled;
                    }
                    if let Some(accent_enabled) = accent_enabled {
                        settings.metronome_accent_enabled = *accent_enabled;
                    }
                    if let Some(preset) = accent_preset {
                        settings.metronome_accent_preset = *preset;
                    }
                    if let Some(preset) = beat_preset {
                        settings.metronome_beat_preset = *preset;
                    }
                    if let Some(subdivision) = subdivision {
                        settings.metronome_subdivision = *subdivision;
                    }
                    if let Some(preset) = subdivision_preset {
                        settings.metronome_subdivision_preset = *preset;
                    }
                    if let Some(output) = output {
                        settings.metronome_output = output.clone();
                    }
                })?;
            }
            AutomationAction::SetVoiceGuide {
                enabled,
                language,
                output,
                lead_bars,
                count_in_enabled,
                count_style,
            } => {
                audio.set_voice_guide_automation_realtime(|settings| {
                    if let Some(enabled) = enabled {
                        settings.voice_guide_enabled = *enabled;
                    }
                    if let Some(language) = language {
                        settings.voice_guide_language = language.clone();
                    }
                    if let Some(output) = output {
                        settings.voice_guide_output = output.clone();
                    }
                    if let Some(lead_bars) = lead_bars {
                        settings.voice_guide_lead_bars = *lead_bars;
                    }
                    if let Some(count_in_enabled) = count_in_enabled {
                        settings.voice_guide_count_in_enabled = *count_in_enabled;
                    }
                    if let Some(count_style) = count_style {
                        settings.voice_guide_count_style = *count_style;
                    }
                })?;
            }
            AutomationAction::StartVamp { bars } => {
                let at = anchor_seconds.unwrap_or_else(|| self.engine.position_seconds());
                self.start_vamp_from_automation(*bars, at, audio)?;
            }
            // Jump and Wait are handled by the scheduler/executor, not here.
            // An action from a newer version does nothing.
            AutomationAction::Jump { .. }
            | AutomationAction::Wait { .. }
            | AutomationAction::Unknown(_) => {}
        }
        Ok(())
    }

    /// Step any in-progress volume/pan ramps toward their target, measured by
    /// transport position so the ramp respects pause/seek. Completed ramps land
    /// exactly on the target and are removed.
    pub(super) fn advance_mix_ramps(
        &mut self,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if self.active_mix_ramps.is_empty() {
            return Ok(());
        }
        if self.engine.playback_state() != PlaybackState::Playing {
            return Ok(());
        }
        let position = self.engine.position_seconds();

        // Compute each ramp's current value, then apply and prune (split borrow).
        let mut updates: Vec<(String, Option<f64>, Option<f64>)> = Vec::new();
        for ramp in &self.active_mix_ramps {
            let elapsed = position - ramp.start_position_seconds;
            // Seeking backwards before the ramp started would give a negative t;
            // clamp to [0,1]. A backward seek also cancels jobs elsewhere, so in
            // practice t stays forward.
            let t = if ramp.duration_seconds > 0.0 {
                (elapsed / ramp.duration_seconds).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let lerp = |(from, to): (f64, f64)| from + (to - from) * t;
            updates.push((
                ramp.track_id.clone(),
                ramp.volume.map(lerp),
                ramp.pan.map(lerp),
            ));
        }
        for (track_id, volume, pan) in updates {
            audio.update_live_track_mix(&track_id, volume, pan, None, None, None)?;
            // Keep the model in step with the engine as the ramp advances, so a
            // fader the ramp moved reads correctly the moment the user grabs it.
            self.mirror_track_mix_into_model(&track_id, volume, pan, None, None);
        }
        // Drop ramps that have reached their end. The UI hears about a ramp
        // only when it lands (not per tick): refetching the mix every 250 ms
        // poll would be wasted work for a fader nobody is looking at mid-fade.
        let ramps_before = self.active_mix_ramps.len();
        self.active_mix_ramps
            .retain(|ramp| position - ramp.start_position_seconds < ramp.duration_seconds);
        if self.active_mix_ramps.len() != ramps_before {
            self.bump_mix_revision();
        }
        Ok(())
    }

    /// Fire any job pre-jump actions whose effective time the playhead has now
    /// reached. Drives both jump-jobs (via `pending_automation_jump`) and pure
    /// jobs (via `active_automation_job`). Pure jobs end when fully fired.
    pub(super) fn advance_automation_job_actions(
        &mut self,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if self.engine.playback_state() != PlaybackState::Playing {
            return Ok(());
        }
        self.advance_automation_lead_cues(audio)?;
        let position_seconds = self.engine.position_seconds();

        // Collect the actions that became due, then apply them (split borrow).
        let mut due: Vec<(String, f64, AutomationAction)> = Vec::new();
        if let Some(pending) = self.pending_automation_jump.as_mut() {
            while pending.fired_count < pending.timed_actions.len()
                && pending.timed_actions[pending.fired_count].0 <= position_seconds + 0.001
            {
                due.push((
                    pending.cue_id.clone(),
                    pending.timed_actions[pending.fired_count].0,
                    pending.timed_actions[pending.fired_count].1.clone(),
                ));
                pending.fired_count += 1;
            }
        }
        let mut pure_job_done = false;
        let mut pure_job_cue_id: Option<String> = None;
        if let Some(job) = self.active_automation_job.as_mut() {
            while job.fired_count < job.timed_actions.len()
                && job.timed_actions[job.fired_count].0 <= position_seconds + 0.001
            {
                due.push((
                    job.cue_id.clone(),
                    job.timed_actions[job.fired_count].0,
                    job.timed_actions[job.fired_count].1.clone(),
                ));
                job.fired_count += 1;
            }
            pure_job_done = job.fired_count >= job.timed_actions.len();
            if pure_job_done {
                pure_job_cue_id = Some(job.cue_id.clone());
            }
        }

        for (cue_id, at_seconds, action) in due {
            if let AutomationAction::StartVamp { bars } = &action {
                // Its own time, not the tick's (up to a poll late) nor the
                // cue's (a wait may go before it). The run counts only when a
                // vamp starts, not on every pass of the loop.
                if self.start_vamp_from_automation(*bars, at_seconds, audio)? {
                    self.record_automation_cue_run(&cue_id);
                }
                continue;
            }
            let anchor = self.automation_cue_anchor(&cue_id);
            self.apply_automation_action_at(&action, anchor, audio)?;
        }

        // A pure (jumpless) job ends once all its actions have fired; count the
        // run and arm the next cue so consecutive jobs chain.
        if pure_job_done {
            self.active_automation_job = None;
            if let Some(cue_id) = pure_job_cue_id {
                let starts_vamp = self
                    .automation
                    .cues
                    .iter()
                    .any(|cue| cue.id == cue_id && cue.starts_vamp());
                if !starts_vamp {
                    self.record_automation_cue_run(&cue_id);
                }
            }
            self.schedule_next_automation_jump(audio)?;
        }

        Ok(())
    }

    /// The session's scene ids in the editor's order (the MIDI scene slots).
    /// The session's cues and scenes, for an offline render that plays them.
    pub(crate) fn automation_document(&self) -> &crate::audio::automation::AutomationDocument {
        &self.automation
    }

    pub(crate) fn mix_scene_ids(&self) -> Vec<String> {
        self.automation.mix_scenes.iter().map(|scene| scene.id.clone()).collect()
    }

    /// Engage, toggle or release a scene by hand (screen, MIDI). Live state,
    /// not an edit: no undo entry and nothing written to disk (D9).
    pub fn trigger_mix_scene(
        &mut self,
        scene_id: &str,
        mode: SceneMode,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.sync_position(audio)?;
        self.trigger_mix_scene_runtime(scene_id, mode, None, audio)?;
        Ok(self.snapshot())
    }

    /// A jump's scene: it latches like a manual one, so a cue or a button
    /// can release it and a save writes the mix from before it.
    pub(super) fn apply_mix_scene_runtime(
        &mut self,
        scene_id: &str,
        ramp_seconds: f64,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        self.trigger_mix_scene_runtime(scene_id, SceneMode::Apply, Some(ramp_seconds), audio)
    }

    /// `ramp_seconds` `None` uses the scene's own ramp. Ramps only advance
    /// while playing, so a scene triggered when stopped lands at once.
    pub(super) fn trigger_mix_scene_runtime(
        &mut self,
        scene_id: &str,
        mode: SceneMode,
        ramp_seconds: Option<f64>,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        let Some(scene) = self
            .automation
            .mix_scenes
            .iter()
            .find(|scene| scene.id == scene_id)
            .cloned()
        else {
            return Ok(());
        };
        let engage = match mode {
            SceneMode::Apply => true,
            SceneMode::Restore => false,
            SceneMode::Toggle => !self.scene_latches.is_engaged(scene_id),
        };
        if !engage && !self.scene_latches.is_engaged(scene_id) {
            return Ok(());
        }
        let playing = self.engine.playback_state() == PlaybackState::Playing;
        let ramp = if playing {
            ramp_seconds.unwrap_or(scene.ramp_seconds)
        } else {
            0.0
        };
        let targets = if engage {
            let Some(song) = self.engine.song() else {
                return Ok(());
            };
            // Once per trigger, not per track (paso 02, notas).
            let active_song = active_song_track_ids(song, self.engine.position_seconds());
            let resolved = resolve_scene(&scene, song, active_song.as_ref());
            self.scene_song_region = region_at(song, self.engine.position_seconds());
            self.scene_latches
                .engage(scene_id, resolved, |track_id| track_mix_of(song, track_id))
        } else {
            self.scene_latches.release(scene_id)
        };
        self.play_mix_targets(targets, ramp, audio)
    }

    /// The engine's song as it must go to disk: tracks a scene holds keep
    /// the values from before the scene (D9), so saving with "music down"
    /// engaged does not reopen the session with the music down.
    pub(crate) fn song_for_disk(&self) -> Option<Song> {
        let mut song = self.engine.song().cloned()?;
        if !self.scene_latches.is_empty() {
            for track in &mut song.tracks {
                if let Some(mix) = self.scene_latches.values_for_save(&track.id) {
                    track.volume = mix.volume;
                    track.pan = mix.pan;
                    track.muted = mix.muted;
                    track.solo = mix.solo;
                    track.eq = mix.eq;
                }
            }
        }
        Some(song)
    }

    /// The user changed this track by hand (fader, mute or solo, on screen
    /// or by MIDI): it leaves every engaged scene and any running ramp, so
    /// what they set stays (D3). If they release the scene within the MIDI
    /// commit delay (300 ms) the commit lands after the restore and their
    /// value wins, which is the right outcome too.
    pub(super) fn mix_touched_by_user(&mut self, track_id: &str) {
        self.scene_latches.touched_by_user(track_id);
        self.active_mix_ramps.retain(|ramp| ramp.track_id != track_id);
    }

    /// D11 (kept by the user, 2026-10-31): when the song under the playhead
    /// changes with scenes engaged, they move with it. The leaving song's
    /// tracks get their saved values back and the arriving song's tracks
    /// take the scene, with its ramp. `Track` rules do not move. Between
    /// songs the scene stays engaged and touches nothing until the next.
    /// Cheap when nothing changed: one pass over the regions.
    pub(super) fn follow_mix_scenes_to_active_song(
        &mut self,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if self.scene_latches.is_empty() {
            return Ok(());
        }
        let Some(song) = self.engine.song() else {
            return Ok(());
        };
        let region = region_at(song, self.engine.position_seconds());
        if region == self.scene_song_region {
            return Ok(());
        }
        self.scene_song_region = region;
        self.reresolve_engaged_scenes(None, audio)
    }

    /// Resolve the engaged scenes again against the song under the
    /// playhead (`only` = just that one) and play what moved, each with its
    /// own ramp. Scenes made only of `Track` rules are left alone unless
    /// named: nothing about them depends on the song.
    fn reresolve_engaged_scenes(
        &mut self,
        only: Option<&str>,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        let engaged = self.scene_latches.engaged_ids();
        let scenes: Vec<MixScene> = self
            .automation
            .mix_scenes
            .iter()
            .filter(|scene| engaged.contains(&scene.id))
            .filter(|scene| match only {
                Some(id) => scene.id == id,
                None => scene.follows_song(),
            })
            .cloned()
            .collect();
        let playing = self.engine.playback_state() == PlaybackState::Playing;
        for scene in scenes {
            let Some(song) = self.engine.song() else {
                return Ok(());
            };
            let active_song = active_song_track_ids(song, self.engine.position_seconds());
            let resolved = resolve_scene(&scene, song, active_song.as_ref());
            let targets: Vec<(String, TrackMix)> = self
                .scene_latches
                .update(&scene.id, resolved, |track_id| track_mix_of(song, track_id))
                .into_iter()
                // Only what moves: replaying an unchanged track would cut
                // a ramp that is still taking it there.
                .filter(|(track_id, target)| track_mix_of(song, track_id).as_ref() != Some(target))
                .collect();
            let ramp = if playing { scene.ramp_seconds } else { 0.0 };
            self.play_mix_targets(targets, ramp, audio)?;
        }
        Ok(())
    }

    /// Land every running ramp on its final value, in the engine and the
    /// model, and drop it. Stop and seek used to just drop them, which left
    /// the track wherever the ramp was at that tick (the model is mirrored
    /// from the ramp tick by tick).
    pub(super) fn finish_mix_ramps(&mut self, audio: &AudioController) -> Result<(), DesktopError> {
        let ramps = std::mem::take(&mut self.active_mix_ramps);
        if ramps.is_empty() {
            return Ok(());
        }
        for ramp in ramps {
            let volume = ramp.volume.map(|(_, to)| to);
            let pan = ramp.pan.map(|(_, to)| to);
            audio.update_live_track_mix(&ramp.track_id, volume, pan, None, None, None)?;
            self.mirror_track_mix_into_model(&ramp.track_id, volume, pan, None, None);
        }
        self.bump_mix_revision();
        Ok(())
    }

    /// Move each track to its target mix: mute and solo at once, volume and
    /// pan over `ramp_seconds` from where they are now (0 = at once). The
    /// model takes the target straight away; the ramp moves the live value
    /// and mirrors it back tick by tick.
    pub(super) fn play_mix_targets(
        &mut self,
        targets: Vec<(String, TrackMix)>,
        ramp_seconds: f64,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        let position_seconds = self.engine.position_seconds();
        let mut new_ramps: Vec<ActiveMixRamp> = Vec::new();
        let song = self.engine.song_mut()?;
        for (track_id, target) in targets {
            let Some(track) = song.tracks.iter_mut().find(|track| track.id == track_id) else {
                continue;
            };
            // Ramp from where the track sounds now: mid-ramp that is the
            // ramp's value, not the target the model already holds.
            let (mut from_volume, mut from_pan) = (track.volume, track.pan);
            if let Some(ramp) = self.active_mix_ramps.iter().find(|r| r.track_id == track_id) {
                let t = if ramp.duration_seconds > 0.0 {
                    ((position_seconds - ramp.start_position_seconds) / ramp.duration_seconds)
                        .clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let lerp = |(from, to): (f64, f64)| from + (to - from) * t;
                from_volume = ramp.volume.map(lerp).unwrap_or(from_volume);
                from_pan = ramp.pan.map(lerp).unwrap_or(from_pan);
            }
            track.volume = target.volume;
            track.pan = target.pan;
            track.muted = target.muted;
            track.solo = target.solo;
            // EQ (plan track-eq-2, paso 03): sin rampa, con el suavizado del
            // motor; solo si cambia y la pista lleva EQ. Se manda tras la
            // mezcla.
            let eq_change = (track.eq != target.eq && super::track_eq::track_kind_takes_automated_eq(track.kind))
                .then(|| target.eq.clone());
            if let Some(eq) = &eq_change {
                track.eq = eq.clone();
            }
            self.active_mix_ramps.retain(|existing| existing.track_id != track_id);

            let volume_moves = from_volume != target.volume;
            let pan_moves = from_pan != target.pan;
            if ramp_seconds > 0.0 && (volume_moves || pan_moves) {
                audio.update_live_track_mix(
                    &track_id,
                    None,
                    None,
                    Some(target.muted),
                    Some(target.solo),
                    None,
                )?;
                new_ramps.push(ActiveMixRamp {
                    track_id: track_id.clone(),
                    start_position_seconds: position_seconds,
                    duration_seconds: ramp_seconds,
                    volume: volume_moves.then_some((from_volume, target.volume)),
                    pan: pan_moves.then_some((from_pan, target.pan)),
                });
            } else {
                audio.update_live_track_mix(
                    &track_id,
                    Some(target.volume),
                    Some(target.pan),
                    Some(target.muted),
                    Some(target.solo),
                    None,
                )?;
            }
            if let Some(eq) = eq_change {
                audio.update_live_track_eq(&track_id, eq.as_ref())?;
            }
        }
        self.active_mix_ramps.extend(new_ramps);
        self.bump_mix_revision();
        Ok(())
    }

    pub(super) fn start_pending_automation_fade_if_due(
        &mut self,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        let position_seconds = self.engine.position_seconds();
        let Some(pending) = self.pending_automation_jump.as_mut() else {
            return Ok(());
        };
        let Some(duration_seconds) = pending.fade_out_seconds else {
            return Ok(());
        };
        if pending.fade_started {
            return Ok(());
        }
        if position_seconds + 0.001 >= (pending.execute_at_seconds - duration_seconds).max(0.0) {
            audio.start_master_fade(0.0, duration_seconds)?;
            pending.fade_started = true;
        }
        Ok(())
    }

    /// Starts the fade out of the programmed song/marker jump once the
    /// playhead enters its window (`execute_at - duration`). Only the native
    /// path needs this: the legacy fallback fades through the audio model.
    pub(super) fn start_pending_jump_fade_if_due(
        &mut self,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if self.pending_jump_fade_started {
            return Ok(());
        }
        let Some(pending) = self.engine.pending_marker_jump() else {
            return Ok(());
        };
        let Some(seconds) = scheduled_jump_fade_out_due(self.engine.position_seconds(), pending)
        else {
            return Ok(());
        };
        audio.start_master_fade(0.0, seconds)?;
        self.pending_jump_fade_started = true;
        Ok(())
    }

    /// "Immediate + fade out" fades from the click itself; the native jump
    /// was armed for the end of that fade (`native_region_jump_trigger_view_seconds`).
    pub(super) fn start_immediate_jump_fade(
        &mut self,
        was_playing: bool,
        trigger: &JumpTrigger,
        transition: &TransitionType,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if !was_playing || *trigger != JumpTrigger::Immediate {
            return Ok(());
        }
        if let TransitionType::FadeOut { duration_seconds } = transition {
            audio.start_master_fade(0.0, *duration_seconds)?;
            self.pending_jump_fade_started = true;
        }
        Ok(())
    }

    /// The programmed jump will not land where its fade out was heading
    /// (cancelled, replaced, seek): give the master its level back.
    pub(super) fn restore_gain_after_abandoned_jump_fade(
        &mut self,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if std::mem::take(&mut self.pending_jump_fade_started) {
            audio.start_master_fade(1.0, 0.0)?;
        }
        Ok(())
    }

    pub(super) fn schedule_native_marker_jump(
        &self,
        audio: &AudioController,
        source_song: &Song,
        pending_jump: &PendingMarkerJump,
    ) -> Result<(), DesktopError> {
        let target_seconds = source_song
            .marker_by_id(&pending_jump.target_marker_id)
            .map(|marker| warp_timeline_seconds_at(source_song, marker.start_seconds));
        // Same as regions: "immediate + fade" lands when the fade ends.
        let trigger_seconds = native_region_jump_trigger_view_seconds(source_song, pending_jump);
        if jump_debug_logging_enabled() {
            eprintln!(
                "[LT_JUMP_DEBUG][state] native_marker_schedule target={} source_execute={:.9} view_execute={:.9} view_target={:?}",
                pending_jump.target_marker_id,
                pending_jump.execute_at_seconds,
                trigger_seconds,
                target_seconds
            );
        }
        audio.schedule_jump_at_frame(
            &pending_jump.target_marker_id,
            NativeJumpTarget {
                kind: NativeJumpTargetKind::Marker,
                id: Some(pending_jump.target_marker_id.clone()),
                frame: None,
            },
            trigger_seconds,
            target_seconds,
            true,
        )
    }

    pub(super) fn schedule_native_region_jump(
        &self,
        audio: &AudioController,
        source_song: &Song,
        pending_jump: &PendingMarkerJump,
    ) -> Result<(), DesktopError> {
        if pending_jump.trigger == JumpTrigger::RegionEnd {
            return audio.schedule_region_end_jump(
                &pending_jump.target_marker_id,
                &pending_jump.target_marker_id,
                matches!(pending_jump.transition, TransitionType::FadeOut { .. }),
            );
        }

        let target_seconds = source_song
            .regions
            .iter()
            .find(|region| region.id == pending_jump.target_marker_id)
            .map(|region| warp_timeline_seconds_at(source_song, region.start_seconds));
        let trigger_seconds = native_region_jump_trigger_view_seconds(source_song, pending_jump);
        if jump_debug_logging_enabled() {
            eprintln!(
                "[LT_JUMP_DEBUG][state] native_region_schedule target={} source_execute={:.9} view_execute={:.9} view_target={:?}",
                pending_jump.target_marker_id,
                pending_jump.execute_at_seconds,
                trigger_seconds,
                target_seconds
            );
        }
        audio.schedule_jump_at_frame(
            &pending_jump.target_marker_id,
            NativeJumpTarget {
                kind: NativeJumpTargetKind::Region,
                id: Some(pending_jump.target_marker_id.clone()),
                frame: None,
            },
            trigger_seconds,
            target_seconds,
            matches!(pending_jump.transition, TransitionType::FadeOut { .. }),
        )
    }

    pub(super) fn reschedule_pending_jump_after_song_update(
        &mut self,
        audio: &AudioController,
        source_song: &Song,
        pending_jump: PendingMarkerJump,
    ) -> Result<(), DesktopError> {
        if source_song
            .marker_by_id(&pending_jump.target_marker_id)
            .is_some()
        {
            let scheduled = self.engine.schedule_marker_jump_with_song(
                source_song,
                &pending_jump.target_marker_id,
                pending_jump.trigger,
                pending_jump.transition,
            )?;
            if let Some(next_pending) = scheduled.as_ref() {
                self.schedule_native_marker_jump(audio, source_song, next_pending)?;
            } else {
                self.cancel_native_scheduled_jumps(audio)?;
            }
            return Ok(());
        }

        if source_song
            .regions
            .iter()
            .any(|region| region.id == pending_jump.target_marker_id)
        {
            let scheduled = self.engine.schedule_region_jump_with_song(
                source_song,
                &pending_jump.target_marker_id,
                pending_jump.trigger,
                pending_jump.transition,
            )?;
            if let Some(next_pending) = scheduled.as_ref() {
                self.schedule_native_region_jump(audio, source_song, next_pending)?;
            } else {
                self.cancel_native_scheduled_jumps(audio)?;
            }
            return Ok(());
        }

        self.cancel_native_scheduled_jumps(audio)
    }
}
