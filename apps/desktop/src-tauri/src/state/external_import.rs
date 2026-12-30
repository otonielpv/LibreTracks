//! Importing external DAW projects (Reaper, Ableton) into the current session:
//! detecting the project kind, parsing it into a `Song`, splicing the result in
//! at the requested timeline position, and the `imported_*` marker/entity
//! normalization helpers that back the parse (used only here).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use libretracks_core::{
    effective_bpm_at, Clip, Marker, MarkerKind, MidiClip, MidiEvent, Song, SongRegion, TempoMarker,
    TimeSignatureMarker, Track, TrackKind,
};

use crate::audio::engine::{audio_debug_logging_enabled, AudioController};
use crate::external_project::{
    detect_external_project_kind, parse_ableton_project, parse_reaper_project,
    ExternalMidiItem, ExternalProjectKind, ReaperProject, ReaperTrack,
};
use crate::infra::error::DesktopError;
use crate::models::SongPackageImportResponse;

use super::{
    import_audio_files_from_paths_to_library, import_staged_audio_files_to_library,
    list_library_assets, reconcile_regions_and_clips, slugify, song_templates, timestamp_suffix, AudioChangeImpact, AudioFilePathImportPayload,
    DesktopSession,
};

/// Where the audio of an external project stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalAudio {
    /// Referenced where it is, next to the project.
    InPlace,
    /// A copy we made for this import: it moves into the session.
    Staged,
}

impl DesktopSession {
    pub fn import_external_project(
        &mut self,
        project_path: &str,
        insert_at_seconds: f64,
        audio: &AudioController,
    ) -> Result<SongPackageImportResponse, DesktopError> {
        // Callers that already resolved the insert point (the dialog flows) keep
        // the position as-is.
        self.import_external_project_at(project_path, insert_at_seconds, false, audio)
    }

    /// Import an external project at `desired_seconds`. When `resolve_overlap` is
    /// true (the timeline OS-drag), the desired position is checked against the
    /// existing songs and bumped to the setlist end if it would overlap (a whole
    /// project becomes song region(s), which may not overlap). When false, the
    /// position is used verbatim.
    pub fn import_external_project_at(
        &mut self,
        project_path: &str,
        desired_seconds: f64,
        resolve_overlap: bool,
        audio: &AudioController,
    ) -> Result<SongPackageImportResponse, DesktopError> {
        let parsed = parse_external_project(project_path)?;
        self.import_parsed_external_project_at(
            parsed,
            desired_seconds,
            resolve_overlap,
            ExternalAudio::InPlace,
            audio,
        )
    }

    /// Second half of [`Self::import_external_project_at`], for callers that
    /// parsed first with [`parse_external_project`] (to fail before creating
    /// the bootstrap session).
    pub fn import_parsed_external_project_at(
        &mut self,
        parsed: ReaperProject,
        desired_seconds: f64,
        resolve_overlap: bool,
        external_audio: ExternalAudio,
        audio: &AudioController,
    ) -> Result<SongPackageImportResponse, DesktopError> {
        let started_at = Instant::now();
        let insert = if resolve_overlap {
            self.resolve_external_insert_seconds(desired_seconds, parsed.duration_seconds)
        } else {
            desired_seconds
        };
        let result = self.import_reaper_project(parsed, insert, external_audio, audio);

        match &result {
            Ok(response) => {
                eprintln!(
                    "[libretracks-import] external import completed revision={} assets={} total_ms={}",
                    response.snapshot.project_revision,
                    response.library_assets.len(),
                    started_at.elapsed().as_millis()
                );
            }
            Err(error) => {
                eprintln!(
                    "[libretracks-import] external import failed after {}ms: {error}",
                    started_at.elapsed().as_millis()
                );
            }
        }

        result
    }

    fn import_reaper_project(
        &mut self,
        project: ReaperProject,
        insert_at_seconds: f64,
        external_audio: ExternalAudio,
        audio: &AudioController,
    ) -> Result<SongPackageImportResponse, DesktopError> {
        let started_at = Instant::now();
        eprintln!(
            "[libretracks-import] import_reaper_project start title={} insert_at_seconds={:.3}",
            project.title, insert_at_seconds
        );
        let song_dir = self.song_dir.clone().ok_or(DesktopError::NoSongLoaded)?;
        let current_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        let insert_at_seconds = insert_at_seconds.max(0.0);

        let mut source_paths = Vec::<PathBuf>::new();
        let mut seen_sources = HashSet::<String>::new();
        for track in &project.tracks {
            for item in &track.items {
                if item.muted {
                    continue;
                }
                let source_key = normalize_external_source_key(&item.source_path);
                if seen_sources.insert(source_key) {
                    source_paths.push(item.source_path.clone());
                }
            }
        }

        let has_midi = project
            .tracks
            .iter()
            .any(|track| !track.midi_items.is_empty());
        if source_paths.is_empty() && !has_midi {
            return Err(DesktopError::AudioCommand(
                "el proyecto no contiene audio ni MIDI importable".into(),
            ));
        }
        eprintln!(
            "[libretracks-import] source discovery unique_paths={}",
            source_paths.len()
        );

        let import_payloads = source_paths
            .iter()
            .map(|source_path| {
                let file_name = source_path
                    .file_name()
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| {
                        DesktopError::AudioCommand(format!(
                            "ruta de audio invalida en Reaper: {}",
                            source_path.to_string_lossy()
                        ))
                    })?
                    .to_string();
                Ok(AudioFilePathImportPayload {
                    file_name,
                    source_path: source_path.to_string_lossy().to_string(),
                })
            })
            .collect::<Result<Vec<_>, DesktopError>>()?;

