//! Arrangement editing on `DesktopSession`: clip operations (move/delete/
//! duplicate/split, live drags, batch moves, reassign to track) and track CRUD
//! (create/move/update/delete tracks and folders, mix commits). Everything here
//! mutates the loaded `Song` structure and persists it.

use std::collections::HashSet;

use libretracks_core::{source_seconds_at_view, ChannelMode, Song, Track, TrackKind};

use crate::audio::engine::AudioController;
use crate::infra::error::DesktopError;
use crate::models::TransportSnapshot;

use super::make_room::make_room_for_audio;
use super::song_templates::{
    organise_stem_drop, StemPlacement, TemplateDropSummary, TrackIdAllocator,
};
use super::track_colors::{
    auto_color_for_new_track, color_group_for_name, group_rank, sort_track_run_by_group,
    sort_tracks_by_group,
};
use super::{
    append_clip_to_song, apply_clip_moves_with_region_reshape, delete_track_and_repair_hierarchy,
    ensure_region_covers_clip, file_stem_for_auto_track, insert_track,
    normalize_timeline_start_seconds, normalize_ui_color, prune_auto_created_empty_tracks,
    prune_empty_regions, refresh_song_duration, reparent_track, split_clip_at_source,
    timestamp_suffix, ui_locale, unique_track_id,
    validate_clip_window, AudioChangeImpact, ClipMoveRequest, CreateAudioTrackWithClipRequest,
    UpdatePhase,
    CreateClipRequest, CreateClipWithAutoTrackRequest, DesktopSession,
};

/// Widest deviation from the global track height a single row may carry, in
/// pixels. Only a sanity bound on what the frontend sends: the real clamp is
/// the effective row height, which only the view knows.
const TRACK_HEIGHT_OFFSET_LIMIT: i32 = 400;

/// Lee el ajuste "colorear las pistas nuevas automáticamente".
///
/// Si el almacén de ajustes no está disponible (arranque muy temprano) cae al
/// valor por defecto, que es el mismo que el del propio ajuste: colorear. Un
/// fallo de lectura no debe cambiar en silencio el aspecto de lo que se crea.
pub(super) fn auto_color_enabled(audio: &AudioController) -> bool {
    audio
        .current_settings()
        .map(|settings| settings.auto_color_new_tracks)
        .unwrap_or(true)
}

impl DesktopSession {
    pub fn move_clip(
        &mut self,
        clip_id: &str,
        timeline_start_seconds: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        // View-time → source-time conversion, see create_section_marker.
        let timeline_start_seconds = source_seconds_at_view(&song, timeline_start_seconds);
        let new_start = normalize_timeline_start_seconds(timeline_start_seconds);
        let clip_duration = song
            .clips
            .iter()
            .find(|clip| clip.id == clip_id)
            .map(|clip| clip.duration_seconds)
            .ok_or_else(|| DesktopError::ClipNotFound(clip_id.to_string()))?;

        // Reshape the regions first (auto-create or auto-extend) so the
        // move never produces a transient state where the clip lives
        // outside every region.
        ensure_region_covers_clip(
            &mut song,
            new_start,
            new_start + clip_duration,
            ui_locale(audio).as_deref(),
        )?;

        let clip = song
            .clips
            .iter_mut()
            .find(|clip| clip.id == clip_id)
            .ok_or_else(|| DesktopError::ClipNotFound(clip_id.to_string()))?;
        clip.timeline_start_seconds = new_start;
        prune_empty_regions(&mut song);
        prune_auto_created_empty_tracks(&mut song);
        refresh_song_duration(&mut song);

        self.persist_song_update(song, audio, AudioChangeImpact::TimelineWindow, true)?;

        Ok(self.snapshot())
    }

    pub fn move_clip_live(
        &mut self,
        clip_id: &str,
        timeline_start_seconds: f64,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        self.sync_position(audio)?;
        self.capture_live_history_anchor();

        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        // View-time → source-time conversion, see create_section_marker.
        let timeline_start_seconds = source_seconds_at_view(&song, timeline_start_seconds);
        let new_start = normalize_timeline_start_seconds(timeline_start_seconds);
        let clip_duration = song
            .clips
            .iter()
            .find(|clip| clip.id == clip_id)
            .map(|clip| clip.duration_seconds)
            .ok_or_else(|| DesktopError::ClipNotFound(clip_id.to_string()))?;

        ensure_region_covers_clip(
            &mut song,
            new_start,
            new_start + clip_duration,
            ui_locale(audio).as_deref(),
        )?;

        let clip = song
            .clips
            .iter_mut()
            .find(|clip| clip.id == clip_id)
            .ok_or_else(|| DesktopError::ClipNotFound(clip_id.to_string()))?;
        clip.timeline_start_seconds = new_start;
        prune_empty_regions(&mut song);
        prune_auto_created_empty_tracks(&mut song);
        refresh_song_duration(&mut song);

        self.persist_song_update_internal(
            song,
            audio,
            AudioChangeImpact::TimelineWindow,
            false,
            false,
            // A clip drag in progress: more ticks are coming for this gesture.
            UpdatePhase::Preview,
        )?;

        Ok(())
    }

    pub fn move_clips_batch(
        &mut self,
        moves: &[ClipMoveRequest],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if moves.is_empty() {
            return Ok(self.snapshot());
        }

        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        apply_clip_moves_with_region_reshape(&mut song, moves, ui_locale(audio).as_deref())?;
        prune_empty_regions(&mut song);
        prune_auto_created_empty_tracks(&mut song);
        refresh_song_duration(&mut song);
        self.persist_song_update(song, audio, AudioChangeImpact::TimelineWindow, true)?;

        Ok(self.snapshot())
    }

    pub fn move_clips_live_batch(
        &mut self,
        moves: &[ClipMoveRequest],
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        if moves.is_empty() {
            return Ok(());
        }

        self.sync_position(audio)?;
        self.capture_live_history_anchor();

        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        apply_clip_moves_with_region_reshape(&mut song, moves, ui_locale(audio).as_deref())?;
        prune_empty_regions(&mut song);
        prune_auto_created_empty_tracks(&mut song);
        refresh_song_duration(&mut song);

        self.persist_song_update_internal(
            song,
            audio,
            AudioChangeImpact::TimelineWindow,
            false,
            false,
            // A clip drag in progress: more ticks are coming for this gesture.
            UpdatePhase::Preview,
        )?;

        Ok(())
    }

