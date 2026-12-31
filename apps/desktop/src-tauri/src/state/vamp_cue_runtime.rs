//! The vamp started by an automation cue (`AutomationAction::StartVamp`).

use libretracks_audio::{ActiveVamp, PlaybackState, VampMode};
use libretracks_link::redundancy::TransportIntent;

use super::redundancy::vamp_mode_parts;
use super::DesktopSession;
use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;

/// A jump may be reported a hair before the exact target.
const LANDING_TOLERANCE_SECONDS: f64 = 0.01;

impl DesktopSession {
    /// Start the vamp around `at_seconds`. Returns whether it started one: it
    /// does nothing when that stretch is already looping (every pass crosses
    /// the cue again), when the person has just left that loop, or when they
    /// have programmed a jump, which wins.
    pub(super) fn start_vamp_from_automation(
        &mut self,
        bars: Option<u32>,
        at_seconds: f64,
        audio: &AudioController,
    ) -> Result<bool, DesktopError> {
        let covers_cue = |vamp: &ActiveVamp| {
            at_seconds >= vamp.start_seconds && at_seconds < vamp.end_seconds
        };
        if self.engine.pending_marker_jump().is_some()
            || self.engine.active_vamp().is_some_and(covers_cue)
            || self.released_vamp.as_ref().is_some_and(covers_cue)
        {
            return Ok(false);
        }
        let mode = bars.map_or(VampMode::Section, VampMode::Bars);
        // A stretch that cannot loop is not worth stopping the show's tick for.
        let Ok(active_vamp) = self.engine.start_vamp_at(mode.clone(), at_seconds) else {
            return Ok(false);
        };
        self.released_vamp = None;
        self.pending_automation_jump = None;
        self.cancel_native_scheduled_jumps(audio)?;
        if self.engine.playback_state() == PlaybackState::Playing {
            if let Some(song) = self.engine.song().cloned() {
                self.schedule_native_vamp_jump(audio, &song, &active_vamp)?;
            }
        }
        // The backup runs the same cue; this tells it the mode in case its
        // clock crossed it a moment apart from ours.
        let (mode_name, bars) = vamp_mode_parts(&mode);
        self.intents.emit(TransportIntent::ToggleVamp {
            enabled: true,
            mode: Some(mode_name.into()),
            bars,
        });
        Ok(true)
    }

    /// The person moved the playhead. Past the vamp's end the loop can no
    /// longer happen, so it is over: left on it would hold back every cue
    /// ahead. Before its end it stays, armed again for when it is reached.
    pub(super) fn settle_vamp_after_landing(
        &mut self,
        landing_seconds: f64,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        self.released_vamp = None;
        let Some(vamp) = self.engine.active_vamp() else {
            return Ok(());
        };
        let left_behind = landing_seconds >= vamp.end_seconds - LANDING_TOLERANCE_SECONDS;
        if left_behind {
            self.engine.clear_vamp();
        }
        if self.engine.pending_marker_jump().is_some() {
            // The native scheduler holds the programmed jump, not the loop.
            return Ok(());
        }
        if left_behind {
            self.cancel_native_scheduled_jumps(audio)?;
        } else {
            // A programmed jump took the loop's place in the scheduler.
            self.scheduled_native_vamp_loop = None;
        }
        Ok(())
    }
}
