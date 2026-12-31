//! Motor de audio y transporte.

use libretracks_core::tempo_ramp::{tempo_spans, TempoSpan};
use libretracks_core::{
    validate_loaded_song, Clip, DomainError, Marker, MarkerCategory, Song, SongRegion, Track, TrackKind,
};
use thiserror::Error;

fn jump_debug_enabled() -> bool {
    std::env::var("LIBRETRACKS_JUMP_DEBUG")
        .or_else(|_| std::env::var("LIBRETRACKS_AUDIO_DEBUG"))
        .map(|value| {
            matches!(
                value.as_str(),
                "1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON"
            )
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Empty,
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveClip {
    pub clip_id: String,
    pub track_id: String,
    pub track_name: String,
    pub file_path: String,
    pub audio_to: String,
    pub timeline_offset_seconds: f64,
    pub gain: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JumpTrigger {
    Immediate,
    NextMarker,
    NextSection,
    NextCue,
    RegionEnd,
    AfterBars(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VampMode {
    Section,
    SectionMarker,
    Cue,
    Bars(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActiveVamp {
    pub start_seconds: f64,
    pub end_seconds: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TransitionType {
    Instant,
    FadeOut { duration_seconds: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingMarkerJump {
    pub target_marker_id: String,
    pub target_marker_name: String,
    pub target_digit: Option<u8>,
    pub trigger: JumpTrigger,
    pub execute_at_seconds: f64,
    pub transition: TransitionType,
}

#[derive(Debug, Clone, PartialEq)]
struct PendingFadeJump {
    duration_seconds: f64,
    elapsed_seconds: f64,
    fade_started: bool,
}

#[derive(Debug, Error, PartialEq)]
pub enum AudioEngineError {
    #[error("song is invalid: {0}")]
    InvalidSong(#[from] DomainError),
    #[error("no song is loaded")]
    NoSongLoaded,
    #[error("position must be non-negative")]
    PositionOutOfRange,
    #[error("track not found: {0}")]
    TrackNotFound(String),
    #[error("marker not found: {0}")]
    MarkerNotFound(String),
    #[error("time signature is invalid: {0}")]
    InvalidTimeSignature(String),
    #[error("vamp range is invalid")]
    InvalidVampRange,
}

#[derive(Debug, Default)]
pub struct AudioEngine {
    song: Option<Song>,
    playback_state: PlaybackState,
    position_seconds: f64,
    pending_marker_jump: Option<PendingMarkerJump>,
    pending_fade_jump: Option<PendingFadeJump>,
    active_vamp: Option<ActiveVamp>,
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self::Empty
    }
}

impl AudioEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load_song(&mut self, song: Song) -> Result<(), AudioEngineError> {
        validate_loaded_song(&song)?;
        self.song = Some(song);
        self.playback_state = PlaybackState::Stopped;
        self.position_seconds = 0.0;
        self.pending_marker_jump = None;
        self.pending_fade_jump = None;
        self.active_vamp = None;

        Ok(())
    }

    pub fn playback_state(&self) -> PlaybackState {
        self.playback_state
    }

    pub fn position_seconds(&self) -> f64 {
        self.position_seconds
    }

    pub fn song(&self) -> Option<&Song> {
        self.song.as_ref()
    }

    pub fn song_mut(&mut self) -> Result<&mut Song, AudioEngineError> {
        self.song.as_mut().ok_or(AudioEngineError::NoSongLoaded)
    }

    pub fn pending_marker_jump(&self) -> Option<&PendingMarkerJump> {
        self.pending_marker_jump.as_ref()
    }

    pub fn active_vamp(&self) -> Option<&ActiveVamp> {
        self.active_vamp.as_ref()
    }

    pub fn play(&mut self) -> Result<(), AudioEngineError> {
        self.ensure_song_loaded()?;
        self.playback_state = PlaybackState::Playing;
        Ok(())
    }

    pub fn pause(&mut self) -> Result<(), AudioEngineError> {
        self.ensure_song_loaded()?;
        self.playback_state = PlaybackState::Paused;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), AudioEngineError> {
        self.ensure_song_loaded()?;
        self.playback_state = PlaybackState::Stopped;
        self.position_seconds = 0.0;
        self.pending_marker_jump = None;
        self.pending_fade_jump = None;
        self.active_vamp = None;
        Ok(())
    }

    pub fn seek(&mut self, position_seconds: f64) -> Result<(), AudioEngineError> {
        self.ensure_song_loaded()?;
        if position_seconds < 0.0 {
            return Err(AudioEngineError::PositionOutOfRange);
        }

        let should_clear_pending_jump = self
            .pending_marker_jump
            .as_ref()
            .map(|pending_jump| position_seconds >= pending_jump.execute_at_seconds)
            .unwrap_or(false);

        self.position_seconds = position_seconds;
        if should_clear_pending_jump {
            self.pending_marker_jump = None;
            self.pending_fade_jump = None;
        }
        Ok(())
    }

    pub fn sync_position_preserving_transport_state(
        &mut self,
        position_seconds: f64,
    ) -> Result<(), AudioEngineError> {
        self.ensure_song_loaded()?;
        if position_seconds < 0.0 {
            return Err(AudioEngineError::PositionOutOfRange);
        }

        self.position_seconds = position_seconds;
        Ok(())
    }

    pub fn current_marker(&self) -> Result<Option<Marker>, AudioEngineError> {
        let song = self.ensure_song_loaded()?;
        Ok(song.marker_at(self.position_seconds))
    }

    pub fn schedule_marker_jump(
        &mut self,
        target_marker_id: &str,
        trigger: JumpTrigger,
        transition: TransitionType,
    ) -> Result<Option<PendingMarkerJump>, AudioEngineError> {
        let song = self.ensure_song_loaded()?.clone();
        self.schedule_marker_jump_with_song(&song, target_marker_id, trigger, transition)
    }

    pub fn schedule_marker_jump_with_song(
        &mut self,
        timeline_song: &Song,
        target_marker_id: &str,
        trigger: JumpTrigger,
        transition: TransitionType,
    ) -> Result<Option<PendingMarkerJump>, AudioEngineError> {
        validate_loaded_song(timeline_song)?;
        let song = timeline_song;
        let target_marker = find_marker(song, target_marker_id)?;

        if trigger == JumpTrigger::Immediate && transition == TransitionType::Instant {
            if jump_debug_enabled() {
                eprintln!(
                    "[LT_JUMP_DEBUG][audio-model] marker_immediate target_marker={target_marker_id} from={:.9} to={:.9}",
                    self.position_seconds,
                    target_marker.start_seconds
                );
            }
            self.position_seconds = target_marker.start_seconds;
            self.pending_marker_jump = None;
            self.pending_fade_jump = None;
            return Ok(None);
        }

        let Some(execute_at_seconds) = jump_execute_at(song, self.position_seconds, &trigger)?
        else {
            if jump_debug_enabled() {
                eprintln!(
                    "[LT_JUMP_DEBUG][audio-model] marker_schedule_none target_marker={target_marker_id} trigger={trigger:?} position={:.9}",
                    self.position_seconds
                );
            }
            self.pending_marker_jump = None;
            return Ok(None);
        };

        if jump_debug_enabled() {
            eprintln!(
                "[LT_JUMP_DEBUG][audio-model] marker_scheduled target_marker={target_marker_id} trigger={trigger:?} transition={transition:?} position={:.9} execute_at={execute_at_seconds:.9}",
                self.position_seconds
            );
        }

        let pending_jump = PendingMarkerJump {
            target_marker_id: target_marker.id.clone(),
            target_marker_name: target_marker.name.clone(),
            target_digit: target_marker.digit,
            trigger,
            execute_at_seconds,
            transition,
        };

        self.pending_marker_jump = Some(pending_jump.clone());
        self.pending_fade_jump = None;
        Ok(Some(pending_jump))
    }

    pub fn schedule_region_jump(
        &mut self,
        target_region_id: &str,
        trigger: JumpTrigger,
        transition: TransitionType,
    ) -> Result<Option<PendingMarkerJump>, AudioEngineError> {
        let song = self.ensure_song_loaded()?.clone();
        self.schedule_region_jump_with_song(&song, target_region_id, trigger, transition)
    }

    pub fn schedule_region_jump_with_song(
        &mut self,
        timeline_song: &Song,
        target_region_id: &str,
        trigger: JumpTrigger,
        transition: TransitionType,
    ) -> Result<Option<PendingMarkerJump>, AudioEngineError> {
        validate_loaded_song(timeline_song)?;
        let song = timeline_song;
        let target_region = find_region(song, target_region_id)?;

        if trigger == JumpTrigger::Immediate && transition == TransitionType::Instant {
            if jump_debug_enabled() {
                eprintln!(
                    "[LT_JUMP_DEBUG][audio-model] region_immediate target_region={target_region_id} from={:.9} to={:.9}",
                    self.position_seconds,
                    target_region.start_seconds
                );
            }
            self.position_seconds = target_region.start_seconds;
            self.pending_marker_jump = None;
            self.pending_fade_jump = None;
            return Ok(None);
        }

        let Some(execute_at_seconds) = jump_execute_at(song, self.position_seconds, &trigger)?
        else {
            if jump_debug_enabled() {
                eprintln!(
                    "[LT_JUMP_DEBUG][audio-model] region_schedule_none target_region={target_region_id} trigger={trigger:?} position={:.9}",
                    self.position_seconds
                );
            }
            self.pending_marker_jump = None;
            return Ok(None);
        };

        if jump_debug_enabled() {
            eprintln!(
                "[LT_JUMP_DEBUG][audio-model] region_scheduled target_region={target_region_id} trigger={trigger:?} transition={transition:?} position={:.9} execute_at={execute_at_seconds:.9}",
                self.position_seconds
            );
        }

        let pending_jump = PendingMarkerJump {
            target_marker_id: target_region.id.clone(),
            target_marker_name: target_region.name.clone(),
            target_digit: None,
            trigger,
            execute_at_seconds,
            transition,
        };

        self.pending_marker_jump = Some(pending_jump.clone());
        self.pending_fade_jump = None;
        Ok(Some(pending_jump))
    }

    pub fn cancel_section_jump(&mut self) {
        self.pending_marker_jump = None;
        self.pending_fade_jump = None;
    }

    pub fn toggle_vamp(&mut self, mode: VampMode) -> Result<Option<ActiveVamp>, AudioEngineError> {
        self.pending_marker_jump = None;
        self.pending_fade_jump = None;
        self.ensure_song_loaded()?;

        if self.active_vamp.is_some() {
            self.active_vamp = None;
            return Ok(None);
        }

        self.start_vamp_at(mode, self.position_seconds).map(Some)
    }

    /// Turn the vamp off without touching a programmed jump.
    pub fn clear_vamp(&mut self) {
        self.active_vamp = None;
    }

    /// Turn the vamp on over the stretch around `position_seconds`, replacing
    /// the one that was on.
    pub fn start_vamp_at(
        &mut self,
        mode: VampMode,
        position_seconds: f64,
    ) -> Result<ActiveVamp, AudioEngineError> {
        let song = self.ensure_song_loaded()?;
        let active_vamp = match mode {
            VampMode::Section | VampMode::SectionMarker | VampMode::Cue => {
                let category = match mode {
                    VampMode::SectionMarker => Some(MarkerCategory::Section),
                    VampMode::Cue => Some(MarkerCategory::Cue),
                    _ => None,
                };
                let current_region = find_region_for_position(song, position_seconds);
                let start_seconds = song
                    .sorted_markers()
                    .into_iter()
                    .rev()
                    .find(|marker| marker.start_seconds <= position_seconds)
                    .map(|marker| marker.start_seconds)
                    .or_else(|| current_region.map(|region| region.start_seconds))
                    .unwrap_or(0.0);
                let end_seconds = song
                    .section_markers
                    .iter()
                    .filter(|marker| category.is_none_or(|category| marker.category() == category))
                    .filter(|marker| marker.start_seconds > start_seconds + f64::EPSILON)
                    .map(|marker| marker.start_seconds)
                    .min_by(|left, right| {
                        left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .or_else(|| current_region.map(|region| region.end_seconds))
                    .unwrap_or(song.duration_seconds);

                ActiveVamp {
                    start_seconds,
                    end_seconds,
                }
            }
            VampMode::Bars(bars) => {
                let resolved_regions = resolve_song_regions(song)?;
                let current_bar_index =
                    current_bar_index_for_position(&resolved_regions, position_seconds)?;
                let safe_bars = bars.max(1) as usize;
                let start_seconds =
                    cumulative_bar_start_seconds(&resolved_regions, current_bar_index);
                let end_seconds =
                    cumulative_bar_start_seconds(&resolved_regions, current_bar_index + safe_bars);

                ActiveVamp {
                    start_seconds,
                    end_seconds,
                }
            }
        };

        if active_vamp.end_seconds <= active_vamp.start_seconds + f64::EPSILON {
            return Err(AudioEngineError::InvalidVampRange);
        }

        if jump_debug_enabled() {
            eprintln!(
                "[LT_JUMP_DEBUG][audio-model] vamp_enabled mode={mode:?} position={:.9} start={:.9} end={:.9}",
                position_seconds,
                active_vamp.start_seconds,
                active_vamp.end_seconds
            );
        }
        self.active_vamp = Some(active_vamp.clone());
        Ok(active_vamp)
    }

    pub fn advance_transport(
        &mut self,
        delta_seconds: f64,
    ) -> Result<(f64, bool), AudioEngineError> {
        let song = self.ensure_song_loaded()?.clone();
        self.advance_transport_with_song(&song, delta_seconds)
    }

    pub fn advance_transport_with_song(
        &mut self,
        timeline_song: &Song,
        delta_seconds: f64,
    ) -> Result<(f64, bool), AudioEngineError> {
        if delta_seconds < 0.0 {
            return Err(AudioEngineError::PositionOutOfRange);
        }

        validate_loaded_song(timeline_song)?;
        let song = timeline_song.clone();
        let mut next_position = self.position_seconds + delta_seconds;
        let mut jump_executed = false;

        if let Some(pending_fade) = self.pending_fade_jump.as_mut() {
            pending_fade.elapsed_seconds += delta_seconds;
            self.position_seconds = next_position;
            return Ok((self.position_seconds, false));
        }

        if let Some(pending_jump) = self.pending_marker_jump.clone() {
            let execute_at = pending_jump.execute_at_seconds;
            let should_process_jump = match pending_jump.transition {
                TransitionType::Instant => execute_at <= next_position,
                TransitionType::FadeOut { duration_seconds } => {
                    let fade_start = (execute_at - duration_seconds).max(self.position_seconds);
                    fade_start <= next_position
                }
            };

            if should_process_jump {
                match pending_jump.transition {
                    TransitionType::Instant => {
                        let target_position =
                            resolve_pending_jump_target_start_seconds(&song, &pending_jump)?;
                        let overshoot = next_position - execute_at;
                        if jump_debug_enabled() {
                            eprintln!(
                                "[LT_JUMP_DEBUG][audio-model] pending_jump_due target={} previous={:.9} next_before={:.9} execute_at={execute_at:.9} target={target_position:.9} overshoot={overshoot:.9}",
                                pending_jump.target_marker_id,
                                self.position_seconds,
                                next_position
                            );
                        }
                        next_position = target_position + overshoot;
                        self.pending_marker_jump = None;
                        self.pending_fade_jump = None;
                        jump_executed = true;
                    }
                    TransitionType::FadeOut { duration_seconds } => {
                        let fade_start = (execute_at - duration_seconds).max(self.position_seconds);
                        if fade_start <= next_position {
                            let elapsed_seconds = (next_position - fade_start).max(0.0);
                            if jump_debug_enabled() {
                                eprintln!(
                                    "[LT_JUMP_DEBUG][audio-model] pending_fade_start target={} previous={:.9} next_before={:.9} fade_start={fade_start:.9} execute_at={execute_at:.9} duration={duration_seconds:.9} elapsed={elapsed_seconds:.9}",
                                    pending_jump.target_marker_id,
                                    self.position_seconds,
                                    next_position
                                );
                            }
                            self.pending_fade_jump.get_or_insert(PendingFadeJump {
                                duration_seconds,
                                elapsed_seconds,
                                fade_started: false,
                            });
                        }
                    }
                }
            }
        }

        if self.pending_fade_jump.is_some() {
            self.position_seconds = next_position;
            return Ok((self.position_seconds, false));
        }

        if let Some(active_vamp) = self.active_vamp.as_ref() {
            if next_position >= active_vamp.end_seconds {
                let vamp_duration = active_vamp.end_seconds - active_vamp.start_seconds;
                if vamp_duration <= f64::EPSILON {
                    return Err(AudioEngineError::InvalidVampRange);
                }

                let overshoot = next_position - active_vamp.end_seconds;
                if jump_debug_enabled() {
                    eprintln!(
                        "[LT_JUMP_DEBUG][audio-model] vamp_wrap previous={:.9} next_before={:.9} start={:.9} end={:.9} overshoot={overshoot:.9}",
                        self.position_seconds,
                        next_position,
                        active_vamp.start_seconds,
                        active_vamp.end_seconds
                    );
                }
                next_position = active_vamp.start_seconds;
            }
        }

        self.position_seconds = next_position;

        Ok((self.position_seconds, jump_executed))
    }

    pub fn take_pending_fade_out_request(&mut self) -> Option<f64> {
        let pending_fade = self.pending_fade_jump.as_mut()?;
        if pending_fade.fade_started {
            return None;
        }

        pending_fade.fade_started = true;
        Some((pending_fade.duration_seconds - pending_fade.elapsed_seconds).max(0.0))
    }

    pub fn pending_fade_duration_seconds(&self) -> Option<f64> {
        self.pending_fade_jump
            .as_ref()
            .map(|pending_fade| pending_fade.duration_seconds)
    }

    pub fn pending_fade_elapsed_seconds(&self) -> Option<f64> {
        self.pending_fade_jump
            .as_ref()
            .map(|pending_fade| pending_fade.elapsed_seconds)
    }

    pub fn complete_pending_fade_jump(&mut self) -> Result<Option<f64>, AudioEngineError> {
        let song = self.ensure_song_loaded()?.clone();
        self.complete_pending_fade_jump_with_song(&song)
    }

    pub fn complete_pending_fade_jump_with_song(
        &mut self,
        timeline_song: &Song,
    ) -> Result<Option<f64>, AudioEngineError> {
        let pending_jump = match self.pending_marker_jump.clone() {
            Some(pending_jump) => pending_jump,
            None => return Ok(None),
        };

        let Some(pending_fade) = self.pending_fade_jump.as_ref() else {
            return Ok(None);
        };
        if pending_fade.elapsed_seconds < pending_fade.duration_seconds {
            return Ok(None);
        }

        validate_loaded_song(timeline_song)?;
        self.position_seconds =
            resolve_pending_jump_target_start_seconds(timeline_song, &pending_jump)?;
        self.pending_marker_jump = None;
        self.pending_fade_jump = None;
        Ok(Some(self.position_seconds))
    }

    pub fn complete_pending_instant_jump(&mut self) -> Result<Option<f64>, AudioEngineError> {
        let song = self.ensure_song_loaded()?.clone();
        self.complete_pending_instant_jump_with_song(&song)
    }

    pub fn complete_pending_instant_jump_with_song(
        &mut self,
        timeline_song: &Song,
    ) -> Result<Option<f64>, AudioEngineError> {
        let pending_jump = match self.pending_marker_jump.clone() {
            Some(pending_jump) => pending_jump,
            None => return Ok(None),
        };

        if pending_jump.transition != TransitionType::Instant {
            return Ok(None);
        }

        validate_loaded_song(timeline_song)?;
        self.position_seconds =
            resolve_pending_jump_target_start_seconds(timeline_song, &pending_jump)?;
        self.pending_marker_jump = None;
        self.pending_fade_jump = None;
        Ok(Some(self.position_seconds))
    }

    pub fn complete_pending_native_jump(&mut self) -> Result<Option<f64>, AudioEngineError> {
        let song = self.ensure_song_loaded()?.clone();
        self.complete_pending_native_jump_with_song(&song)
    }

    pub fn complete_pending_native_jump_with_song(
        &mut self,
        timeline_song: &Song,
    ) -> Result<Option<f64>, AudioEngineError> {
        let pending_jump = match self.pending_marker_jump.clone() {
            Some(pending_jump) => pending_jump,
            None => return Ok(None),
        };
        validate_loaded_song(timeline_song)?;
        self.position_seconds =
            resolve_pending_jump_target_start_seconds(timeline_song, &pending_jump)?;
        self.pending_marker_jump = None;
        self.pending_fade_jump = None;
        Ok(Some(self.position_seconds))
    }

    pub fn active_clips(&self) -> Result<Vec<ActiveClip>, AudioEngineError> {
        self.active_clips_at(self.position_seconds)
    }

    pub fn active_clips_at(
        &self,
        position_seconds: f64,
    ) -> Result<Vec<ActiveClip>, AudioEngineError> {
        let song = self.ensure_song_loaded()?;
        let mut active_clips = Vec::new();

        for clip in &song.clips {
            if !is_clip_active(clip, position_seconds) {
                continue;
            }

            let track = find_track(song, &clip.track_id)?;
            let gain = self.effective_track_gain(&track.id)?;
            if gain <= 0.0 {
                continue;
            }

            active_clips.push(ActiveClip {
                clip_id: clip.id.clone(),
                track_id: track.id.clone(),
                track_name: track.name.clone(),
                file_path: clip.file_path.clone(),
                audio_to: effective_track_audio_to(song, &track.id)?,
                timeline_offset_seconds: position_seconds - clip.timeline_start_seconds,
                gain: gain * clip.gain,
            });
        }

        Ok(active_clips)
    }

    pub fn effective_track_gain(&self, track_id: &str) -> Result<f64, AudioEngineError> {
        let song = self.ensure_song_loaded()?;
        effective_track_gain(song, track_id)
    }

    pub fn effective_track_pan(&self, track_id: &str) -> Result<f64, AudioEngineError> {
        let song = self.ensure_song_loaded()?;
        effective_track_pan(song, track_id)
    }

    fn ensure_song_loaded(&self) -> Result<&Song, AudioEngineError> {
        self.song.as_ref().ok_or(AudioEngineError::NoSongLoaded)
    }
}

fn is_clip_active(clip: &Clip, position_seconds: f64) -> bool {
    let clip_end = clip.timeline_start_seconds + clip.duration_seconds;
    position_seconds >= clip.timeline_start_seconds && position_seconds < clip_end
}

fn find_track<'a>(song: &'a Song, track_id: &str) -> Result<&'a Track, AudioEngineError> {
    song.tracks
        .iter()
        .find(|track| track.id == track_id)
        .ok_or_else(|| AudioEngineError::TrackNotFound(track_id.to_string()))
}

fn find_marker<'a>(song: &'a Song, marker_id: &str) -> Result<&'a Marker, AudioEngineError> {
    song.marker_by_id(marker_id)
        .ok_or_else(|| AudioEngineError::MarkerNotFound(marker_id.to_string()))
}

fn find_region<'a>(song: &'a Song, region_id: &str) -> Result<&'a SongRegion, AudioEngineError> {
    song.regions
        .iter()
        .find(|region| region.id == region_id)
        .ok_or_else(|| AudioEngineError::MarkerNotFound(region_id.to_string()))
}

fn find_region_for_position(song: &Song, position_seconds: f64) -> Option<&SongRegion> {
    song.regions
        .iter()
        .find(|region| {
            position_seconds >= region.start_seconds && position_seconds < region.end_seconds
        })
        .or_else(|| {
            song.regions
                .iter()
                .rev()
                .find(|region| position_seconds >= region.start_seconds)
        })
}

fn jump_execute_at(
    song: &Song,
    current_position: f64,
    trigger: &JumpTrigger,
) -> Result<Option<f64>, AudioEngineError> {
    match trigger {
        JumpTrigger::Immediate => Ok(Some(current_position)),
        JumpTrigger::NextMarker => Ok(song
            .next_marker_after(current_position)
            .map(|marker| marker.start_seconds)),
        JumpTrigger::NextSection | JumpTrigger::NextCue => {
            let category = if *trigger == JumpTrigger::NextSection {
                MarkerCategory::Section
            } else {
                MarkerCategory::Cue
            };
            Ok(song.sorted_markers().into_iter().find(|marker| {
                marker.start_seconds > current_position && marker.category() == category
            }).map(|marker| marker.start_seconds))
        }
        JumpTrigger::RegionEnd => {
            Ok(find_region_for_position(song, current_position).map(|region| region.end_seconds))
        }
        JumpTrigger::AfterBars(bars) => Ok(Some(jump_execute_at_after_bars(
            song,
            current_position,
            *bars,
        )?)),
    }
}

fn jump_execute_at_after_bars(
    song: &Song,
    current_position: f64,
    bars: u32,
) -> Result<f64, AudioEngineError> {
    let resolved_regions = resolve_song_regions(song)?;
    let current_bar_index = current_bar_index_for_position(&resolved_regions, current_position)?;
    let target_bar_index = current_bar_index + bars as usize;

    Ok(cumulative_bar_start_seconds(
        &resolved_regions,
        target_bar_index,
    ))
}

fn resolve_pending_jump_target_start_seconds(
    song: &Song,
    pending_jump: &PendingMarkerJump,
) -> Result<f64, AudioEngineError> {
    if let Some(marker) = song.marker_by_id(&pending_jump.target_marker_id) {
        return Ok(marker.start_seconds);
    }

    Ok(find_region(song, &pending_jump.target_marker_id)?.start_seconds)
}

fn current_bar_index_for_position(
    resolved_regions: &[ResolvedSongRegion],
    position_seconds: f64,
) -> Result<usize, AudioEngineError> {
    let current_region =
        resolve_resolved_region_for_position(resolved_regions, position_seconds)
            .ok_or_else(|| AudioEngineError::InvalidTimeSignature("missing song region".into()))?;
    let position = position_seconds.max(current_region.start_seconds);
    Ok((current_region.cumulative_bars_start
        + current_region.bars_between(current_region.start_seconds, position)
        + f64::EPSILON)
        .floor() as usize)
}

#[derive(Debug, Clone, Copy)]
struct ResolvedSongRegion {
    start_seconds: f64,
    end_seconds: f64,
    quarters_per_bar: f64,
    /// The tempo across the region: a step, or the part of a ramp in it.
    tempo: TempoSpan,
    cumulative_bars_start: f64,
}

impl ResolvedSongRegion {
    fn bars_between(&self, from: f64, to: f64) -> f64 {
        self.tempo.quarters_between(from, to) / self.quarters_per_bar
    }

    /// The instant `bars` bars after the region's start.
    fn seconds_after_bars(&self, bars: f64) -> f64 {
        self.tempo
            .seconds_after(self.start_seconds, bars * self.quarters_per_bar)
    }
}

/// The region's tempo: the warp source's inside a warped song, else the
/// map's (a ramp included) between `start` and `end`.
fn region_tempo(song: &Song, spans: &[TempoSpan], start: f64, end: f64) -> TempoSpan {
    if let Some(source_bpm) = warp_source_bpm_at(song, start) {
        return TempoSpan::constant(start, source_bpm);
    }
    spans
        .iter()
        .rev()
        .find(|span| span.start <= start + 1.0e-9)
        .map_or(TempoSpan::constant(start, song.bpm), |span| {
            span.between(start, end)
        })
}

fn resolve_song_regions(song: &Song) -> Result<Vec<ResolvedSongRegion>, AudioEngineError> {
    let mut boundaries = Vec::with_capacity(
        song.tempo_markers.len() + song.time_signature_markers.len() + song.regions.len() * 2,
    );
    boundaries.extend(
        song.tempo_markers
            .iter()
            .filter(|marker| marker.start_seconds > 0.0)
            .map(|marker| (marker.start_seconds, None)),
    );
    boundaries.extend(
        song.time_signature_markers
            .iter()
            .filter(|marker| marker.start_seconds > 0.0)
            .map(|marker| (marker.start_seconds, Some(marker.signature.as_str()))),
    );
    for region in &song.regions {
        if region.end_seconds <= region.start_seconds {
            continue;
        }
        if region.start_seconds > 0.0 {
            boundaries.push((region.start_seconds, None));
        }
        if region.end_seconds > 0.0 {
            boundaries.push((region.end_seconds, None));
        }
    }
    boundaries.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let spans = tempo_spans(song);
    let mut resolved_regions = Vec::with_capacity(boundaries.len() + 1);
    let mut cumulative_bars_start = 0.0;
    let mut start_seconds = 0.0;
    let mut time_signature = song.time_signature.as_str();

    for (boundary_seconds, boundary_time_signature) in boundaries {
        if boundary_seconds <= start_seconds {
            if let Some(next_time_signature) = boundary_time_signature {
                time_signature = next_time_signature;
                // A second marker at the same spot: the bar still restarts.
                if start_seconds > 0.0 {
                    cumulative_bars_start = bar_count_at_timing_boundary(cumulative_bars_start);
                }
            }
            continue;
        }

        let region = ResolvedSongRegion {
            start_seconds,
            end_seconds: boundary_seconds,
            quarters_per_bar: quarters_per_bar(time_signature)?,
            tempo: region_tempo(song, &spans, start_seconds, boundary_seconds),
            cumulative_bars_start,
        };
        cumulative_bars_start += region.bars_between(start_seconds, boundary_seconds);
        resolved_regions.push(region);
        start_seconds = boundary_seconds;
        if let Some(next_time_signature) = boundary_time_signature {
            time_signature = next_time_signature;
            // A time signature marker starts a bar, as the metronome and the
            // timeline grid do (`barCountAtTimingBoundary` in
            // packages/shared/src/timelineMath.ts, `bar_count_at_timing_boundary`
            // in models/view.rs). A tempo marker alone keeps the phase going.
            cumulative_bars_start = bar_count_at_timing_boundary(cumulative_bars_start);
        }
    }

    resolved_regions.push(ResolvedSongRegion {
        start_seconds,
        end_seconds: f64::MAX,
        quarters_per_bar: quarters_per_bar(time_signature)?,
        tempo: region_tempo(song, &spans, start_seconds, f64::INFINITY),
        cumulative_bars_start,
    });

    Ok(resolved_regions)
}

fn warp_source_bpm_at(song: &Song, position_seconds: f64) -> Option<f64> {
    song.regions.iter().find_map(|region| {
        if !region.warp_enabled
            || position_seconds < region.start_seconds
            || position_seconds >= region.end_seconds
        {
            return None;
        }

        let source_bpm = region.warp_source_bpm?;
        if source_bpm.is_finite() && source_bpm > 0.0 {
            Some(source_bpm)
        } else {
            None
        }
    })
}

fn resolve_resolved_region_for_position(
    resolved_regions: &[ResolvedSongRegion],
    position_seconds: f64,
) -> Option<&ResolvedSongRegion> {
    resolved_regions
        .iter()
        .find(|region| {
            position_seconds >= region.start_seconds && position_seconds < region.end_seconds
        })
        .or_else(|| {
            resolved_regions
                .iter()
                .rev()
                .find(|region| position_seconds >= region.end_seconds)
        })
        .or_else(|| resolved_regions.first())
}

fn cumulative_bar_start_seconds(
    resolved_regions: &[ResolvedSongRegion],
    target_bar_index: usize,
) -> f64 {
    // Latest region first: a bar line on a time signature marker belongs to
    // the region it starts, not to the sliver before it.
    for region in resolved_regions.iter().rev() {
        let local_bar_index = target_bar_index as f64 - region.cumulative_bars_start;
        let start_seconds = region.seconds_after_bars(local_bar_index);
        if local_bar_index >= -f64::EPSILON && start_seconds <= region.end_seconds + f64::EPSILON {
            return start_seconds.clamp(region.start_seconds, region.end_seconds);
        }
    }

    resolved_regions
        .last()
        .map(|region| region.end_seconds)
        .unwrap_or(0.0)
}

/// How far (in bars) a time signature marker may sit from a bar line and still
/// be on it: markers placed from audio land a few ms off the rounded grid.
const BAR_BOUNDARY_TOLERANCE: f64 = 0.02;

/// Bar count at a time signature marker: the next whole bar, unless already
/// within the tolerance of one.
fn bar_count_at_timing_boundary(cumulative_bars: f64) -> f64 {
    let nearest = cumulative_bars.round();
    if (cumulative_bars - nearest).abs() <= BAR_BOUNDARY_TOLERANCE {
        nearest
    } else {
        (cumulative_bars - 1.0e-9).ceil()
    }
}

fn quarters_per_bar(time_signature: &str) -> Result<f64, AudioEngineError> {
    let (numerator, denominator) = parse_time_signature(time_signature)?;
    Ok(f64::from(numerator) * (4.0 / f64::from(denominator)))
}

fn parse_time_signature(time_signature: &str) -> Result<(u32, u32), AudioEngineError> {
    let (numerator, denominator) = time_signature
        .split_once('/')
        .ok_or_else(|| AudioEngineError::InvalidTimeSignature(time_signature.to_string()))?;

    let numerator = numerator
        .parse::<u32>()
        .map_err(|_| AudioEngineError::InvalidTimeSignature(time_signature.to_string()))?;
    let denominator = denominator
        .parse::<u32>()
        .map_err(|_| AudioEngineError::InvalidTimeSignature(time_signature.to_string()))?;

    if numerator == 0 || denominator == 0 {
        return Err(AudioEngineError::InvalidTimeSignature(
            time_signature.to_string(),
        ));
    }

    Ok((numerator, denominator))
}

fn effective_track_gain(song: &Song, track_id: &str) -> Result<f64, AudioEngineError> {
    let track = find_track(song, track_id)?;
    let is_any_track_soloed = song.tracks.iter().any(|candidate| candidate.solo);

    if is_any_track_soloed && !is_track_soloed_in_hierarchy(song, track)? {
        return Ok(0.0);
    }

    if track.muted {
        return Ok(0.0);
    }

    let mut gain = track.volume;
    let mut cursor = track.parent_track_id.as_deref();

    while let Some(parent_track_id) = cursor {
        let parent_track = find_track(song, parent_track_id)?;
        if parent_track.kind != TrackKind::Folder {
            return Err(AudioEngineError::TrackNotFound(parent_track_id.to_string()));
        }

        if parent_track.muted {
            return Ok(0.0);
        }

        gain *= parent_track.volume;
        cursor = parent_track.parent_track_id.as_deref();
    }

    Ok(gain)
}

fn effective_track_pan(song: &Song, track_id: &str) -> Result<f64, AudioEngineError> {
    let track = find_track(song, track_id)?;
    let mut pan = track.pan;
    let mut cursor = track.parent_track_id.as_deref();

    while let Some(parent_track_id) = cursor {
        let parent_track = find_track(song, parent_track_id)?;
        if parent_track.kind != TrackKind::Folder {
            return Err(AudioEngineError::TrackNotFound(parent_track_id.to_string()));
        }

        pan += parent_track.pan;
        cursor = parent_track.parent_track_id.as_deref();
    }

    Ok(pan.clamp(-1.0, 1.0))
}

fn effective_track_audio_to(song: &Song, track_id: &str) -> Result<String, AudioEngineError> {
    let mut track = find_track(song, track_id)?;
    let mut depth = 0;

    while depth < 8 {
        let route = track.audio_to.trim().to_ascii_lowercase();
        if !route.is_empty() && route != "inherit" {
            return Ok(route);
        }

        let Some(parent_track_id) = track.parent_track_id.as_deref() else {
            break;
        };

        let parent_track = find_track(song, parent_track_id)?;
        if parent_track.kind != TrackKind::Folder {
            return Err(AudioEngineError::TrackNotFound(parent_track_id.to_string()));
        }

        track = parent_track;
        depth += 1;
    }

    Ok("master".to_string())
}

fn is_track_soloed_in_hierarchy(song: &Song, track: &Track) -> Result<bool, AudioEngineError> {
    if track.solo {
        return Ok(true);
    }

    let mut cursor = track.parent_track_id.as_deref();

    while let Some(parent_track_id) = cursor {
        let parent_track = find_track(song, parent_track_id)?;
        if parent_track.kind != TrackKind::Folder {
            return Err(AudioEngineError::TrackNotFound(parent_track_id.to_string()));
        }

        if parent_track.solo {
            return Ok(true);
        }

        cursor = parent_track.parent_track_id.as_deref();
    }

    Ok(false)
}

#[cfg(test)]
mod tests {
    use libretracks_core::{
        warp_timeline_seconds_at, Clip, Marker, MarkerKind, Song, SongRegion, Track, TrackKind,
    };

    use crate::{
        ActiveVamp, AudioEngine, AudioEngineError, JumpTrigger, PlaybackState, TransitionType,
        VampMode,
    };

    fn demo_song() -> Song {
        Song {
            id: "song_001".into(),
            title: "Digno y Santo".into(),
            artist: Some("Ejemplo".into()),
            key: Some("D".into()),
            bpm: 72.0,
            time_signature: "4/4".into(),
            duration_seconds: 24.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
                drum_loop: None,
                lyrics: None,
                key_changes: Vec::new(),
                id: "region_1".into(),
                name: "Digno y Santo".into(),
                start_seconds: 0.0,
                end_seconds: 24.0,
                transpose_semitones: 0,
                warp_enabled: false,
                warp_source_bpm: None,
                key: None,
                master: libretracks_core::SongMaster::default(),
                compact_column_width_rem: None,
                chart: None,
                cover_image: None,
                voice_guide_count_style: None,
                structure: None,
                pitch_changes: Vec::new(),
                medley: None,
            }],
            tracks: vec![
                Track {
                    eq: None,
                    id: "folder_monitor".into(),
                    name: "Click + Guide".into(),
                    kind: TrackKind::Folder,
                    parent_track_id: None,
                    volume: 0.5,
                    pan: 0.0,
                    muted: false,
                    solo: false,
                    transpose_enabled: true,
                    audio_to: "ext:2-3".to_string(),
                    channel_mode: Default::default(),
                    color: None,
                    auto_created: false,
                    midi_port: None,
                    midi_channel: 1,
                    midi_enabled: true,
                    collapsed: false,
                    height_offset: None,
                    match_aliases: Vec::new(),
                    guide: None,
                    song_region_id: None,
                },
                Track {
                    eq: None,
                    id: "track_click".into(),
                    name: "Click".into(),
                    kind: TrackKind::Audio,
                    parent_track_id: Some("folder_monitor".into()),
                    volume: 0.8,
                    pan: 0.0,
                    muted: false,
                    solo: false,
                    transpose_enabled: true,
                    audio_to: "ext:2-3".to_string(),
                    channel_mode: Default::default(),
                    color: None,
                    auto_created: false,
                    midi_port: None,
                    midi_channel: 1,
                    midi_enabled: true,
                    collapsed: false,
                    height_offset: None,
                    match_aliases: Vec::new(),
                    guide: None,
                    song_region_id: None,
                },
                Track {
                    eq: None,
                    id: "folder_main".into(),
                    name: "Drums + Bass".into(),
                    kind: TrackKind::Folder,
                    parent_track_id: None,
                    volume: 0.7,
                    pan: 0.0,
                    muted: false,
                    solo: false,
                    transpose_enabled: true,
                    audio_to: "master".to_string(),
                    channel_mode: Default::default(),
                    color: None,
                    auto_created: false,
                    midi_port: None,
                    midi_channel: 1,
                    midi_enabled: true,
                    collapsed: false,
                    height_offset: None,
                    match_aliases: Vec::new(),
                    guide: None,
                    song_region_id: None,
                },
                Track {
                    eq: None,
                    id: "track_drums".into(),
                    name: "Drums".into(),
                    kind: TrackKind::Audio,
                    parent_track_id: Some("folder_main".into()),
                    volume: 0.5,
                    pan: 0.0,
                    muted: false,
                    solo: false,
                    transpose_enabled: true,
                    audio_to: "master".to_string(),
                    channel_mode: Default::default(),
                    color: None,
                    auto_created: false,
                    midi_port: None,
                    midi_channel: 1,
                    midi_enabled: true,
                    collapsed: false,
                    height_offset: None,
                    match_aliases: Vec::new(),
                    guide: None,
                    song_region_id: None,
                },
            ],
            clips: vec![
                Clip { owner_region_id: None,
                    id: "clip_click".into(),
                    track_id: "track_click".into(),
                    file_path: "audio/click.wav".into(),
                    timeline_start_seconds: 0.0,
                    source_start_seconds: 0.0,
                    duration_seconds: 5.0,
                    gain: 1.0,
                    fade_in_seconds: None,
                    fade_out_seconds: None,
                    fade_in_curve: None,
                    fade_out_curve: None,
                    color: None,
                },
                Clip { owner_region_id: None,
                    id: "clip_drums".into(),
                    track_id: "track_drums".into(),
                    file_path: "audio/drums.wav".into(),
                    timeline_start_seconds: 10.0,
                    source_start_seconds: 0.0,
                    duration_seconds: 4.0,
                    gain: 0.9,
                    fade_in_seconds: None,
                    fade_out_seconds: None,
                    fade_in_curve: None,
                    fade_out_curve: None,
                    color: None,
                },
            ],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![
                Marker { owner_region_id: None,
                    id: "section_intro".into(),
                    name: "Intro".into(),
                    start_seconds: 0.0,
                    digit: Some(1),
                    kind: MarkerKind::Custom,
                    variant: None,
                    color: None,
                    category_override: None,
                    cue_name: None,
                },
                Marker { owner_region_id: None,
                    id: "section_break".into(),
                    name: "Break".into(),
                    start_seconds: 8.0,
                    digit: None,
                    kind: MarkerKind::Custom,
                    variant: None,
                    color: None,
                    category_override: None,
                    cue_name: None,
                },
                Marker { owner_region_id: None,
                    id: "section_outro".into(),
                    name: "Outro".into(),
                    start_seconds: 12.0,
                    digit: Some(2),
                    kind: MarkerKind::Custom,
                    variant: None,
                    color: None,
                    category_override: None,
                    cue_name: None,
                },
            ],
        }
    }

    fn multi_region_song() -> Song {
        Song {
            id: "song_regions".into(),
            title: "Regions Demo".into(),
            artist: None,
            key: None,
            bpm: 120.0,
            time_signature: "4/4".into(),
            duration_seconds: 18.0,
            tempo_markers: vec![
                libretracks_core::TempoMarker {
                    id: "tempo_bridge".into(),
                    start_seconds: 8.0,
                    bpm: 120.0,
                    ramp: false,
                    source_bpm: None,
                },
                libretracks_core::TempoMarker {
                    id: "tempo_outro".into(),
                    start_seconds: 14.0,
                    bpm: 60.0,
                    ramp: false,
                    source_bpm: None,
                },
            ],
            time_signature_markers: vec![],
            regions: vec![
                SongRegion { crossfade_seconds: None, crossfade_shape: None,
                    drum_loop: None,
                    lyrics: None,
                    key_changes: Vec::new(),
                    id: "region_intro".into(),
                    name: "Intro".into(),
                    start_seconds: 0.0,
                    end_seconds: 8.0,
                    transpose_semitones: 0,
                    warp_enabled: false,
                    warp_source_bpm: None,
                    key: None,
                    master: libretracks_core::SongMaster::default(),
                    compact_column_width_rem: None,
                    chart: None,
                    cover_image: None,
                    voice_guide_count_style: None,
                    structure: None,
                    pitch_changes: Vec::new(),
                    medley: None,
                },
                SongRegion { crossfade_seconds: None, crossfade_shape: None,
                    drum_loop: None,
                    lyrics: None,
                    key_changes: Vec::new(),
                    id: "region_bridge".into(),
                    name: "Bridge".into(),
                    start_seconds: 8.0,
                    end_seconds: 14.0,
                    transpose_semitones: 0,
                    warp_enabled: false,
                    warp_source_bpm: None,
                    key: None,
                    master: libretracks_core::SongMaster::default(),
                    compact_column_width_rem: None,
                    chart: None,
                    cover_image: None,
                    voice_guide_count_style: None,
                    structure: None,
                    pitch_changes: Vec::new(),
                    medley: None,
                },
                SongRegion { crossfade_seconds: None, crossfade_shape: None,
                    drum_loop: None,
                    lyrics: None,
                    key_changes: Vec::new(),
                    id: "region_outro".into(),
                    name: "Outro".into(),
                    start_seconds: 14.0,
                    end_seconds: 18.0,
                    transpose_semitones: 0,
                    warp_enabled: false,
                    warp_source_bpm: None,
                    key: None,
                    master: libretracks_core::SongMaster::default(),
                    compact_column_width_rem: None,
                    chart: None,
                    cover_image: None,
                    voice_guide_count_style: None,
                    structure: None,
                    pitch_changes: Vec::new(),
                    medley: None,
                },
            ],
            tracks: vec![Track {
                eq: None,
                id: "track_main".into(),
                name: "Main".into(),
                kind: TrackKind::Audio,
                parent_track_id: None,
                volume: 1.0,
                pan: 0.0,
                muted: false,
                solo: false,
                transpose_enabled: true,
                audio_to: "master".to_string(),
                channel_mode: Default::default(),
                color: None,
                auto_created: false,
                midi_port: None,
                midi_channel: 1,
                midi_enabled: true,
                collapsed: false,
                height_offset: None,
                match_aliases: Vec::new(),
                guide: None,
                song_region_id: None,
            }],
            // One clip per region so each respects the "clip inside one
            // region" invariant. Together they cover the full timeline
            // exactly as the original single-clip fixture did.
            clips: vec![
                Clip { owner_region_id: None,
                    id: "clip_main_intro".into(),
                    track_id: "track_main".into(),
                    file_path: "audio/main.wav".into(),
                    timeline_start_seconds: 0.0,
                    source_start_seconds: 0.0,
                    duration_seconds: 8.0,
                    gain: 1.0,
                    fade_in_seconds: None,
                    fade_out_seconds: None,
                    fade_in_curve: None,
                    fade_out_curve: None,
                    color: None,
                },
                Clip { owner_region_id: None,
                    id: "clip_main_bridge".into(),
                    track_id: "track_main".into(),
                    file_path: "audio/main.wav".into(),
                    timeline_start_seconds: 8.0,
                    source_start_seconds: 8.0,
                    duration_seconds: 6.0,
                    gain: 1.0,
                    fade_in_seconds: None,
                    fade_out_seconds: None,
                    fade_in_curve: None,
                    fade_out_curve: None,
                    color: None,
                },
                Clip { owner_region_id: None,
                    id: "clip_main_outro".into(),
                    track_id: "track_main".into(),
                    file_path: "audio/main.wav".into(),
                    timeline_start_seconds: 14.0,
                    source_start_seconds: 14.0,
                    duration_seconds: 4.0,
                    gain: 1.0,
                    fade_in_seconds: None,
                    fade_out_seconds: None,
                    fade_in_curve: None,
                    fade_out_curve: None,
                    color: None,
                },
            ],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![
                Marker { owner_region_id: None,
                    id: "section_intro".into(),
                    name: "Intro".into(),
                    digit: Some(1),
                    start_seconds: 0.0,
                    kind: MarkerKind::Custom,
                    variant: None,
                    color: None,
                    category_override: None,
                    cue_name: None,
                },
                Marker { owner_region_id: None,
                    id: "section_outro".into(),
                    name: "Outro".into(),
                    digit: Some(2),
                    start_seconds: 15.0,
                    kind: MarkerKind::Custom,
                    variant: None,
                    color: None,
                    category_override: None,
                    cue_name: None,
                },
            ],
        }
    }

    #[test]
    fn starts_empty() {
        let engine = AudioEngine::new();

        assert_eq!(engine.playback_state(), PlaybackState::Empty);
        assert_eq!(engine.position_seconds(), 0.0);
        assert!(engine.song().is_none());
    }

    #[test]
    fn play_changes_state_after_loading_song() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");

        engine.play().expect("play should work");

        assert_eq!(engine.playback_state(), PlaybackState::Playing);
    }

    #[test]
    fn effective_track_pan_accumulates_folder_pan_and_clamps() {
        let mut song = demo_song();
        song.tracks[0].pan = -0.35;
        song.tracks[1].pan = -0.8;
        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");

        let pan = engine
            .effective_track_pan("track_click")
            .expect("effective pan should resolve");

        assert!((pan + 1.0).abs() < 0.000_001);
    }

    #[test]
    fn active_clip_inherits_folder_audio_route() {
        let mut song = demo_song();
        song.tracks[0].audio_to = "ext:2-3".into();
        song.tracks[1].audio_to = "inherit".into();

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");

        let clips = engine
            .active_clips_at(1.0)
            .expect("active clips should resolve");

        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].audio_to, "ext:2-3");
    }

    #[test]
    fn active_clip_child_route_overrides_folder_route() {
        let mut song = demo_song();
        song.tracks[0].audio_to = "ext:2-3".into();
        song.tracks[1].audio_to = "master".into();

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");

        let clips = engine
            .active_clips_at(1.0)
            .expect("active clips should resolve");

        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].audio_to, "master");
    }

    #[test]
    fn stop_resets_position() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(4.5).expect("seek should work");

        engine.stop().expect("stop should work");

        assert_eq!(engine.playback_state(), PlaybackState::Stopped);
        assert_eq!(engine.position_seconds(), 0.0);
    }

    #[test]
    fn pause_preserves_position() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(3.0).expect("seek should work");

        engine.pause().expect("pause should work");

        assert_eq!(engine.playback_state(), PlaybackState::Paused);
        assert_eq!(engine.position_seconds(), 3.0);
    }

    #[test]
    fn seek_changes_position() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");

        engine.seek(12.5).expect("seek should work");

        assert_eq!(engine.position_seconds(), 12.5);
    }

    #[test]
    fn seek_allows_positions_after_song_end() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");

        engine.seek(30.0).expect("seek past song end should work");

        assert_eq!(engine.position_seconds(), 30.0);
    }

    #[test]
    fn seek_rejects_negative_positions() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");

        let error = engine.seek(-0.1).expect_err("negative seek should fail");

        assert_eq!(error, AudioEngineError::PositionOutOfRange);
        assert_eq!(engine.position_seconds(), 0.0);
    }

    #[test]
    fn advance_transport_continues_after_song_end() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(11.0).expect("seek should work");
        engine.play().expect("play should work");

        let (position, jump_executed) = engine
            .advance_transport(3.0)
            .expect("transport should advance past song end");

        assert_eq!(engine.playback_state(), PlaybackState::Playing);
        assert!((position - 14.0).abs() < 0.0001);
        assert!(!jump_executed);
    }

    #[test]
    fn immediate_marker_jump_moves_transport_now() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(1.0).expect("seek should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::Immediate,
                TransitionType::Instant,
            )
            .expect("jump should schedule");

        assert!(scheduled.is_none());
        assert_eq!(engine.position_seconds(), 12.0);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn category_filtered_jumps_and_vamps_respect_marker_overrides() {
        let mut song = demo_song();
        song.section_markers[0].start_seconds = 0.0;
        song.section_markers[1].start_seconds = 4.0;
        song.section_markers[1].category_override = Some(libretracks_core::MarkerCategory::Cue);
        song.section_markers[2].start_seconds = 8.0;

        assert_eq!(super::jump_execute_at(&song, 1.0, &JumpTrigger::NextMarker).unwrap(), Some(4.0));
        assert_eq!(super::jump_execute_at(&song, 1.0, &JumpTrigger::NextSection).unwrap(), Some(8.0));
        assert_eq!(super::jump_execute_at(&song, 1.0, &JumpTrigger::NextCue).unwrap(), Some(4.0));
        assert_eq!(super::jump_execute_at(&song, 4.0, &JumpTrigger::NextCue).unwrap(), None);

        let mut next_cue = song.section_markers[1].clone();
        next_cue.id = "next-cue".into();
        next_cue.start_seconds = 12.0;
        song.section_markers.push(next_cue);

        let mut engine = AudioEngine::new();
        engine.load_song(song).unwrap();
        engine.seek(5.0).unwrap();
        assert_eq!(engine.toggle_vamp(VampMode::SectionMarker).unwrap(), Some(ActiveVamp {
            start_seconds: 4.0,
            end_seconds: 8.0,
        }));
        engine.toggle_vamp(VampMode::SectionMarker).unwrap();
        engine.seek(9.0).unwrap();
        let cue_vamp = engine.toggle_vamp(VampMode::Cue).unwrap().unwrap();
        assert_eq!(cue_vamp.start_seconds, 8.0);
        assert_eq!(cue_vamp.end_seconds, 12.0);
    }

    #[test]
    fn jump_at_next_marker_is_scheduled_and_executed() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::NextMarker,
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert_eq!(scheduled.target_marker_name, "Outro");

        let (position, jump_executed) = engine
            .advance_transport(3.0)
            .expect("transport should advance");

        assert!((position - 13.0).abs() < 0.0001);
        assert!(jump_executed);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn jump_after_bars_counts_from_the_current_bar() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(1.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::AfterBars(2),
                TransitionType::Instant,
            )
            .expect("jump should schedule");

        let (position, jump_executed) = engine
            .advance_transport(6.0)
            .expect("transport should advance");

        assert!((position - 12.3333333333).abs() < 0.0001);
        assert!(jump_executed);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn syncing_position_preserves_pending_jump() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(1.0).expect("seek should work");
        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::AfterBars(2),
                TransitionType::Instant,
            )
            .expect("jump should schedule");

        engine
            .sync_position_preserving_transport_state(2.0)
            .expect("position should sync");

        assert_eq!(engine.position_seconds(), 2.0);
        assert!(engine.pending_marker_jump().is_some());
    }

    #[test]
    fn four_bar_jump_uses_the_local_bar_count_even_near_song_end() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(7.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::AfterBars(4),
                TransitionType::Instant,
            )
            .expect("jump should schedule");

        let (position, jump_executed) = engine
            .advance_transport(14.0)
            .expect("transport should advance");

        assert!((position - 13.0).abs() < 0.0001);
        assert!(jump_executed);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn jump_after_bars_crosses_tempo_markers_using_cumulative_bars() {
        let mut engine = AudioEngine::new();
        engine
            .load_song(multi_region_song())
            .expect("song should load");
        engine.seek(7.0).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::AfterBars(2),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert!((scheduled.execute_at_seconds - 10.0).abs() < 0.0001);

        let (position, jump_executed) = engine
            .advance_transport(3.0)
            .expect("transport should advance");

        assert!((position - 15.0).abs() < 0.0001);
        assert!(jump_executed);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn jump_after_bars_keeps_bar_phase_through_mid_bar_tempo_changes() {
        let mut song = demo_song();
        song.bpm = 120.0;
        song.duration_seconds = 8.0;
        song.tempo_markers = vec![libretracks_core::TempoMarker {
            id: "tempo_mid_bar".into(),
            start_seconds: 1.25,
            bpm: 60.0,
            ramp: false,
            source_bpm: None,
        }];
        song.section_markers = vec![Marker { owner_region_id: None,
            id: "section_target".into(),
            name: "Target".into(),
            start_seconds: 6.0,
            digit: None,
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        }];

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");
        engine.seek(1.3).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_target",
                JumpTrigger::AfterBars(1),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert!((scheduled.execute_at_seconds - 2.75).abs() < 0.0001);
    }

    #[test]
    fn jump_after_bars_counts_bars_along_a_tempo_ramp() {
        // 60 → 120 BPM over 10 s: bar 2 (4 quarters in) arrives sooner than
        // at a steady 60 (4 s): 60·t + 3·t² = 240 → t ≈ 3.416 s.
        let mut song = demo_song();
        song.bpm = 60.0;
        song.duration_seconds = 20.0;
        song.tempo_markers = vec![
            libretracks_core::TempoMarker {
                id: "ramp".into(),
                start_seconds: 0.0,
                bpm: 60.0,
                ramp: true,
                source_bpm: None,
            },
            libretracks_core::TempoMarker {
                id: "fast".into(),
                start_seconds: 10.0,
                bpm: 120.0,
                ramp: false,
                source_bpm: None,
            },
        ];
        song.section_markers = vec![Marker { owner_region_id: None,
            id: "section_target".into(),
            name: "Target".into(),
            start_seconds: 15.0,
            digit: None,
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        }];

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");
        engine.seek(0.5).expect("seek should work");
        engine.play().expect("play should work");
        let scheduled = engine
            .schedule_marker_jump(
                "section_target",
                JumpTrigger::AfterBars(1),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        let expected = (-60.0 + (3600.0_f64 + 2880.0).sqrt()) / 6.0;
        assert!(
            (scheduled.execute_at_seconds - expected).abs() < 0.0001,
            "{}",
            scheduled.execute_at_seconds
        );
    }

    #[test]
    fn jump_after_bars_uses_time_signature_markers() {
        let mut song = demo_song();
        song.bpm = 120.0;
        song.duration_seconds = 12.0;
        song.time_signature = "4/4".into();
        song.time_signature_markers = vec![libretracks_core::TimeSignatureMarker {
            id: "sig_3_4".into(),
            start_seconds: 4.0,
            signature: "3/4".into(),
        }];
        song.section_markers = vec![Marker { owner_region_id: None,
            id: "section_target".into(),
            name: "Target".into(),
            start_seconds: 10.0,
            digit: None,
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        }];

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");
        engine.seek(4.1).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_target",
                JumpTrigger::AfterBars(2),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert!((scheduled.execute_at_seconds - 7.0).abs() < 0.0001);
    }

    #[test]
    fn jump_after_bars_restarts_the_bar_at_an_off_grid_time_signature_marker() {
        // 120 bpm 4/4 = 2 s per bar. A 4/4 marker at 5 s sits mid-bar (bar
        // 2.5): the metronome and the grid restart the bar there, so the bar
        // lines after it are 5, 7, 9, 11 and the jump must land on one.
        let mut song = demo_song();
        song.bpm = 120.0;
        song.duration_seconds = 14.0;
        song.time_signature = "4/4".into();
        song.time_signature_markers = vec![libretracks_core::TimeSignatureMarker {
            id: "sig_restart".into(),
            start_seconds: 5.0,
            signature: "4/4".into(),
        }];
        song.section_markers = vec![Marker { owner_region_id: None,
            id: "section_target".into(),
            name: "Target".into(),
            start_seconds: 12.0,
            digit: None,
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        }];

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");
        engine.seek(5.5).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_target",
                JumpTrigger::AfterBars(2),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert!(
            (scheduled.execute_at_seconds - 9.0).abs() < 0.0001,
            "got {}",
            scheduled.execute_at_seconds
        );
    }

    #[test]
    fn jump_after_bars_uses_warp_source_bpm_inside_warp_region() {
        let mut song = demo_song();
        song.bpm = 100.0;
        song.duration_seconds = 60.0;
        song.regions[0].end_seconds = 60.0;
        song.regions[0].warp_enabled = true;
        song.regions[0].warp_source_bpm = Some(91.0);

        let mut engine = AudioEngine::new();
        engine.load_song(song.clone()).expect("song should load");
        engine.seek(0.0).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::AfterBars(2),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        let expected_source_seconds = 8.0 * 60.0 / 91.0;
        assert!((scheduled.execute_at_seconds - expected_source_seconds).abs() < 0.0001);

        let view_execute_seconds = warp_timeline_seconds_at(&song, scheduled.execute_at_seconds);
        assert!((view_execute_seconds - 4.8).abs() < 0.0001);
    }

    #[test]
    fn toggle_vamp_section_uses_current_marker_and_next_marker() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");

        let active_vamp = engine
            .toggle_vamp(VampMode::Section)
            .expect("vamp should activate")
            .expect("vamp should exist");

        assert_eq!(
            active_vamp,
            ActiveVamp {
                start_seconds: 0.0,
                end_seconds: 8.0,
            }
        );
        assert_eq!(engine.active_vamp(), Some(&active_vamp));
    }

    #[test]
    fn toggle_vamp_bars_starts_from_current_bar_and_crosses_tempo_markers() {
        let mut engine = AudioEngine::new();
        engine
            .load_song(multi_region_song())
            .expect("song should load");
        engine.seek(7.0).expect("seek should work");

        let active_vamp = engine
            .toggle_vamp(VampMode::Bars(2))
            .expect("vamp should activate")
            .expect("vamp should exist");

        assert!((active_vamp.start_seconds - 6.0).abs() < 0.0001);
        assert!((active_vamp.end_seconds - 10.0).abs() < 0.0001);
    }

    /// The reported scenario: two adjacent section markers, vamp pressed from
    /// well inside the first one. Both loop bounds must land exactly on marker
    /// boundaries — the same grid `jump_execute_at`/`NextMarker` uses — so the
    /// wrap is as musical as the equivalent marker jump.
    #[test]
    fn toggle_vamp_section_snaps_both_bounds_to_marker_boundaries() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        // Deliberately mid-section, not on the marker.
        engine.seek(5.3).expect("seek should work");

        let active_vamp = engine
            .toggle_vamp(VampMode::Section)
            .expect("vamp should activate")
            .expect("vamp should exist");

        // Intro starts at 0.0, Break (the next marker) at 8.0.
        assert!((active_vamp.start_seconds - 0.0).abs() < 1e-9);
        assert!((active_vamp.end_seconds - 8.0).abs() < 1e-9);
    }

    /// Bars mode must sit on the bar grid, not on the arbitrary press position:
    /// pressing anywhere inside a bar yields the same loop as pressing on its
    /// downbeat.
    #[test]
    fn toggle_vamp_bars_is_independent_of_where_in_the_bar_it_was_pressed() {
        let bounds_after_seek = |position: f64| {
            let mut engine = AudioEngine::new();
            engine
                .load_song(multi_region_song())
                .expect("song should load");
            engine.seek(position).expect("seek should work");
            let active_vamp = engine
                .toggle_vamp(VampMode::Bars(2))
                .expect("vamp should activate")
                .expect("vamp should exist");
            (active_vamp.start_seconds, active_vamp.end_seconds)
        };

        // 6.0 is a downbeat; 7.0 and 7.9 are inside the same bar.
        let on_downbeat = bounds_after_seek(6.0);
        for mid_bar in [7.0, 7.9] {
            let bounds = bounds_after_seek(mid_bar);
            assert!((bounds.0 - on_downbeat.0).abs() < 1e-9);
            assert!((bounds.1 - on_downbeat.1).abs() < 1e-9);
        }
    }

    #[test]
    fn toggle_vamp_again_disables_the_active_vamp() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");

        assert!(engine
            .toggle_vamp(VampMode::Section)
            .expect("vamp should toggle on")
            .is_some());

        let active_vamp = engine
            .toggle_vamp(VampMode::Section)
            .expect("vamp should toggle off");

        assert!(active_vamp.is_none());
        assert!(engine.active_vamp().is_none());
    }

    #[test]
    fn toggle_vamp_clears_pending_section_jump() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::AfterBars(1),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");
        assert!(engine.pending_marker_jump().is_some());

        engine
            .toggle_vamp(VampMode::Bars(2))
            .expect("vamp should activate");

        assert!(engine.pending_marker_jump().is_none());
        assert!(engine.active_vamp().is_some());
    }

    #[test]
    fn advance_transport_wraps_inside_the_active_vamp_to_vamp_start() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.5).expect("seek should work");
        engine
            .toggle_vamp(VampMode::Section)
            .expect("vamp should activate");

        let (position, jump_executed) = engine
            .advance_transport(2.0)
            .expect("transport should wrap inside vamp");

        assert!((position - 0.0).abs() < 0.0001);
        assert!(!jump_executed);
    }

    #[test]
    fn jump_after_bars_continues_past_song_end_when_target_bar_exceeds_audio_duration() {
        let mut engine = AudioEngine::new();
        engine
            .load_song(multi_region_song())
            .expect("song should load");
        engine.seek(16.0).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_intro",
                JumpTrigger::AfterBars(4),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert!((scheduled.execute_at_seconds - 30.0).abs() < 0.0001);

        let (position, jump_executed) = engine
            .advance_transport(14.0)
            .expect("transport should advance");

        assert!((position - 0.0).abs() < 0.0001);
        assert!(jump_executed);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn jump_after_bars_uses_tempo_markers_beyond_song_duration() {
        let mut song = demo_song();
        song.bpm = 120.0;
        song.duration_seconds = 8.0;
        song.tempo_markers = vec![libretracks_core::TempoMarker {
            id: "tempo_far".into(),
            start_seconds: 12.0,
            bpm: 60.0,
            ramp: false,
            source_bpm: None,
        }];
        song.section_markers = vec![Marker { owner_region_id: None,
            id: "section_target".into(),
            name: "Target".into(),
            start_seconds: 20.0,
            digit: None,
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        }];

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");
        engine.seek(13.0).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_target",
                JumpTrigger::AfterBars(1),
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert!((scheduled.execute_at_seconds - 16.0).abs() < 0.0001);
    }

    #[test]
    fn region_end_jump_uses_the_current_region_end() {
        let mut engine = AudioEngine::new();
        engine
            .load_song(multi_region_song())
            .expect("song should load");
        engine.seek(7.0).expect("seek should work");

        let scheduled = engine
            .schedule_region_jump(
                "region_outro",
                JumpTrigger::RegionEnd,
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert!((scheduled.execute_at_seconds - 8.0).abs() < 0.0001);
        assert_eq!(scheduled.target_marker_id, "region_outro");
        assert_eq!(scheduled.target_marker_name, "Outro");
        assert_eq!(scheduled.target_digit, None);
    }

    #[test]
    fn immediate_region_jump_moves_transport_now() {
        let mut engine = AudioEngine::new();
        engine
            .load_song(multi_region_song())
            .expect("song should load");
        engine.seek(1.0).expect("seek should work");

        let scheduled = engine
            .schedule_region_jump(
                "region_bridge",
                JumpTrigger::Immediate,
                TransitionType::Instant,
            )
            .expect("jump should schedule");

        assert!(scheduled.is_none());
        assert_eq!(engine.position_seconds(), 8.0);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn scheduled_jump_can_be_cancelled() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::NextMarker,
                TransitionType::Instant,
            )
            .expect("jump should schedule");
        engine.cancel_section_jump();

        let (position, jump_executed) = engine
            .advance_transport(3.0)
            .expect("transport should advance");

        assert!((position - 9.0).abs() < 0.0001);
        assert!(!jump_executed);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn seek_to_pending_jump_target_clears_pending_jump() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::NextMarker,
                TransitionType::Instant,
            )
            .expect("jump should schedule");
        assert!(engine.pending_marker_jump().is_some());

        engine.seek(12.0).expect("seek to target should work");

        assert_eq!(engine.position_seconds(), 12.0);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn seek_before_pending_jump_target_keeps_pending_jump() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::AfterBars(2),
                TransitionType::Instant,
            )
            .expect("jump should schedule");
        assert!(engine.pending_marker_jump().is_some());

        engine.seek(8.0).expect("seek before target should work");

        assert_eq!(engine.position_seconds(), 8.0);
        assert!(engine.pending_marker_jump().is_some());
    }

    #[test]
    fn next_marker_jump_can_target_a_marker_behind_the_playhead() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");
        engine.play().expect("play should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_intro",
                JumpTrigger::NextMarker,
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        assert_eq!(scheduled.execute_at_seconds, 8.0);
        assert_eq!(scheduled.target_marker_id, "section_intro");

        let (intermediate_position, jump_executed) = engine
            .advance_transport(1.0)
            .expect("transport should advance before execution");

        assert!((intermediate_position - 7.0).abs() < 0.0001);
        assert!(!jump_executed);
        assert!(engine.pending_marker_jump().is_some());

        let (position, jump_executed) = engine
            .advance_transport(2.0)
            .expect("transport should advance");

        assert!((position - 1.0).abs() < 0.0001);
        assert!(jump_executed);
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn pending_instant_jump_can_be_completed_by_native_scheduler_signal() {
        let mut engine = AudioEngine::new();
        engine
            .load_song(multi_region_song())
            .expect("song should load");
        engine.seek(7.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_region_jump(
                "region_outro",
                JumpTrigger::RegionEnd,
                TransitionType::Instant,
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        let target_position = engine
            .complete_pending_instant_jump()
            .expect("native scheduler signal should complete jump");

        assert_eq!(target_position, Some(14.0));
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn fade_out_jump_elapsed_time_accumulates_across_short_ticks() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::NextMarker,
                TransitionType::FadeOut {
                    duration_seconds: 1.0,
                },
            )
            .expect("jump should schedule");

        engine
            .advance_transport(0.5)
            .expect("transport should advance before fade point");
        assert_eq!(engine.take_pending_fade_out_request(), None);

        engine
            .advance_transport(0.5)
            .expect("transport should reach fade point before jump mark");
        assert_eq!(engine.take_pending_fade_out_request(), Some(1.0));

        engine
            .advance_transport(0.4)
            .expect("transport should advance during fade");
        engine
            .advance_transport(0.4)
            .expect("transport should keep accumulating fade time");
        assert!(engine
            .pending_fade_elapsed_seconds()
            .is_some_and(|elapsed| (elapsed - 0.8).abs() < 0.0001));
        assert!(engine
            .complete_pending_fade_jump()
            .expect("fade should not complete early")
            .is_none());

        engine
            .advance_transport(0.2)
            .expect("transport should finish fade duration");
        assert!(engine
            .pending_fade_elapsed_seconds()
            .is_some_and(|elapsed| (elapsed - 1.0).abs() < 0.0001));

        let target_position = engine
            .complete_pending_fade_jump()
            .expect("fade jump should complete");
        assert_eq!(target_position, Some(12.0));
        assert!(engine.pending_marker_jump().is_none());
    }

    #[test]
    fn native_signal_completes_fade_out_jump_at_scheduled_mark() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(6.0).expect("seek should work");
        engine.play().expect("play should work");

        engine
            .schedule_marker_jump(
                "section_outro",
                JumpTrigger::NextMarker,
                TransitionType::FadeOut {
                    duration_seconds: 1.0,
                },
            )
            .expect("jump should schedule")
            .expect("jump should remain pending");

        engine
            .advance_transport(1.0)
            .expect("transport should reach fade start");
        assert_eq!(engine.take_pending_fade_out_request(), Some(1.0));

        let target_position = engine
            .complete_pending_native_jump()
            .expect("native scheduler signal should complete fade jump");

        assert_eq!(target_position, Some(12.0));
        assert!(engine.pending_marker_jump().is_none());
        assert!(engine.pending_fade_duration_seconds().is_none());
    }

    #[test]
    fn next_marker_jump_is_ignored_when_there_are_no_markers_ahead() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(13.0).expect("seek should work");

        let scheduled = engine
            .schedule_marker_jump(
                "section_intro",
                JumpTrigger::NextMarker,
                TransitionType::Instant,
            )
            .expect("jump should resolve safely");

        assert!(scheduled.is_none());
        assert!(engine.pending_marker_jump().is_none());
        assert_eq!(engine.position_seconds(), 13.0);
    }

    #[test]
    fn exposes_current_marker_for_future_timeline_navigation() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");
        engine.seek(13.0).expect("seek should work");

        let marker = engine
            .current_marker()
            .expect("marker should resolve")
            .expect("marker should exist");

        assert_eq!(marker.id, "section_outro");
    }

    #[test]
    fn track_mute_applies_zero_gain() {
        let mut song = demo_song();
        song.tracks[0].muted = true;

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");

        assert_eq!(engine.effective_track_gain("track_click").unwrap(), 0.0);
    }

    #[test]
    fn muted_folder_mutes_its_tracks() {
        let mut song = demo_song();
        song.tracks[0].muted = true;

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");

        assert_eq!(engine.effective_track_gain("track_click").unwrap(), 0.0);
    }

    #[test]
    fn final_gain_inherits_folder_gain() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");

        let gain = engine.effective_track_gain("track_drums").unwrap();

        assert!((gain - 0.35).abs() < 0.0001);
    }

    #[test]
    fn soloed_track_mutes_other_tracks() {
        let mut song = demo_song();
        song.tracks[1].solo = true;

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");

        assert!((engine.effective_track_gain("track_click").unwrap() - 0.4).abs() < 0.0001);
        assert_eq!(engine.effective_track_gain("track_drums").unwrap(), 0.0);
    }

    #[test]
    fn soloed_folder_keeps_child_track_audible() {
        let mut song = demo_song();
        song.tracks[2].solo = true;

        let mut engine = AudioEngine::new();
        engine.load_song(song).expect("song should load");

        assert_eq!(engine.effective_track_gain("track_click").unwrap(), 0.0);
        assert!((engine.effective_track_gain("track_drums").unwrap() - 0.35).abs() < 0.0001);
    }

    #[test]
    fn clips_outside_current_range_are_not_active() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");

        let clips = engine
            .active_clips_at(7.0)
            .expect("active clips should resolve");

        assert!(clips.is_empty());
    }

    #[test]
    fn displaced_clips_enter_at_the_expected_time() {
        let mut engine = AudioEngine::new();
        engine.load_song(demo_song()).expect("song should load");

        let clips = engine
            .active_clips_at(11.0)
            .expect("active clips should resolve");

        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].clip_id, "clip_drums");
        assert!((clips[0].timeline_offset_seconds - 1.0).abs() < 0.0001);
    }
}