    pub fn delete_clip(
        &mut self,
        clip_id: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.delete_clips(&[clip_id.to_string()], audio)
    }

    /// Batched deletion. Removes every id in `clip_ids` in a single
    /// persist_song_update, so a multi-clip delete is one engine reload
    /// + one history entry instead of N. Missing ids are tolerated
    /// silently (could have been pruned by a previous cascade) — the
    /// only hard error is the whole batch missing.
    pub fn delete_clips(
        &mut self,
        clip_ids: &[String],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if clip_ids.is_empty() {
            return Err(DesktopError::ClipNotFound(String::new()));
        }
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let id_set: HashSet<&str> = clip_ids.iter().map(String::as_str).collect();
        let before_count = song.clips.len();
        song.clips.retain(|clip| !id_set.contains(clip.id.as_str()));
        if song.clips.len() == before_count {
            // None of the ids matched. Surface the first one so the
            // error message is concrete.
            return Err(DesktopError::ClipNotFound(
                clip_ids.first().cloned().unwrap_or_default(),
            ));
        }

        // Per the song-model plan (step 4.5), a region that loses its
        // last clip is auto-deleted. The whole operation rides on a
        // single persist_song_update so undo restores the clips AND the
        // region together.
        prune_empty_regions(&mut song);
        prune_auto_created_empty_tracks(&mut song);

        refresh_song_duration(&mut song);
        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;

        Ok(self.snapshot())
    }

    /// Reassign a clip to a different track without changing its position
    /// on the timeline. Backs the compact view's right-click "Mover a
    /// track…" submenu. If the clip's original track was auto-created and
    /// loses its only clip in the process, the track is removed from the
    /// project so the mixer doesn't accumulate one-shot tracks.
    pub fn move_clip_to_track(
        &mut self,
        clip_id: &str,
        target_track_id: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        let target_kind = song
            .tracks
            .iter()
            .find(|track| track.id == target_track_id)
            .map(|track| track.kind)
            .ok_or_else(|| DesktopError::TrackNotFound(target_track_id.to_string()))?;
        if target_kind == libretracks_core::TrackKind::Folder {
            return Err(DesktopError::AudioCommand(
                "no se puede mover un clip a un folder".into(),
            ));
        }

        let clip = song
            .clips
            .iter_mut()
            .find(|clip| clip.id == clip_id)
            .ok_or_else(|| DesktopError::ClipNotFound(clip_id.to_string()))?;
        if clip.track_id == target_track_id {
            return Ok(self.snapshot());
        }
        clip.track_id = target_track_id.to_string();

        prune_auto_created_empty_tracks(&mut song);
        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;

        Ok(self.snapshot())
    }

    pub fn update_clip_window(
        &mut self,
        clip_id: &str,
        timeline_start_seconds: f64,
        source_start_seconds: f64,
        duration_seconds: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let clip = song
            .clips
            .iter_mut()
            .find(|clip| clip.id == clip_id)
            .ok_or_else(|| DesktopError::ClipNotFound(clip_id.to_string()))?;

        validate_clip_window(
            &song_dir,
            &clip.file_path,
            timeline_start_seconds,
            source_start_seconds,
            duration_seconds,
        )?;

        clip.timeline_start_seconds = normalize_timeline_start_seconds(timeline_start_seconds);
        clip.source_start_seconds = source_start_seconds.max(0.0);
        clip.duration_seconds = duration_seconds;
        super::timeline_math::clamp_clip_fades(clip);
        refresh_song_duration(&mut song);

        self.persist_song_update(song, audio, AudioChangeImpact::TimelineWindow, true)?;

        Ok(self.snapshot())
    }

    pub fn duplicate_clip(
        &mut self,
        clip_id: &str,
        timeline_start_seconds: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.duplicate_clips(&[(clip_id.to_string(), timeline_start_seconds)], audio)
    }

    pub fn duplicate_clips(
        &mut self,
        placements: &[(String, f64)],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let placements = placements
            .iter()
            .map(|(clip_id, seconds)| (clip_id.clone(), *seconds, None))
            .collect::<Vec<_>>();
        self.duplicate_clips_to_tracks(&placements, audio)
    }

    /// [`Self::duplicate_clips`] where each copy may go to another track
    /// (Alt/Option+drag onto another lane). The destination must exist and not
    /// be a folder, the same rule as moving a clip there.
    pub fn duplicate_clips_to_tracks(
        &mut self,
        placements: &[(String, f64, Option<String>)],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if placements.is_empty() {
            return Ok(self.snapshot());
        }

        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        let source_clips = placements
            .iter()
            .map(|(clip_id, timeline_start_seconds, target_track_id)| {
                let source_clip = song
                    .clips
                    .iter()
                    .find(|clip| clip.id == *clip_id)
                    .cloned()
                    .ok_or_else(|| DesktopError::ClipNotFound(clip_id.clone()))?;
                if let Some(target_track_id) = target_track_id {
                    let target_kind = song
                        .tracks
                        .iter()
                        .find(|track| &track.id == target_track_id)
                        .map(|track| track.kind)
                        .ok_or_else(|| DesktopError::TrackNotFound(target_track_id.clone()))?;
                    if target_kind == TrackKind::Folder {
                        return Err(DesktopError::AudioCommand(
                            "no se puede copiar un clip a un folder".into(),
                        ));
                    }
                }
                Ok((source_clip, *timeline_start_seconds, target_track_id.clone()))
            })
            .collect::<Result<Vec<_>, DesktopError>>()?;

        let timestamp = timestamp_suffix();
        for (index, (source_clip, timeline_start_seconds, target_track_id)) in
            source_clips.into_iter().enumerate()
        {
            let mut duplicated_clip = source_clip;
            duplicated_clip.id = format!("clip_{timestamp}_{index}");
            if let Some(target_track_id) = target_track_id {
                duplicated_clip.track_id = target_track_id;
            }
            // View → source first (warp-aware mapping), then normalize so the
            // duplicated clip never lands at a negative timeline position.
            // Mirrors the pattern used by paste_clips and create_section_marker.
            duplicated_clip.timeline_start_seconds = normalize_timeline_start_seconds(
                source_seconds_at_view(&song, timeline_start_seconds),
            );
            song.clips.push(duplicated_clip);
        }
        refresh_song_duration(&mut song);

        self.persist_song_update(song, audio, AudioChangeImpact::TimelineWindow, true)?;

        Ok(self.snapshot())
    }