        let import_outcome = if import_payloads.is_empty() {
            crate::models::LibraryImportResult {
                assets: Vec::new(),
                skipped: Vec::new(),
            }
        } else {
            let import = match external_audio {
                ExternalAudio::InPlace => import_audio_files_from_paths_to_library,
                ExternalAudio::Staged => import_staged_audio_files_to_library,
            };
            import(&song_dir, Some(&current_song), &import_payloads)?
        };
        eprintln!(
            "[libretracks-import] imported assets count={} skipped={}",
            import_outcome.assets.len(),
            import_outcome.skipped.len()
        );

        // The assets come back in input order MINUS whatever could not be read,
        // so the sources have to lose the same entries before they are paired
        // up: one skipped stem would otherwise shift every later item onto the
        // wrong file. Joined on the caller's own path string, which is exactly
        // what the payloads carried in.
        let skipped_sources = import_outcome
            .skipped
            .iter()
            .map(|entry| entry.source_path.as_str())
            .collect::<HashSet<_>>();
        let imported_sources = source_paths
            .iter()
            .filter(|source_path| {
                !skipped_sources.contains(source_path.to_string_lossy().as_ref())
            })
            .collect::<Vec<_>>();
        let imported_assets = &import_outcome.assets;

        let mut imported_path_by_source = HashMap::<String, String>::new();
        for (source_path, imported_asset) in imported_sources.iter().zip(imported_assets.iter()) {
            imported_path_by_source.insert(
                normalize_external_source_key(source_path),
                imported_asset.file_path.clone(),
            );
        }

        let mut next_song = current_song.clone();
        let mut used_track_ids = next_song
            .tracks
            .iter()
            .map(|track| track.id.clone())
            .collect::<HashSet<_>>();
        let mut used_clip_ids = next_song
            .clips
            .iter()
            .map(|clip| clip.id.clone())
            .chain(next_song.midi_clips.iter().map(|clip| clip.id.clone()))
            .collect::<HashSet<_>>();
        // Ports the source DAW named are kept only when this machine has an
        // output by that name; otherwise the track falls back to the app-wide
        // output instead of sending to a port that is not there.
        let available_midi_outputs = if has_midi {
            crate::midi::output::get_midi_output_names().unwrap_or_default()
        } else {
            Vec::new()
        };

        let import_debug_enabled = audio_debug_logging_enabled();
        if import_debug_enabled {
            let mut simulated_depth = 0_i32;
            let mut max_depth = 0_i32;
            let mut folder_tracks = 0_usize;
            for track in &project.tracks {
                if track.folder_depth_delta > 0 {
                    folder_tracks += 1;
                }
                simulated_depth = (simulated_depth + track.folder_depth_delta).max(0);
                max_depth = max_depth.max(simulated_depth);
            }
            eprintln!(
                "[libretracks-import] debug hierarchy input_tracks={} folder_tracks={} max_folder_depth={}",
                project.tracks.len(),
                folder_tracks,
                max_depth
            );
        }

        let imported_tracks = project.tracks;
        let use_inferred_folder_groups = imported_tracks
            .iter()
            .all(|track| track.folder_depth_delta == 0)
            && imported_tracks.iter().any(|track| !track.has_content())
            && imported_tracks.iter().any(ReaperTrack::has_content);

        let mut inferred_parent_by_index = HashMap::<usize, usize>::new();
        if use_inferred_folder_groups {
            let mut active_parent_index = None::<usize>;
            for (index, track) in imported_tracks.iter().enumerate() {
                if !track.has_content() {
                    active_parent_index = Some(index);
                    continue;
                }
                if let Some(parent_index) = active_parent_index {
                    inferred_parent_by_index.insert(index, parent_index);
                }
            }
        }
        let inferred_folder_parent_indices = inferred_parent_by_index
            .values()
            .copied()
            .collect::<HashSet<_>>();

        if import_debug_enabled {
            eprintln!(
                "[libretracks-import] debug folder strategy explicit_depth={} inferred_groups={}",
                !use_inferred_folder_groups, use_inferred_folder_groups
            );
        }

        let mut created_clip_count = 0usize;
        let mut folder_stack = Vec::<String>::new();
        let mut imported_track_ids_by_index = Vec::<String>::new();
        for (track_index, track) in imported_tracks.into_iter().enumerate() {
            let parent_track_id = if use_inferred_folder_groups {
                inferred_parent_by_index
                    .get(&track_index)
                    .and_then(|parent_index| imported_track_ids_by_index.get(*parent_index))
                    .cloned()
            } else {
                folder_stack.last().cloned()
            };
            let is_folder_track = if use_inferred_folder_groups {
                inferred_folder_parent_indices.contains(&track_index)
            } else {
                track.folder_depth_delta > 0
            };
            // A track with only MIDI becomes a MIDI track; one with audio AND
            // MIDI (Reaper allows it) keeps its audio and gets a MIDI track
            // right after it.
            let is_midi_only = !is_folder_track && track.items.is_empty() && !track.midi_items.is_empty();
            let track_id = unique_song_entity_id("track", &track.name, &mut used_track_ids);
            if import_debug_enabled {
                eprintln!(
                    "[libretracks-import] debug track name={} parent={} folder_depth_delta={} items={} kind={}",
                    track.name,
                    parent_track_id
                        .as_deref()
                        .unwrap_or("<none>"),
                    track.folder_depth_delta,
                    track.items.len(),
                    if is_folder_track { "folder" } else { "audio" }
                );
            }
            next_song.tracks.push(Track {
                eq: None,
                id: track_id.clone(),
                name: track.name.clone(),
                kind: if is_folder_track {
                    TrackKind::Folder
                } else if is_midi_only {
                    TrackKind::Midi
                } else {
                    TrackKind::Audio
                },
                parent_track_id: parent_track_id.clone(),
                volume: track.volume.max(0.0),
                pan: track.pan.clamp(-1.0, 1.0),
                muted: track.muted,
                solo: track.solo,
                transpose_enabled: true,
                audio_to: if parent_track_id.is_some() {
                    "inherit".to_string()
                } else {
                    "master".to_string()
                },
                channel_mode: Default::default(),
                color: None,
                auto_created: false,
                midi_port: if is_midi_only {
                    matching_midi_output(track.midi_port.as_deref(), &available_midi_outputs)
                } else {
                    None
                },
                midi_channel: track.midi_channel.unwrap_or(1),
                midi_enabled: true,
                collapsed: false,
                height_offset: None,
                match_aliases: Vec::new(),
                guide: None,
                song_region_id: None,
            });
            imported_track_ids_by_index.push(track_id.clone());

            if !track.midi_items.is_empty() {
                let midi_track_id = if is_midi_only {
                    track_id.clone()
                } else {
                    let name = format!("{} MIDI", track.name);
                    let midi_track_id = unique_song_entity_id("track", &name, &mut used_track_ids);
                    next_song.tracks.push(Track {
                        eq: None,
                        id: midi_track_id.clone(),
                        name,
                        kind: TrackKind::Midi,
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
                        color: None,
                        auto_created: false,
                        midi_port: matching_midi_output(
                            track.midi_port.as_deref(),
                            &available_midi_outputs,
                        ),
                        midi_channel: track.midi_channel.unwrap_or(1),
                        midi_enabled: true,
                        collapsed: false,
                        height_offset: None,
                        match_aliases: Vec::new(),
                        guide: None,
                        song_region_id: None,
                    });
                    midi_track_id
                };
                let track_channel = track.midi_channel.unwrap_or(1);
                for item in &track.midi_items {
                    let clip_id = unique_song_entity_id("midi-clip", &track.name, &mut used_clip_ids);
                    next_song.midi_clips.push(build_imported_midi_clip(
                        item,
                        clip_id,
                        &midi_track_id,
                        insert_at_seconds,
                        track_channel,
                    ));
                    created_clip_count += 1;
                }
            }

            for item in track.items {
                if item.muted {
                    continue;
                }
                let Some(imported_file_path) = imported_path_by_source
                    .get(&normalize_external_source_key(&item.source_path))
                    .cloned()
                else {
                    continue;
                };

                let clip_id = unique_song_entity_id("clip", &track.name, &mut used_clip_ids);
                next_song.clips.push(Clip { owner_region_id: None, 
                    id: clip_id,
                    track_id: track_id.clone(),
                    file_path: imported_file_path,
                    timeline_start_seconds: insert_at_seconds + item.position_seconds,
                    source_start_seconds: item.source_start_seconds,
                    duration_seconds: item.length_seconds,
                    gain: item.gain.max(0.0),
                    fade_in_seconds: None,
                    fade_out_seconds: None,
                    fade_in_curve: None,
                    fade_out_curve: None,
                    color: None,
                });
                created_clip_count += 1;
            }

            if !use_inferred_folder_groups {
                if track.folder_depth_delta > 0 {
                    for _ in 0..track.folder_depth_delta {
                        folder_stack.push(track_id.clone());
                    }
                } else if track.folder_depth_delta < 0 {
                    for _ in 0..(-track.folder_depth_delta) {
                        if folder_stack.pop().is_none() {
                            break;
                        }
                    }
                }
            }

            if import_debug_enabled {
                eprintln!(
                    "[libretracks-import] debug folder_stack_depth={} after track_id={}",
                    folder_stack.len(),
                    track_id
                );
            }
        }

        if created_clip_count == 0 {
            return Err(DesktopError::AudioCommand(
                "no se pudieron convertir clips del proyecto".into(),
            ));
        }
        eprintln!(
            "[libretracks-import] arrangement materialized tracks_added={} clips_added={}",
            next_song
                .tracks
                .len()
                .saturating_sub(current_song.tracks.len()),
            created_clip_count
        );

        let is_empty_session = current_song.tracks.is_empty() && current_song.clips.is_empty();