    pub fn create_track(
        &mut self,
        name: &str,
        kind: TrackKind,
        insert_after_track_id: Option<&str>,
        parent_track_id: Option<&str>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            return Err(DesktopError::AudioCommand(
                "track name must not be empty".into(),
            ));
        }

        let track = new_track(&song, trimmed_name, kind, parent_track_id, audio);

        insert_track(
            &mut song.tracks,
            track,
            insert_after_track_id,
            parent_track_id,
        )?;
        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;

        Ok(self.snapshot())
    }

    /// Qué canales de su fuente saca una pista: estéreo, mono (suma), solo
    /// izquierdo o solo derecho (ver [`ChannelMode`]).
    ///
    /// `StructureRebuild` y no `MixerOnly` a propósito: el motor lee
    /// `channel_mode` de su `Track`, y lo que lo actualiza es el camino de
    /// sesión (`UpsertSongTracks` / carga). No hay comando en tiempo real para
    /// esto porque no es un mando que se arrastre: es un interruptor que se
    /// pulsa una vez. Mandar el modo que ya tiene no crea paso de deshacer.
    pub fn update_track_channel_mode(
        &mut self,
        track_id: &str,
        channel_mode: ChannelMode,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let track = song
            .tracks
            .iter_mut()
            .find(|track| track.id == track_id)
            .ok_or_else(|| DesktopError::TrackNotFound(track_id.to_string()))?;

        if track.channel_mode == channel_mode {
            return Ok(self.snapshot());
        }
        track.channel_mode = channel_mode;

        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;
        Ok(self.snapshot())
    }

    /// Marca la pista como guía de la secuencia (`Some(true)`), la descarta
    /// (`Some(false)`) o la deja a lo que diga su nombre (`None`). Ver
    /// `libretracks_core::guide_track`.
    ///
    /// `StructureRebuild` por lo mismo que el modo de canal: el motor lee el
    /// rol de la pista por el camino de sesión. Repetir lo que ya tiene no crea
    /// paso de deshacer.
    pub fn update_track_guide(
        &mut self,
        track_id: &str,
        guide: Option<bool>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let track = song
            .tracks
            .iter_mut()
            .find(|track| track.id == track_id)
            .ok_or_else(|| DesktopError::TrackNotFound(track_id.to_string()))?;

        if track.guide == guide {
            return Ok(self.snapshot());
        }
        track.guide = guide;

        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;
        Ok(self.snapshot())
    }

    /// El conmutador «Mono» de antes del modo de canal: `true` = Mono,
    /// `false` = Stereo. Se mantiene para invitados del remote / app↔app de
    /// versiones anteriores.
    pub fn update_track_mono_downmix(
        &mut self,
        track_id: &str,
        mono_downmix: bool,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let channel_mode = if mono_downmix {
            ChannelMode::Mono
        } else {
            ChannelMode::Stereo
        };
        self.update_track_channel_mode(track_id, channel_mode, audio)
    }

    pub fn create_clip(
        &mut self,
        track_id: &str,
        file_path: &str,
        timeline_start_seconds: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.create_clips_batch(
            &[CreateClipRequest {
                track_id: track_id.to_string(),
                file_path: file_path.to_string(),
                timeline_start_seconds,
            }],
            audio,
        )
    }

    pub fn create_clips_batch(
        &mut self,
        requests: &[CreateClipRequest],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if requests.is_empty() {
            return Ok(self.snapshot());
        }

        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        // Each request carries `timeline_start_seconds` in view-time (the
        // user dragged the clip to a visible point on the timeline). Convert
        // to source-time before append so warp/varispeed regions don't shift
        // the clip away from where the user dropped it.
        let mapped_requests: Vec<CreateClipRequest> = requests
            .iter()
            .map(|req| CreateClipRequest {
                track_id: req.track_id.clone(),
                file_path: req.file_path.clone(),
                timeline_start_seconds: source_seconds_at_view(&song, req.timeline_start_seconds),
            })
            .collect();
        let locale = ui_locale(audio);
        let drops: Vec<(&str, f64)> = mapped_requests
            .iter()
            .map(|request| (request.file_path.as_str(), request.timeline_start_seconds))
            .collect();
        make_room_for_audio(&mut song, &song_dir, &drops)?;
        for request in &mapped_requests {
            append_clip_to_song(&mut song, &song_dir, request, locale.as_deref())?;
        }
        refresh_song_duration(&mut song);

        self.persist_added_audio(song, audio)?;

        Ok(self.snapshot())
    }

    /// Drop a list of audio files onto a song column in the compact view.
    /// Each file gets its own auto-created audio track (named after the
    /// file stem), and a clip pointing at that track. All clips land at
    /// the same `timeline_start_seconds` — the start of the target song —
    /// per the user's request "drop N files into a column → N rows".
    pub fn create_clips_with_auto_tracks(
        &mut self,
        requests: &[CreateClipWithAutoTrackRequest],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if requests.is_empty() {
            return Ok(self.snapshot());
        }

        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        let locale = ui_locale(audio);
        let auto_color = auto_color_enabled(audio);
        let drops: Vec<(&str, f64)> = requests
            .iter()
            .map(|request| {
                (
                    request.file_path.as_str(),
                    source_seconds_at_view(&song, request.timeline_start_seconds),
                )
            })
            .collect();
        make_room_for_audio(&mut song, &song_dir, &drops)?;
        if let Some(placements) = organise_stem_drop(&mut song, &song_dir, &drops, true, audio)? {
            let names: Vec<String> = requests
                .iter()
                .map(|request| file_stem_for_auto_track(&request.file_path))
                .collect();
            return self.place_organised_drop(song, &song_dir, &drops, &names, placements, true, audio);
        }
        let first_new_track = song.tracks.len();
        for (offset, request) in requests.iter().enumerate() {
            let source_start_seconds =
                source_seconds_at_view(&song, request.timeline_start_seconds);
            let track_name = file_stem_for_auto_track(&request.file_path);
            let track_id = format!(
                "track_{}_{}",
                timestamp_suffix(),
                song.tracks.len() + offset,
            );
            // El color se pide dentro del bucle a propósito: `song.tracks` ya
            // lleva las pistas de las vueltas anteriores, así que un lote de
            // diez sale con diez colores, no diez veces el mismo.
            let color = auto_color_for_new_track(&song.tracks, TrackKind::Audio, &track_name, auto_color);
            song.tracks.push(libretracks_core::Track {
                eq: None,
                id: track_id.clone(),
                name: track_name,
                kind: libretracks_core::TrackKind::Audio,
                parent_track_id: None,
                volume: 1.0,
                pan: 0.0,
                muted: false,
                solo: false,
                transpose_enabled: true,
                audio_to: "master".to_string(),
                channel_mode: Default::default(),
                color,
                auto_created: true,
                midi_port: None,
                midi_channel: 1,
                midi_enabled: true,
                collapsed: false,
                height_offset: None,
                match_aliases: Vec::new(),
                guide: None,
                song_region_id: None,
            });
            append_clip_to_song(
                &mut song,
                &song_dir,
                &CreateClipRequest {
                    track_id,
                    file_path: request.file_path.clone(),
                    timeline_start_seconds: source_start_seconds,
                },
                locale.as_deref(),
            )?;
        }

        // El lote entra ordenado por grupo: guía con click, guitarras juntas…
        sort_track_run_by_group(&mut song.tracks[first_new_track..]);
        refresh_song_duration(&mut song);
        self.persist_added_audio(song, audio)?;

        Ok(self.snapshot())
    }

    /// Drop a list of library assets onto the timeline: each becomes a
    /// persistent audio track (named `track_name`) holding one clip. The whole
    /// batch is a single song update so the cost is one rebuild regardless of
    /// how many assets are dropped or how much the song already holds.
    pub fn create_audio_tracks_with_clips(
        &mut self,
        requests: &[CreateAudioTrackWithClipRequest],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if requests.is_empty() {
            return Ok(self.snapshot());
        }

        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        let locale = ui_locale(audio);
        let auto_color = auto_color_enabled(audio);
        if requests
            .iter()
            .any(|request| request.track_name.trim().is_empty())
        {
            return Err(DesktopError::AudioCommand(
                "track name must not be empty".into(),
            ));
        }
        let drops: Vec<(&str, f64)> = requests
            .iter()
            .map(|request| {
                (
                    request.file_path.as_str(),
                    source_seconds_at_view(&song, request.timeline_start_seconds),
                )
            })
            .collect();
        make_room_for_audio(&mut song, &song_dir, &drops)?;
        if let Some(placements) = organise_stem_drop(&mut song, &song_dir, &drops, false, audio)? {
            let names: Vec<String> = requests
                .iter()
                .map(|request| request.track_name.trim().to_string())
                .collect();
            return self.place_organised_drop(song, &song_dir, &drops, &names, placements, false, audio);
        }
        let first_new_track = song.tracks.len();
        for (offset, request) in requests.iter().enumerate() {
            let trimmed_name = request.track_name.trim();
            // view-time -> source-time, same conversion create_clips_batch does
            // so warp/varispeed regions don't shift the clip from the drop point.
            let source_start_seconds =
                source_seconds_at_view(&song, request.timeline_start_seconds);
            let track_id = format!(
                "track_{}_{}",
                timestamp_suffix(),
                song.tracks.len() + offset
            );
            // Dentro del bucle, igual que arriba: soltar un multitrack entero
            // en la línea de tiempo tiene que dar una pista de cada color.
            let color = auto_color_for_new_track(&song.tracks, TrackKind::Audio, trimmed_name, auto_color);
            song.tracks.push(Track {
                eq: None,
                id: track_id.clone(),
                name: trimmed_name.to_string(),
                kind: TrackKind::Audio,
                parent_track_id: None,
                volume: 1.0,
                pan: 0.0,
                muted: false,
                solo: false,
                transpose_enabled: true,
                audio_to: "master".to_string(),
                channel_mode: Default::default(),
                color,
                auto_created: false,
                midi_port: None,
                midi_channel: 1,
                midi_enabled: true,
                collapsed: false,
                height_offset: None,
                match_aliases: Vec::new(),
                guide: None,
                song_region_id: None,
            });
            append_clip_to_song(
                &mut song,
                &song_dir,
                &CreateClipRequest {
                    track_id,
                    file_path: request.file_path.clone(),
                    timeline_start_seconds: source_start_seconds,
                },
                locale.as_deref(),
            )?;
        }

        // El lote entra ordenado por grupo: guía con click, guitarras juntas…
        sort_track_run_by_group(&mut song.tracks[first_new_track..]);
        refresh_song_duration(&mut song);
        self.persist_added_audio(song, audio)?;

        Ok(self.snapshot())
    }

    /// Las canciones empujadas para hacer sitio (`make_room`) se llevan sus cues.
    fn persist_added_audio(
        &mut self,
        song: Song,
        audio: &AudioController,
    ) -> Result<(), DesktopError> {
        self.persist_song_update_carrying_cues(
            song,
            audio,
            AudioChangeImpact::StructureRebuild,
            true,
            UpdatePhase::Commit,
        )
    }

    /// Coloca los clips de un drop que la plantilla ya organizó (ver
    /// `song_templates::organise_stem_drop`). Los stems sin sitio en la
    /// plantilla crean su pista como siempre (`names[i]`, `auto_created`), pero
    /// dentro de la carpeta de la canción y marcada con ella si el modo es por
    /// canción. Todo en una sola actualización: un solo paso de deshacer.
    #[allow(clippy::too_many_arguments)]
    fn place_organised_drop(
        &mut self,
        mut song: Song,
        song_dir: &std::path::Path,
        drops: &[(&str, f64)],
        names: &[String],
        placements: Vec<StemPlacement>,
        auto_created: bool,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let locale = ui_locale(audio);
        let auto_color = auto_color_enabled(audio);
        let mut ids = TrackIdAllocator::new(&song);
        // Por grupo, no en el orden de los ficheros: las pistas nuevas de cada
        // carpeta (o de la raíz) quedan con la guía junto al click, las
        // guitarras juntas… El orden estable respeta el de llegada dentro de
        // cada grupo.
        let mut order: Vec<usize> = (0..placements.len()).collect();
        order.sort_by_cached_key(|&index| group_rank(&names[index]));
        for index in order {
            let placement = &placements[index];
            let track_id = match placement {
                StemPlacement::Matched { track_id } => track_id.clone(),
                StemPlacement::Unmatched {
                    parent_track_id,
                    song_region_id,
                } => {
                    let color =
                        auto_color_for_new_track(&song.tracks, TrackKind::Audio, &names[index], auto_color);
                    let track = Track {
                        eq: None,
                        id: ids.allocate(),
                        name: names[index].clone(),
                        kind: TrackKind::Audio,
                        parent_track_id: parent_track_id.clone(),
                        volume: 1.0,
                        pan: 0.0,
                        muted: false,
                        solo: false,
                        transpose_enabled: true,
                        audio_to: if parent_track_id.is_some() {
                            "inherit".to_string()
                        } else {
                            "master".to_string()
                        },
                        channel_mode: Default::default(),
                        color,
                        auto_created,
                        midi_port: None,
                        midi_channel: 1,
                        midi_enabled: true,
                        collapsed: false,
                        height_offset: None,
                        match_aliases: Vec::new(),
                        guide: None,
                        song_region_id: song_region_id.clone(),
                    };
                    let track_id = track.id.clone();
                    insert_track(&mut song.tracks, track, None, parent_track_id.as_deref())?;
                    track_id
                }
            };
            append_clip_to_song(
                &mut song,
                song_dir,
                &CreateClipRequest {
                    track_id,
                    file_path: drops[index].0.to_string(),
                    timeline_start_seconds: drops[index].1,
                },
                locale.as_deref(),
            )?;
        }

        refresh_song_duration(&mut song);
        self.last_template_drop = song
            .tracks
            .iter()
            .any(|track| !track.match_aliases.is_empty())
            .then(|| TemplateDropSummary::of(&placements));
        self.persist_added_audio(song, audio)?;
        Ok(self.snapshot())
    }

    /// Cambia las palabras con las que una plantilla manda stems a esta pista
    /// (o, en una carpeta, dentro de ella). Se limpian: sin espacios de más, sin
    /// vacías y sin repetidas (sin distinguir mayúsculas), en el orden en que
    /// llegan. No toca el audio, así que no reconstruye el motor.
    pub fn update_track_match_aliases(
        &mut self,
        track_id: &str,
        aliases: &[String],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let aliases = clean_match_aliases(aliases);
        let track = song
            .tracks
            .iter_mut()
            .find(|track| track.id == track_id)
            .ok_or_else(|| DesktopError::TrackNotFound(track_id.to_string()))?;
        if track.match_aliases == aliases {
            return Ok(self.snapshot());
        }
        track.match_aliases = aliases;

        self.persist_song_update(song, audio, AudioChangeImpact::TransportOnly, true)?;
        Ok(self.snapshot())
    }

    pub fn move_track(
        &mut self,
        track_id: &str,
        insert_after_track_id: Option<&str>,
        insert_before_track_id: Option<&str>,
        parent_track_id: Option<&str>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        reparent_track(
            &mut song.tracks,
            track_id,
            insert_after_track_id,
            insert_before_track_id,
            parent_track_id,
        )?;
        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;

        Ok(self.snapshot())
    }

    /// RuntimeUpdateKind: ModelOnly — update track name/metadata. No audio command sent.
    /// `updateTrack` (frontend) routes here when only name is present and no mix fields.
    pub fn update_track_metadata(
        &mut self,
        track_id: &str,
        name: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.sync_position(audio)?;
        self.push_history_entry();
        self.redo_stack.clear();
        self.update_loaded_track(track_id, Some(name), None, None, None, None, None)?;
        self.perf_metrics.song_save_millis = 0;
        self.project_revision = self.project_revision.saturating_add(1);
        audio.record_commit_model_only();
        Ok(self.snapshot())
    }

    /// Kept for backwards-compat alias — delegates to update_track_metadata.
    pub fn update_track_color(
        &mut self,
        track_id: &str,
        color: Option<&str>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.ensure_reference_track_editable(track_id)?;
        self.sync_position(audio)?;
        self.push_history_entry();
        self.redo_stack.clear();

        let color = normalize_ui_color(color)?;
        let track = self
            .engine
            .song_mut()?
            .tracks
            .iter_mut()
            .find(|track| track.id == track_id)
            .ok_or_else(|| DesktopError::TrackNotFound(track_id.to_string()))?;
        track.color = color;

        self.perf_metrics.song_save_millis = 0;
        self.project_revision = self.project_revision.saturating_add(1);
        audio.record_commit_model_only();
        Ok(self.snapshot())
    }

    /// Colorea cada pista con el color de su grupo (guía, batería, guitarras…),
    /// reconocido por su nombre. `track_ids` vacío = todas las pistas.
    ///
    /// Las carpetas y las pistas cuyo nombre no es de ningún grupo se quedan
    /// como están. Una sola entrada de historial; si nada cambia, ninguna, y la
    /// revisión no se mueve (el frontend lo usa para decir «nada reconocido»).
    pub fn color_tracks_by_group(
        &mut self,
        track_ids: &[String],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.ensure_not_reference("tracks")?;
        let wanted: std::collections::HashSet<&str> =
            track_ids.iter().map(String::as_str).collect();
        let changes: Vec<(usize, &'static str)> = self
            .engine
            .song()
            .map(|song| {
                song.tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, track)| wanted.is_empty() || wanted.contains(track.id.as_str()))
                    .filter(|(_, track)| track.kind != TrackKind::Folder)
                    .filter_map(|(index, track)| {
                        let color = color_group_for_name(&track.name)?.color;
                        (track.color.as_deref() != Some(color)).then_some((index, color))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if changes.is_empty() {
            return Ok(self.snapshot());
        }

        self.sync_position(audio)?;
        self.push_history_entry();
        self.redo_stack.clear();
        let tracks = &mut self.engine.song_mut()?.tracks;
        for (index, color) in changes {
            tracks[index].color = Some(color.to_string());
        }

        self.perf_metrics.song_save_millis = 0;
        self.project_revision = self.project_revision.saturating_add(1);
        audio.record_commit_model_only();
        Ok(self.snapshot())
    }

    /// Reordena las pistas por grupo (ver `track_colors::sort_tracks_by_group`):
    /// las de cada grupo juntas, en cada nivel del árbol y sin mezclar
    /// canciones. Una entrada de historial; si el orden ya era ese, ninguna.
    pub fn sort_tracks_by_group(
        &mut self,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let sorted = sort_tracks_by_group(&song.tracks);
        let unchanged = sorted
            .iter()
            .map(|track| &track.id)
            .eq(song.tracks.iter().map(|track| &track.id));
        if unchanged {
            return Ok(self.snapshot());
        }
        song.tracks = sorted;
        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;
        Ok(self.snapshot())
    }

    /// Persist whether a folder track is collapsed in the arrangement.
    ///
    /// Deliberately does NOT push a history entry: collapsing a folder is a
    /// view gesture, and burying real edits under a stack of undoable folder
    /// toggles is exactly what users don't expect from Ctrl+Z. It also never
    /// reaches the engine — the flag has no effect on the mix — so this is a
    /// model-only commit like [`update_track_color`](Self::update_track_color).
    pub fn update_track_collapsed(
        &mut self,
        track_id: &str,
        collapsed: bool,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let track = self
            .engine
            .song_mut()?
            .tracks
            .iter_mut()
            .find(|track| track.id == track_id)
            .ok_or_else(|| DesktopError::TrackNotFound(track_id.to_string()))?;

        if track.kind != TrackKind::Folder {
            return Err(DesktopError::TrackNotFound(track_id.to_string()));
        }
        if track.collapsed == collapsed {
            return Ok(self.snapshot());
        }
        track.collapsed = collapsed;

        self.perf_metrics.song_save_millis = 0;
        self.project_revision = self.project_revision.saturating_add(1);
        audio.record_commit_model_only();
        Ok(self.snapshot())
    }

    /// Persist how much taller (or shorter) one track's arrangement row is than
    /// the global track height.
    ///
    /// `height_offset` of `None` puts the track back on the global height. Like
    /// [`update_track_collapsed`](Self::update_track_collapsed) this is a view
    /// gesture: no history entry, and nothing reaches the engine.
    pub fn update_track_height_offset(
        &mut self,
        track_id: &str,
        height_offset: Option<i32>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.ensure_reference_track_editable(track_id)?;
        let height_offset = height_offset
            .map(|offset| offset.clamp(-TRACK_HEIGHT_OFFSET_LIMIT, TRACK_HEIGHT_OFFSET_LIMIT))
            .filter(|offset| *offset != 0);

        let track = self
            .engine
            .song_mut()?
            .tracks
            .iter_mut()
            .find(|track| track.id == track_id)
            .ok_or_else(|| DesktopError::TrackNotFound(track_id.to_string()))?;

        if track.height_offset == height_offset {
            return Ok(self.snapshot());
        }
        track.height_offset = height_offset;

        self.perf_metrics.song_save_millis = 0;
        self.project_revision = self.project_revision.saturating_add(1);
        audio.record_commit_model_only();
        Ok(self.snapshot())
    }

    pub fn update_clip_color(
        &mut self,
        clip_id: &str,
        color: Option<&str>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.ensure_not_reference("clips")?;
        self.sync_position(audio)?;
        self.push_history_entry();
        self.redo_stack.clear();

        let color = normalize_ui_color(color)?;
        let clip = self
            .engine
            .song_mut()?
            .clips
            .iter_mut()
            .find(|clip| clip.id == clip_id)
            .ok_or_else(|| DesktopError::ClipNotFound(clip_id.to_string()))?;
        clip.color = color;

        self.perf_metrics.song_save_millis = 0;
        self.project_revision = self.project_revision.saturating_add(1);
        audio.record_commit_model_only();
        Ok(self.snapshot())
    }

    /// Set the volume (linear gain, 1.0 = 0 dB) of several clips as one undo
    /// step. It multiplies the track's own volume.
    pub fn update_clip_gain(
        &mut self,
        clip_ids: &[String],
        gain: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        check_clip_gain(gain)?;
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        for clip_id in clip_ids {
            song.clips
                .iter_mut()
                .find(|clip| &clip.id == clip_id)
                .ok_or_else(|| DesktopError::ClipNotFound(clip_id.clone()))?
                .gain = gain;
        }

        self.persist_song_update(song, audio, AudioChangeImpact::MixerOnly, true)?;
        audio.update_live_clip_gain(clip_ids, gain as f32)?;

        Ok(self.snapshot())
    }

    /// Set the fade in and/or fade out of several clips as one undo step.
    /// `None` leaves that value as it is; a length of `Some(0.0)` removes the
    /// fade. Each fade is clamped to its clip, so a long fade on a short clip
    /// just fills it. A curve is kept inside its unit square, and a straight
    /// one is stored as none.
    pub fn update_clip_fades(
        &mut self,
        clip_ids: &[String],
        fade_in_seconds: Option<f64>,
        fade_out_seconds: Option<f64>,
        curves: ClipFadeCurveUpdate,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        for clip_id in clip_ids {
            let clip = song
                .clips
                .iter_mut()
                .find(|clip| &clip.id == clip_id)
                .ok_or_else(|| DesktopError::ClipNotFound(clip_id.clone()))?;
            // A fade in set alone must not be squeezed by the old fade out:
            // the value just asked for wins and the other one gives way.
            if let Some(fade_in) = fade_in_seconds {
                clip.fade_in_seconds = Some(fade_in);
                if fade_out_seconds.is_none() {
                    let room = (clip.duration_seconds - fade_in.max(0.0)).max(0.0);
                    clip.fade_out_seconds = clip.fade_out_seconds.map(|fade| fade.min(room));
                }
            }
            if let Some(fade_out) = fade_out_seconds {
                clip.fade_out_seconds = Some(fade_out);
                if fade_in_seconds.is_none() {
                    let room = (clip.duration_seconds - fade_out.max(0.0)).max(0.0);
                    clip.fade_in_seconds = clip.fade_in_seconds.map(|fade| fade.min(room));
                }
            }
            if let Some(curve) = curves.fade_in_curve {
                clip.fade_in_curve = curve.normalized();
            }
            if let Some(curve) = curves.fade_out_curve {
                clip.fade_out_curve = curve.normalized();
            }
            super::timeline_math::clamp_clip_fades(clip);
        }

        self.persist_song_update(song, audio, AudioChangeImpact::TimelineWindow, true)?;

        Ok(self.snapshot())
    }

    #[allow(dead_code)]
    pub fn update_track_name_only(
        &mut self,
        track_id: &str,
        name: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.update_track_metadata(track_id, name, audio)
    }

    /// RuntimeUpdateKind: TargetedRealtimeCommand — commit mixer state (volume/pan/muted/solo/route)
    /// to the Rust model and send exactly one targeted Category A command to C++.
    /// This is the ONLY path that may touch both the Rust model AND the live mixer for these fields.
    pub fn commit_track_mix_model_and_command(
        &mut self,
        track_id: &str,
        volume: Option<f64>,
        pan: Option<f64>,
        muted: Option<bool>,
        solo: Option<bool>,
        audio_to: Option<&str>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.sync_position(audio)?;
        self.push_history_entry();
        self.redo_stack.clear();
        if volume.is_some() || pan.is_some() || muted.is_some() || solo.is_some() {
            self.mix_touched_by_user(track_id);
        }

        self.update_loaded_track(track_id, None, volume, pan, muted, solo, audio_to)?;
        // Category A: one targeted command per changed field. No broad sync. No LoadSession.
        audio.update_live_track_mix(track_id, volume, pan, muted, solo, audio_to)?;
        audio.record_commit_mix();

        self.perf_metrics.song_save_millis = 0;
        self.project_revision = self.project_revision.saturating_add(1);
        Ok(self.snapshot())
    }

    /// Generic update_track is kept ONLY for structural/admin callers that must change
    /// both name and mix in a single operation (e.g. undo/redo replay).
    /// Mix fields (volume/pan/muted/solo/audio_to) route through commit_track_mix_model_and_command
    /// internally. Name changes route through update_track_metadata.
    /// Prefer the explicit methods above for new call sites.
    pub fn update_track(
        &mut self,
        track_id: &str,
        name: Option<&str>,
        volume: Option<f64>,
        pan: Option<f64>,
        muted: Option<bool>,
        solo: Option<bool>,
        audio_to: Option<&str>,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.ensure_reference_track_editable(track_id)?;
        self.sync_position(audio)?;
        self.push_history_entry();
        self.redo_stack.clear();
        if volume.is_some() || pan.is_some() || muted.is_some() || solo.is_some() {
            self.mix_touched_by_user(track_id);
        }

        self.update_loaded_track(track_id, name, volume, pan, muted, solo, audio_to)?;
        // A video track's mute/solo decide which picture is shown; the audio
        // engine does not know the track, and a solo sent there would mute
        // every audio track.
        let is_video_track = self.engine.song().is_some_and(|song| {
            song.tracks
                .iter()
                .any(|track| track.id == track_id && track.kind == TrackKind::Video)
        });
        if is_video_track {
            audio.record_commit_model_only();
        } else if volume.is_some()
            || pan.is_some()
            || muted.is_some()
            || solo.is_some()
            || audio_to.is_some()
        {
            // Category A: one targeted command per changed field. No broad sync.
            audio.update_live_track_mix(track_id, volume, pan, muted, solo, audio_to)?;
            audio.record_commit_mix();
        } else if name.is_some() {
            audio.record_commit_model_only();
        }

        self.perf_metrics.song_save_millis = 0;
        self.project_revision = self.project_revision.saturating_add(1);
        Ok(self.snapshot())
    }

    pub fn delete_track(
        &mut self,
        track_id: &str,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.delete_tracks(&[track_id.to_string()], audio)
    }

    /// Delete every track in `track_ids` in a single transaction: repair the
    /// folder hierarchy for each, drop the clips of any deleted audio track, and
    /// persist ONE `StructureRebuild`. Deleting a multi-track selection used to
    /// loop `delete_track` per id from the frontend — N engine syncs + N
    /// snapshots + N history entries — which made the tracks vanish one by one
    /// and felt sluggish on big selections. Mirrors the batched `delete_clips`.
    pub fn delete_tracks(
        &mut self,
        track_ids: &[String],
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        if track_ids.is_empty() {
            return Ok(self.snapshot());
        }

        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;

        let mut any_audio_deleted = false;
        for track_id in track_ids {
            // A track may already be gone if it was a child of a folder deleted
            // earlier in this batch (the hierarchy repair reparents/removes
            // descendants). Treat a now-missing id as a no-op so the whole batch
            // doesn't fail because of selection overlap.
            match delete_track_and_repair_hierarchy(&mut song.tracks, track_id) {
                Ok(deleted_track) => match deleted_track.kind {
                    TrackKind::Audio => {
                        song.clips.retain(|clip| &clip.track_id != track_id);
                        any_audio_deleted = true;
                    }
                    TrackKind::Video => {
                        song.video_clips.retain(|clip| &clip.track_id != track_id);
                        any_audio_deleted = true;
                    }
                    // Its clips would otherwise dangle and fail validation.
                    TrackKind::Midi => {
                        song.midi_clips.retain(|clip| &clip.track_id != track_id);
                    }
                    TrackKind::Folder => {}
                },
                Err(DesktopError::TrackNotFound(_)) => continue,
                Err(error) => return Err(error),
            }
        }

        if any_audio_deleted {
            // Deleting a track takes its clips with it, so a region can be left
            // with nothing in it. Every other clip-removing path (delete_clips,
            // the move-clip paths) prunes those; this one did not, so deleting
            // all of a song's tracks left the region behind as a ghost: it kept
            // its slot on the timeline and kept `duration_seconds` stretched to
            // its end. Re-importing the song then landed INSIDE that leftover
            // region instead of creating a fresh one, which is how a session
            // ends up with songs that look right but do not line up.
            prune_empty_regions(&mut song);
            refresh_song_duration(&mut song);
        }

        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;
        // An engaged scene forgets the deleted tracks; releasing it later
        // restores the others.
        if let Some(song) = self.engine.song() {
            self.scene_latches
                .forget_missing_tracks(|id| song.tracks.iter().any(|track| track.id == id));
        }

        Ok(self.snapshot())
    }

    pub fn split_clip(
        &mut self,
        clip_id: &str,
        split_seconds: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        self.split_clips(&[clip_id.to_string()], split_seconds, audio)
    }

    /// Splits every clip whose timeline span contains `split_seconds_view`
    /// in a single transaction. Used by the timeline context menu's
    /// "Split at cursor" action when the click target is part of a
    /// multi-selection — every selected clip the cursor crosses gets
    /// split, the ones it doesn't cross are left untouched. A single
    /// `persist_song_update` keeps the engine, the project revision,
    /// and the history entry coherent.
    pub fn split_clips(
        &mut self,
        clip_ids: &[String],
        split_seconds_view: f64,
        audio: &AudioController,
    ) -> Result<TransportSnapshot, DesktopError> {
        let mut song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        if clip_ids.is_empty() {
            return Err(DesktopError::ClipNotFound(String::new()));
        }

        // Clips are stored in source time; the cursor arrives in view time.
        // Convert once and cut in source time (see `split_clip_at_source`).
        let split_seconds_source = source_seconds_at_view(&song, split_seconds_view);
        let suffix_base = timestamp_suffix();
        let mut any_split = false;

        for (offset, clip_id) in clip_ids.iter().enumerate() {
            let clip_index = match song.clips.iter().position(|clip| clip.id == *clip_id) {
                Some(index) => index,
                None => continue,
            };
            let Some((left_clip, right_clip)) = split_clip_at_source(
                &song.clips[clip_index],
                split_seconds_source,
                format!("clip_{}_{}_l", suffix_base, offset),
                format!("clip_{}_{}_r", suffix_base, offset),
            ) else {
                continue;
            };

            song.clips
                .splice(clip_index..=clip_index, [left_clip, right_clip]);
            any_split = true;
        }

        if !any_split {
            // No clip contained the split point — surface a clear error
            // instead of an opaque engine roundtrip with no-op state.
            return Err(DesktopError::InvalidSplitPoint);
        }

        self.persist_song_update(song, audio, AudioChangeImpact::StructureRebuild, true)?;
        Ok(self.snapshot())
    }
}

/// Most aliases a track may carry, and the longest one. Only a sanity bound on
/// what the frontend sends: real lists are a handful of short words.
const MAX_MATCH_ALIASES: usize = 64;
const MAX_MATCH_ALIAS_CHARS: usize = 64;

/// Trimmed, non-empty, without case-insensitive repeats, in the given order.
pub(super) fn clean_match_aliases(aliases: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    aliases
        .iter()
        .map(|alias| alias.trim().chars().take(MAX_MATCH_ALIAS_CHARS).collect::<String>())
        .filter(|alias| !alias.is_empty() && seen.insert(alias.to_lowercase()))
        .take(MAX_MATCH_ALIASES)
        .collect()
}

/// A new track as "create track" makes it: default mix, the next auto colour,
/// routed to its folder or to the master.
pub(super) fn new_track(
    song: &Song,
    name: &str,
    kind: TrackKind,
    parent_track_id: Option<&str>,
    audio: &AudioController,
) -> Track {
    let audio_to = if parent_track_id.is_some() {
        "inherit".to_string()
    } else {
        "master".to_string()
    };

    let color = auto_color_for_new_track(&song.tracks, kind, name, auto_color_enabled(audio));

    Track {
        eq: None,
        id: unique_track_id(&song.tracks),
        name: name.to_string(),
        kind,
        parent_track_id: parent_track_id.map(str::to_string),
        volume: 1.0,
        pan: 0.0,
        muted: false,
        solo: false,
        transpose_enabled: true,
        audio_to,
        channel_mode: Default::default(),
        color,
        auto_created: false,
        midi_port: None,
        midi_channel: 1,
        midi_enabled: true,
        // A folder the user just made starts open — they need to see what
        // they are about to drag into it.
        collapsed: false,
        height_offset: None,
        match_aliases: Vec::new(),
        guide: None,
        song_region_id: None,
    }
}

/// Loudest clip volume, +20 dB: quiet parts of a multitrack need more than
/// the track fader's +10 dB.
const MAX_CLIP_GAIN: f64 = 10.0;

pub(crate) fn check_clip_gain(gain: f64) -> Result<(), DesktopError> {
    if !gain.is_finite() || !(0.0..=MAX_CLIP_GAIN).contains(&gain) {
        return Err(DesktopError::AudioCommand(
            "clip volume must be between silence and +20 dB".into(),
        ));
    }
    Ok(())
}

/// The fade curves `update_clip_fades` sets; `None` leaves that one as it is.
#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipFadeCurveUpdate {
    #[serde(default)]
    pub fade_in_curve: Option<libretracks_core::FadeCurve>,
    #[serde(default)]
    pub fade_out_curve: Option<libretracks_core::FadeCurve>,
}