        // Import full Reaper tempo map. For empty sessions, the first marker at
        // t=0 becomes the song base BPM and later points become tempo markers.
        if project.tempo_markers.is_empty() {
            if let Some(project_bpm) = project.bpm {
                if is_empty_session {
                    next_song.bpm = project_bpm;
                } else if (effective_bpm_at(&next_song, insert_at_seconds) - project_bpm).abs()
                    > 0.001
                {
                    upsert_imported_tempo_marker(&mut next_song, insert_at_seconds, project_bpm);
                }
            }
        } else {
            for tempo_marker in &project.tempo_markers {
                let marker_start_seconds = insert_at_seconds + tempo_marker.start_seconds.max(0.0);
                // Una rampa necesita su marca aunque arranque en el 0.
                if is_empty_session && marker_start_seconds <= 0.0001 && !tempo_marker.ramp {
                    next_song.bpm = tempo_marker.bpm;
                } else {
                    upsert_imported_tempo_marker(
                        &mut next_song,
                        marker_start_seconds,
                        tempo_marker.bpm,
                    );
                    // Rampas y puntos de velocidad (Ableton): como en el carril
                    // de tempo.
                    if let Some(marker) = next_song
                        .tempo_markers
                        .iter_mut()
                        .find(|marker| (marker.start_seconds - marker_start_seconds).abs() <= 0.0001)
                    {
                        marker.ramp = tempo_marker.ramp;
                        marker.source_bpm = tempo_marker.source_bpm;
                    }
                }
            }
        }

        // Import full Reaper time signature map with strict ordering guarantees.
        if project.time_signature_markers.is_empty() {
            if let Some(time_signature) = project.time_signature.as_ref() {
                if is_empty_session {
                    next_song.time_signature = time_signature.clone();
                } else {
                    upsert_imported_time_signature_marker(
                        &mut next_song,
                        insert_at_seconds,
                        time_signature,
                    );
                }
            }
        } else {
            for time_signature_marker in &project.time_signature_markers {
                let marker_start_seconds =
                    insert_at_seconds + time_signature_marker.start_seconds.max(0.0);
                if is_empty_session && marker_start_seconds <= 0.0001 {
                    next_song.time_signature = time_signature_marker.signature.clone();
                } else {
                    upsert_imported_time_signature_marker(
                        &mut next_song,
                        marker_start_seconds,
                        &time_signature_marker.signature,
                    );
                }
            }
        }

        for section_marker in &project.section_markers {
            append_imported_section_marker(
                &mut next_song,
                insert_at_seconds + section_marker.start_seconds.max(0.0),
                &section_marker.name,
            );
        }

        if project.regions.is_empty() {
            next_song.regions.push(SongRegion { crossfade_seconds: None, crossfade_shape: None, 
                drum_loop: None,
                lyrics: None,
                key_changes: Vec::new(),
                id: format!("region_import_{}", timestamp_suffix()),
                name: project.title.clone(),
                start_seconds: insert_at_seconds,
                end_seconds: insert_at_seconds + project.duration_seconds.max(1.0),
                transpose_semitones: 0,
                key: None,
                warp_enabled: project.warp_source_bpm.is_some(),
                warp_source_bpm: project.warp_source_bpm,
                master: libretracks_core::SongMaster::default(),
                compact_column_width_rem: None,
                chart: None,
                cover_image: None,
                voice_guide_count_style: None,
                structure: None,
                pitch_changes: Vec::new(),
                medley: None,
            });
        } else {
            for imported_region in &project.regions {
                next_song.regions.push(SongRegion { crossfade_seconds: None, crossfade_shape: None, 
                    drum_loop: None,
                    lyrics: None,
                    key_changes: Vec::new(),
                    id: format!("region_import_{}", timestamp_suffix()),
                    name: imported_region.name.clone(),
                    start_seconds: insert_at_seconds + imported_region.start_seconds.max(0.0),
                    end_seconds: insert_at_seconds
                        + imported_region
                            .end_seconds
                            .max(imported_region.start_seconds + 0.001),
                    transpose_semitones: 0,
                    key: None,
                    warp_enabled: project.warp_source_bpm.is_some(),
                    warp_source_bpm: project.warp_source_bpm,
                    master: libretracks_core::SongMaster::default(),
                    compact_column_width_rem: None,
                    chart: None,
                    cover_image: None,
                    voice_guide_count_style: None,
                    structure: None,
                    pitch_changes: Vec::new(),
                    medley: None,
                });
            }
        }

        normalize_imported_section_markers(&mut next_song.section_markers);
        ensure_unique_imported_song_entity_ids(&mut next_song);
        next_song.regions.sort_by(|left, right| {
            left.start_seconds
                .partial_cmp(&right.start_seconds)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        next_song.duration_seconds = next_song
            .duration_seconds
            .max(insert_at_seconds + project.duration_seconds.max(1.0));

        // Engine session validation requires markers to be strictly inside the
        // song range (`marker.frame < song.end_frame`) and regions to be
        // bounded by song end. External DAWs often place a marker exactly at
        // project end, so clamp imported boundaries to a safe epsilon.
        let max_timeline_seconds = (next_song.duration_seconds - 0.001).max(0.0);
        for marker in &mut next_song.section_markers {
            marker.start_seconds = marker.start_seconds.clamp(0.0, max_timeline_seconds);
        }
        next_song.regions.retain_mut(|region| {
            let start = region.start_seconds.clamp(0.0, max_timeline_seconds);
            let mut end = region.end_seconds.max(start + 0.001);
            if end > next_song.duration_seconds {
                end = next_song.duration_seconds;
            }
            if end <= start {
                return false;
            }
            region.start_seconds = start;
            region.end_seconds = end;
            true
        });
        normalize_imported_section_markers(&mut next_song.section_markers);
        ensure_unique_imported_song_entity_ids(&mut next_song);

        // A clip may not cross a region (song) boundary — the engine rejects it.
        // Reaper region END boundaries don't always coincide with the audio item
        // lengths (e.g. a click item is a few ms longer than the region), and
        // when several songs sit on the timeline a clip that overruns its
        // region's end invades the next song. Reconcile: split any clip that
        // straddles a region boundary, then grow each region's end to cover the
        // clips that start inside it (bounded by the next region's start).
        reconcile_regions_and_clips(&mut next_song);

        // Un proyecto de una sola canción (lo normal en un multitrack de
        // Ableton o Reaper) sigue el modo de pistas y la plantilla de Ajustes,
        // igual que un `.ltpkg`. Con varias canciones sus pistas las cruzan
        // todas y se quedan compartidas, como siempre.
        let previous_regions: HashSet<&str> = current_song
            .regions
            .iter()
            .map(|region| region.id.as_str())
            .collect();
        let new_regions: Vec<String> = next_song
            .regions
            .iter()
            .filter(|region| !previous_regions.contains(region.id.as_str()))
            .map(|region| region.id.clone())
            .collect();
        if let [region_id] = new_regions.as_slice() {
            let layout = audio
                .current_settings()
                .map(|settings| settings.track_layout())
                .unwrap_or_default();
            let before: HashSet<String> = current_song
                .tracks
                .iter()
                .map(|track| track.id.clone())
                .collect();
            song_templates::assign_imported_tracks_to_song(
                &mut next_song,
                &before,
                region_id,
                layout,
            );
            song_templates::organise_imported_song(
                &mut next_song,
                &before,
                region_id,
                layout,
                audio,
            )?;
        }

        eprintln!("[libretracks-import] persisting song update (structure rebuild)");
        self.persist_song_update(next_song, audio, AudioChangeImpact::StructureRebuild, true)?;
        eprintln!("[libretracks-import] persist_song_update completed");

        let loaded_song = self
            .engine
            .song()
            .cloned()
            .ok_or(DesktopError::NoSongLoaded)?;
        self.prime_waveform_cache(&song_dir, &loaded_song)?;
        eprintln!(
            "[libretracks-import] deferred post-import source/waveform preparation (non-blocking)"
        );
        eprintln!(
            "[libretracks-import] deferred eager playback prearm after external import (non-blocking)"
        );

        let library_assets = list_library_assets(&song_dir, self.engine.song())?;
        eprintln!(
            "[libretracks-import] import_reaper_project done assets={} total_ms={}",
            library_assets.len(),
            started_at.elapsed().as_millis()
        );
        Ok(SongPackageImportResponse {
            snapshot: self.snapshot(),
            library_assets,
        })
    }
}

/// Parse a `.rpp`/`.als` and check that it can actually be imported, without
/// touching any session. Callers that bootstrap an empty `import-session-…`
/// for the import run this FIRST: a project that fails here must not leave a
/// new empty session open behind the error.
///
/// "Importable" means at least one (unmuted) audio file exists on disk. A
/// project copied without its audio folder, or one whose paths only exist on
/// the author's machine, is rejected here with a message that says so instead
/// of the bare `os error 2` the decoder would give later.
pub fn parse_external_project(project_path: &str) -> Result<ReaperProject, DesktopError> {
    let project_path = Path::new(project_path);
    eprintln!(
        "[libretracks-import] begin external import path={}",
        project_path.to_string_lossy()
    );
    let audio_debug_raw = std::env::var("LIBRETRACKS_AUDIO_DEBUG")
        .ok()
        .unwrap_or_else(|| "<unset>".to_string());
    let audio_debug_enabled = audio_debug_logging_enabled();
    eprintln!(
        "[libretracks-import] env LIBRETRACKS_AUDIO_DEBUG raw={} enabled={}",
        audio_debug_raw, audio_debug_enabled
    );
    let kind = detect_external_project_kind(project_path).ok_or_else(|| {
        DesktopError::AudioCommand(
            "formato no soportado. Usa un .rpp (Reaper) o .als (Ableton Live)".into(),
        )
    })?;
    eprintln!("[libretracks-import] detected kind={kind:?}");

    let parse_started = Instant::now();
    let parsed = match kind {
        ExternalProjectKind::Reaper => parse_reaper_project(project_path),
        ExternalProjectKind::Ableton => parse_ableton_project(project_path),
    }
    .map_err(DesktopError::AudioCommand)?;
    eprintln!(
        "[libretracks-import] parsed {kind:?} title={} tracks={} regions={} markers={} tempo_markers={} time_signature_markers={} duration={:.3}s parse_ms={}",
        parsed.title,
        parsed.tracks.len(),
        parsed.regions.len(),
        parsed.section_markers.len(),
        parsed.tempo_markers.len(),
        parsed.time_signature_markers.len(),
        parsed.duration_seconds,
        parse_started.elapsed().as_millis()
    );

    let sources = parsed
        .tracks
        .iter()
        .flat_map(|track| track.items.iter())
        .filter(|item| !item.muted)
        .map(|item| &item.source_path)
        .collect::<Vec<_>>();
    let has_midi = parsed.tracks.iter().any(|track| !track.midi_items.is_empty());
    let Some(first_source) = sources.first() else {
        if has_midi {
            return Ok(parsed);
        }
        return Err(DesktopError::AudioCommand(
            "el proyecto no contiene audio importable".into(),
        ));
    };
    if !sources.iter().any(|source| source.is_file()) {
        return Err(DesktopError::AudioCommand(format!(
            "no se encontró ninguno de los archivos de audio del proyecto (por ejemplo {}). \
             Comprueba que la carpeta del proyecto incluye sus audios",
            first_source.to_string_lossy()
        )));
    }

    Ok(parsed)
}

/// The machine's output whose name matches the one the source DAW saved
/// (ignoring case; Live may add or drop a suffix, so containment counts).
fn matching_midi_output(wanted: Option<&str>, available: &[String]) -> Option<String> {
    let wanted = wanted?.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    available
        .iter()
        .find(|name| name.trim().to_lowercase() == wanted)
        .or_else(|| {
            available.iter().find(|name| {
                let name = name.trim().to_lowercase();
                name.contains(&wanted) || wanted.contains(&name)
            })
        })
        .cloned()
}

fn build_imported_midi_clip(
    item: &ExternalMidiItem,
    clip_id: String,
    track_id: &str,
    insert_at_seconds: f64,
    track_channel: u8,
) -> MidiClip {
    let events = item
        .events
        .iter()
        .enumerate()
        .map(|(index, event)| MidiEvent {
            id: format!("{clip_id}-ev{index}"),
            at_seconds: event.at_seconds.max(0.0),
            channel: event.channel.filter(|channel| *channel != track_channel),
            kind: event.kind.clone(),
        })
        .collect();
    MidiClip {
        origin: None,
        id: clip_id,
        track_id: track_id.to_string(),
        timeline_start_seconds: insert_at_seconds + item.position_seconds.max(0.0),
        name: item.name.clone(),
        events,
        color: None,
        lead: None,
    }
}

fn normalize_external_source_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase()
}

fn unique_song_entity_id(prefix: &str, seed: &str, used: &mut HashSet<String>) -> String {
    let slug_seed = slugify(seed);
    let base = if slug_seed.is_empty() {
        "item"
    } else {
        &slug_seed
    };
    let mut index = 0_u32;
    loop {
        let candidate = if index == 0 {
            format!("{prefix}_{base}")
        } else {
            format!("{prefix}_{base}_{index}")
        };
        if used.insert(candidate.clone()) {
            return candidate;
        }
        index += 1;
    }
}

fn upsert_imported_tempo_marker(song: &mut Song, start_seconds: f64, bpm: f64) {
    let start_seconds = start_seconds.max(0.0);
    if let Some(existing_marker) = song
        .tempo_markers
        .iter_mut()
        .find(|marker| (marker.start_seconds - start_seconds).abs() <= 0.0001)
    {
        existing_marker.bpm = bpm;
        return;
    }

    song.tempo_markers.push(TempoMarker {
        id: format!("tempo_marker_import_{}", timestamp_suffix()),
        start_seconds,
        bpm,
        ramp: false,
        source_bpm: None,
    });
    song.tempo_markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

fn upsert_imported_time_signature_marker(song: &mut Song, start_seconds: f64, signature: &str) {
    let start_seconds = start_seconds.max(0.0);

    if start_seconds <= 0.0001 {
        song.time_signature = signature.to_string();
        return;
    }

    if let Some(existing_marker) = song
        .time_signature_markers
        .iter_mut()
        .find(|marker| (marker.start_seconds - start_seconds).abs() <= 0.0001)
    {
        existing_marker.signature = signature.to_string();
        return;
    }

    song.time_signature_markers.push(TimeSignatureMarker {
        id: format!("time_signature_marker_import_{}", timestamp_suffix()),
        start_seconds,
        signature: signature.to_string(),
    });
    song.time_signature_markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

fn append_imported_section_marker(song: &mut Song, start_seconds: f64, name: &str) {
    let start_seconds = start_seconds.max(0.0);
    if song
        .section_markers
        .iter()
        .any(|marker| (marker.start_seconds - start_seconds).abs() <= 0.0001)
    {
        return;
    }

    let (kind, variant) = libretracks_analysis::guide_text::parse_marker_label(name)
        .and_then(|label| {
            serde_json::from_value::<MarkerKind>(serde_json::Value::String(label.kind.into()))
                .ok()
                .map(|kind| (kind, label.variant))
        })
        .unwrap_or((MarkerKind::Custom, None));

    song.section_markers.push(Marker { owner_region_id: None,
        id: format!("marker_import_{}", timestamp_suffix()),
        name: name.trim().to_string(),
        start_seconds,
        digit: None,
        kind,
        variant,
        color: None,
        category_override: None,
        cue_name: None,
    });
}

fn normalize_imported_section_markers(markers: &mut Vec<Marker>) {
    markers.sort_by(|left, right| {
        left.start_seconds
            .partial_cmp(&right.start_seconds)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut deduped = Vec::<Marker>::new();
    for marker in markers.drain(..) {
        if deduped
            .iter()
            .any(|existing| (existing.start_seconds - marker.start_seconds).abs() <= 0.0001)
        {
            continue;
        }
        deduped.push(marker);
    }

    *markers = deduped;
}

fn ensure_unique_imported_song_entity_ids(song: &mut Song) {
    let mut used = HashSet::<String>::new();

    used.insert(song.id.clone());
    for track in &song.tracks {
        used.insert(track.id.clone());
    }
    for clip in &song.clips {
        used.insert(clip.id.clone());
    }

    // A generated id must not take the one a LATER marker already has: that
    // marker (possibly another song's, with its lyrics linked to it) would then
    // be the one renamed.
    let mut reserved = used.clone();
    reserved.extend(song.section_markers.iter().map(|marker| marker.id.clone()));
    for marker in &mut song.section_markers {
        if marker.id.trim().is_empty() || !used.insert(marker.id.clone()) {
            marker.id = unique_song_entity_id("marker_import", &marker.name, &mut reserved);
            used.insert(marker.id.clone());
        }
    }

    for region in &mut song.regions {
        if region.id.trim().is_empty() || !used.insert(region.id.clone()) {
            region.id = unique_song_entity_id("region_import", &region.name, &mut used);
        }
    }

    for marker in &mut song.tempo_markers {
        if marker.id.trim().is_empty() || !used.insert(marker.id.clone()) {
            marker.id = unique_song_entity_id(
                "tempo_marker_import",
                &format!("{:.3}", marker.start_seconds),
                &mut used,
            );
        }
    }

    for marker in &mut song.time_signature_markers {
        if marker.id.trim().is_empty() || !used.insert(marker.id.clone()) {
            marker.id =
                unique_song_entity_id("time_signature_marker_import", &marker.signature, &mut used);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{append_imported_section_marker, parse_external_project};
    use libretracks_core::{MarkerCategory, MarkerKind, Song, TrackKind};
    use std::fs;

    #[test]
    fn imported_labels_preserve_names_and_positions_with_semantic_kinds() {
        let mut song: Song = serde_json::from_value(serde_json::json!({
            "id": "import-test", "title": "Import", "durationSeconds": 60.0,
            "tracks": [], "clips": [], "sectionMarkers": []
        }))
        .expect("empty song");
        for (position, name) in [
            (12.0, "  Estrofa 2  "),
            (16.0, "Drums In"),
            (20.0, "Lighting cue"),
        ] {
            append_imported_section_marker(&mut song, position, name);
        }

        assert_eq!(song.section_markers.len(), 3);
        for (marker, (position, name, kind, variant, category)) in
            song.section_markers.iter().zip([
                (
                    12.0,
                    "Estrofa 2",
                    MarkerKind::Verse,
                    Some(2),
                    MarkerCategory::Section,
                ),
                (
                    16.0,
                    "Drums In",
                    MarkerKind::DrumsIn,
                    None,
                    MarkerCategory::Cue,
                ),
                (
                    20.0,
                    "Lighting cue",
                    MarkerKind::Custom,
                    None,
                    MarkerCategory::Section,
                ),
            ])
        {
            assert_eq!(marker.name, name);
            assert_eq!(marker.start_seconds, position);
            assert_eq!(marker.kind, kind);
            assert_eq!(marker.variant, variant);
            assert_eq!(marker.category(), category);
            assert_eq!(marker.category_override, None);
        }
    }

    fn write_als(dir: &std::path::Path, relative_audio: &str) -> String {
        let project_path = dir.join("song.als");
        let als = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<Ableton><LiveSet><Tracks><AudioTrack>
    <Name><EffectiveName Value="Bass"/></Name>
    <DeviceChain><MainSequencer><Sample><ArrangerAutomation><Events>
        <AudioClip>
            <CurrentStart Value="0"/>
            <CurrentEnd Value="8"/>
            <SampleRef><FileRef><RelativePath Value="{relative_audio}"/></FileRef></SampleRef>
        </AudioClip>
    </Events></ArrangerAutomation></Sample></MainSequencer></DeviceChain>
</AudioTrack></Tracks></LiveSet></Ableton>
"#
        );
        fs::write(&project_path, als).expect("write als");
        project_path.to_string_lossy().to_string()
    }

    #[test]
    fn rejects_a_project_whose_audio_is_all_missing() {
        // The bootstrap `import-session-…` is only created after this passes, so
        // rejecting here is what keeps a failed import from leaving an empty
        // session open (it used to fail later with a bare "os error 2").
        let temp = tempfile::tempdir().expect("tempdir");
        let project_path = write_als(temp.path(), "Samples/Bass.wav");

        let error = parse_external_project(&project_path).expect_err("must reject");
        let message = error.to_string();
        assert!(
            message.contains("no se encontró ninguno de los archivos de audio"),
            "unexpected error: {message}"
        );
        assert!(message.contains("Bass.wav"), "should name a file: {message}");
    }

    #[test]
    fn accepts_a_project_with_its_audio_present() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(temp.path().join("Samples")).expect("mkdir");
        fs::write(temp.path().join("Samples").join("Bass.wav"), b"wav").expect("write wav");
        let project_path = write_als(temp.path(), "Samples/Bass.wav");

        let parsed = parse_external_project(&project_path).expect("importable");
        assert_eq!(parsed.tracks.len(), 1);
    }

    #[test]
    fn rejects_an_unsupported_extension_before_anything_else() {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join("song.txt");
        fs::write(&path, b"x").expect("write");
        assert!(parse_external_project(path.to_string_lossy().as_ref()).is_err());
    }

    #[test]
    fn a_midi_only_project_imports_as_midi_tracks_and_clips() {
        let song: Song = serde_json::from_value(serde_json::json!({
            "id": "midi-import", "title": "Vacia", "durationSeconds": 10.0,
            "bpm": 120.0, "timeSignature": "4/4",
            "tracks": [], "clips": [], "sectionMarkers": [], "regions": []
        }))
        .expect("empty song");
        let mut session = crate::state::tests::session_with_song_dir("midi-import", song);
        let temp = tempfile::tempdir().expect("tempdir");
        let project = temp.path().join("letras.rpp");
        fs::write(
            &project,
            "<REAPER_PROJECT 0.1 \"7.0/x64\" 1\n  TEMPO 120 4 4\n  <TRACK\n    NAME \"Letras\"\n    <ITEM\n      POSITION 1.0\n      LENGTH 2.0\n      <SOURCE MIDI\n        HASDATA 1 960 QN\n        E 0 93 3c 64\n        E 480 83 3c 00\n        E 0 c3 02 00\n        E 480 b0 7b 00\n      >\n    >\n  >\n>\n",
        )
        .expect("write rpp");

        let audio = crate::audio::engine::AudioController::default();
        session
            .import_external_project(project.to_str().expect("utf8"), 0.0, &audio)
            .expect("a MIDI-only project imports");

        let song = session.engine.song().expect("song");
        let track = song
            .tracks
            .iter()
            .find(|track| track.name == "Letras")
            .expect("imported track");
        assert_eq!(track.kind, TrackKind::Midi);
        assert_eq!(track.midi_channel, 4);
        assert_eq!(song.midi_clips.len(), 1);
        let clip = &song.midi_clips[0];
        assert_eq!(clip.track_id, track.id);
        assert!((clip.timeline_start_seconds - 1.0).abs() < 1e-6);
        assert_eq!(clip.events.len(), 2);
        // Same channel as the track: no per-event override.
        assert!(clip.events.iter().all(|event| event.channel.is_none()));
    }

    /// An Ableton song whose tempo automation ramps up, with warped stems,
    /// lands as one song with warp and speed points: the audio speeds up like
    /// it does in Ableton, and the tempo lane shows the curve.
    #[test]
    fn an_ableton_tempo_ramp_on_warped_stems_imports_as_speed_points() {
        let song: Song = serde_json::from_value(serde_json::json!({
            "id": "ableton-tempo", "title": "Vacia", "durationSeconds": 10.0,
            "bpm": 120.0, "timeSignature": "4/4",
            "tracks": [], "clips": [], "sectionMarkers": [], "regions": []
        }))
        .expect("empty song");
        let mut session = crate::state::tests::session_with_song_dir("ableton-tempo", song);
        let temp = tempfile::tempdir().expect("tempdir");
        crate::state::tests::write_silent_test_wav(&temp.path().join("Bass.wav"), 20);
        let project = temp.path().join("song.als");
        fs::write(
            &project,
            r#"<?xml version="1.0" encoding="utf-8"?>
<Ableton MajorVersion="5" Creator="Ableton Live 11.3"><LiveSet>
  <Tracks><AudioTrack><Name><EffectiveName Value="Bass" /></Name>
    <DeviceChain><MainSequencer><Sample><ArrangerAutomation><Events>
      <AudioClip Time="0">
        <CurrentStart Value="0" /><CurrentEnd Value="32" />
        <Loop><LoopStart Value="0" /><LoopEnd Value="32" /><StartRelative Value="0" /><LoopOn Value="false" /></Loop>
        <WarpMarkers><WarpMarker Id="0" SecTime="0" BeatTime="0" /><WarpMarker Id="1" SecTime="16" BeatTime="32" /></WarpMarkers>
        <SampleRef><FileRef><Name Value="Bass.wav" /></FileRef></SampleRef>
        <IsWarped Value="true" />
      </AudioClip>
    </Events></ArrangerAutomation></Sample></MainSequencer></DeviceChain>
  </AudioTrack></Tracks>
  <MasterTrack>
    <AutomationEnvelopes><Envelopes>
      <AutomationEnvelope Id="0"><EnvelopeTarget><PointeeId Value="8" /></EnvelopeTarget>
        <Automation><Events>
          <FloatEvent Id="1" Time="-63072000" Value="120" />
          <FloatEvent Id="2" Time="16" Value="120" />
          <FloatEvent Id="3" Time="16" Value="150" />
        </Events></Automation></AutomationEnvelope>
    </Envelopes></AutomationEnvelopes>
    <DeviceChain><Mixer>
      <Tempo><Manual Value="120" /><AutomationTarget Id="8"><LockEnvelope Value="0" /></AutomationTarget></Tempo>
    </Mixer></DeviceChain>
  </MasterTrack>
</LiveSet></Ableton>"#,
        )
        .expect("write als");

        let audio = crate::audio::engine::AudioController::default();
        session
            .import_external_project(project.to_str().expect("utf8"), 0.0, &audio)
            .expect("the Ableton project imports");

        let song = session.engine.song().expect("song");
        let region = &song.regions[0];
        assert!(region.warp_enabled, "warped stems follow the tempo");
        assert_eq!(region.warp_source_bpm, Some(120.0));
        let speed = song
            .tempo_markers
            .iter()
            .find(|marker| marker.source_bpm.is_some())
            .expect("a speed point");
        assert!((speed.start_seconds - 8.0).abs() < 1e-6, "{}", speed.start_seconds);
        assert!((speed.bpm - 150.0).abs() < 1e-6);
        // From the change on the audio plays faster: the 8 recorded seconds
        // after it take 8 * 120 / 150 = 6.4 s.
        let view_end = libretracks_core::warp_timeline_seconds_at(song, 16.0);
        assert!((view_end - 14.4).abs() < 1e-3, "{view_end}");
    }
}
