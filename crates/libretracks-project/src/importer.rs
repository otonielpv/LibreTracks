use std::{
    collections::HashSet,
    fs::File,
    path::{Path, PathBuf},
    thread,
    time::Instant,
};

use libretracks_core::{validate_song, Clip, Song, SongRegion, Track, TrackKind};
use rayon::prelude::*;
use symphonia::core::{
    codecs::CODEC_TYPE_NULL, formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions,
    probe::Hint,
};

use crate::{create_song_folder, save_song, ProjectError};

#[derive(Debug, Clone, PartialEq)]
pub struct ProjectImportRequest {
    pub song_id: String,
    pub title: String,
    pub artist: Option<String>,
    pub bpm: Option<f64>,
    pub key: Option<String>,
    pub time_signature: String,
    pub wav_files: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioMetadata {
    pub channels: u16,
    pub sample_rate: u32,
    pub duration_seconds: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportedAudioFile {
    pub source_path: PathBuf,
    pub imported_relative_path: PathBuf,
    pub track_id: String,
    pub clip_id: String,
    pub track_name: String,
    pub duration_seconds: f64,
}

/// A file the import could not read, and why. An import reports these next to
/// what it DID import: one unreadable file used to abort the whole batch, which
/// is the worst outcome when the other twenty-four stems are fine.
#[derive(Debug, Clone, PartialEq)]
pub struct SkippedImportFile {
    pub source_path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportedSong {
    pub song_dir: PathBuf,
    pub song: Song,
    pub imported_files: Vec<ImportedAudioFile>,
    pub skipped: Vec<SkippedImportFile>,
    pub metrics: ImportOperationMetrics,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportedLibraryAsset {
    pub source_path: PathBuf,
    pub imported_relative_path: PathBuf,
    pub duration_seconds: f64,
    pub folder_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportLibraryAssetsResult {
    pub assets: Vec<ImportedLibraryAsset>,
    pub skipped: Vec<SkippedImportFile>,
    pub metrics: ImportOperationMetrics,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppendWavFilesResult {
    pub song: Song,
    pub skipped: Vec<SkippedImportFile>,
    pub metrics: ImportOperationMetrics,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportOperationMetrics {
    pub copy_millis: u128,
    pub wav_analysis_millis: u128,
    pub waveform_write_millis: u128,
    pub song_save_millis: u128,
    pub analysis_workers: usize,
}

pub fn read_audio_metadata(path: impl AsRef<Path>) -> Result<AudioMetadata, ProjectError> {
    let path = path.as_ref();
    let file = File::open(path)?;
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|value| value.to_str()) {
        hint.with_extension(extension);
    }
    let media_source_stream = MediaSourceStream::new(Box::new(file), Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            media_source_stream,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| ProjectError::UnsupportedAudioFormat {
            path: path.to_path_buf(),
        })?;
    let format = probed.format;
    let track = format
        .default_track()
        .or_else(|| {
            format
                .tracks()
                .iter()
                .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
        })
        .ok_or_else(|| ProjectError::UnsupportedAudioFormat {
            path: path.to_path_buf(),
        })?;
    let sample_rate = track.codec_params.sample_rate.ok_or_else(|| {
        ProjectError::AudioDecode(format!("missing sample rate for {}", path.display()))
    })?;
    let channels = track
        .codec_params
        .channels
        .map(|channels| channels.count() as u16)
        .unwrap_or(1)
        .max(1);
    let duration_seconds =
        if let (Some(n_frames), rate) = (track.codec_params.n_frames, sample_rate) {
            n_frames as f64 / f64::from(rate.max(1))
        } else if let Some(tb) = track.codec_params.time_base {
            track
                .codec_params
                .n_frames
                .map(|frames| {
                    tb.calc_time(frames).seconds as f64 + f64::from(tb.calc_time(frames).frac)
                })
                .unwrap_or(0.0)
        } else {
            0.0
        };

    Ok(AudioMetadata {
        channels,
        sample_rate,
        duration_seconds,
    })
}

pub type WavMetadata = AudioMetadata;

pub fn read_wav_metadata(path: impl AsRef<Path>) -> Result<AudioMetadata, ProjectError> {
    read_audio_metadata(path)
}

pub fn import_wav_files_to_library(
    song_dir: impl AsRef<Path>,
    audio_files: &[PathBuf],
    mut on_progress: impl FnMut(u8, String),
) -> Result<ImportLibraryAssetsResult, ProjectError> {
    if audio_files.is_empty() {
        return Err(ProjectError::EmptyImportSet);
    }

    let song_dir = song_dir.as_ref();
    let mut metrics = ImportOperationMetrics::default();
    metrics.copy_millis = 0;
    announce_probe_progress(audio_files, &mut on_progress);
    let planned_files = plan_import_files(audio_files)?;
    let batch = analyze_import_files_in_parallel(song_dir, planned_files)?;
    batch.require_any_readable()?;
    merge_import_metrics(&mut metrics, &batch.metrics);

    let assets = batch
        .analyzed
        .into_iter()
        .map(|file| ImportedLibraryAsset {
            source_path: file.source_path,
            imported_relative_path: file.imported_relative_path,
            duration_seconds: file.metadata.duration_seconds,
            folder_path: None,
        })
        .collect();

    Ok(ImportLibraryAssetsResult {
        assets,
        skipped: batch.skipped,
        metrics,
    })
}

pub fn import_wav_song(
    root: impl AsRef<Path>,
    folder_name: &str,
    request: &ProjectImportRequest,
    mut on_progress: impl FnMut(u8, String),
) -> Result<ImportedSong, ProjectError> {
    if request.wav_files.is_empty() {
        return Err(ProjectError::EmptyImportSet);
    }

    let song_dir = create_song_folder(root, folder_name)?;
    let mut metrics = ImportOperationMetrics::default();
    metrics.copy_millis = 0;
    announce_probe_progress(&request.wav_files, &mut on_progress);
    let planned_files = plan_import_files(&request.wav_files)?;
    let batch = analyze_import_files_in_parallel(&song_dir, planned_files)?;
    batch.require_any_readable()?;
    merge_import_metrics(&mut metrics, &batch.metrics);
    let analyzed_files = batch.analyzed;
    let skipped_files = batch.skipped;

    let mut imported_files = Vec::with_capacity(analyzed_files.len());
    let mut duration_seconds = 0.0_f64;

    for analyzed_file in &analyzed_files {
        duration_seconds = duration_seconds.max(analyzed_file.metadata.duration_seconds);

        let stem = analyzed_file
            .source_path
            .file_stem()
            .and_then(|value| value.to_str())
            .ok_or_else(|| ProjectError::InvalidFileName(analyzed_file.source_path.clone()))?;
        let track_slug = slugify(stem);

        imported_files.push(ImportedAudioFile {
            source_path: analyzed_file.source_path.clone(),
            imported_relative_path: analyzed_file.imported_relative_path.clone(),
            track_id: format!("track_{track_slug}"),
            clip_id: format!("clip_{track_slug}"),
            track_name: humanize_track_name(stem),
            duration_seconds: analyzed_file.metadata.duration_seconds,
        });
    }

    let song = Song {
        id: request.song_id.clone(),
        title: request.title.clone(),
        artist: request.artist.clone(),
        key: request.key.clone(),
        bpm: request.bpm.unwrap_or(120.0),
        time_signature: request.time_signature.clone(),
        duration_seconds,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: format!("region_{}", slugify(&request.title)),
            name: request.title.clone(),
            start_seconds: 0.0,
            end_seconds: duration_seconds,
            transpose_semitones: 0,
            key: request.key.clone(),
            warp_enabled: false,
            warp_source_bpm: None,
            master: libretracks_core::SongMaster::default(),
            compact_column_width_rem: None,
            chart: None,
            cover_image: None,
            voice_guide_count_style: None,
            structure: None,
            pitch_changes: Vec::new(),
            medley: None,
        }],
        tracks: imported_files
            .iter()
            .map(|file| Track {
                eq: None,
                id: file.track_id.clone(),
                name: file.track_name.clone(),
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
            })
            .collect(),
        clips: imported_files
            .iter()
            .map(|file| Clip { owner_region_id: None,
                id: file.clip_id.clone(),
                track_id: file.track_id.clone(),
                file_path: file.source_path.to_string_lossy().replace('\\', "/"),
                timeline_start_seconds: 0.0,
                source_start_seconds: 0.0,
                duration_seconds: file.duration_seconds,
                gain: 1.0,
                fade_in_seconds: None,
                fade_out_seconds: None,
                fade_in_curve: None,
                fade_out_curve: None,
                color: None,
            })
            .collect(),
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![],
    };

    validate_song(&song)?;
    let save_started_at = Instant::now();
    save_song(&song_dir, &song)?;
    metrics.song_save_millis = save_started_at.elapsed().as_millis();

    Ok(ImportedSong {
        song_dir,
        song,
        imported_files,
        skipped: skipped_files,
        metrics,
    })
}

pub fn append_wav_files_to_song(
    song_dir: impl AsRef<Path>,
    song: &Song,
    audio_files: &[PathBuf],
    mut on_progress: impl FnMut(u8, String),
) -> Result<AppendWavFilesResult, ProjectError> {
    if audio_files.is_empty() {
        return Err(ProjectError::EmptyImportSet);
    }

    let song_dir = song_dir.as_ref();
    let mut next_song = song.clone();
    let mut used_track_ids: HashSet<String> =
        song.tracks.iter().map(|track| track.id.clone()).collect();
    let mut used_clip_ids: HashSet<String> =
        song.clips.iter().map(|clip| clip.id.clone()).collect();
    let mut metrics = ImportOperationMetrics::default();
    metrics.copy_millis = 0;
    announce_probe_progress(audio_files, &mut on_progress);
    let planned_files = plan_import_files(audio_files)?;
    let batch = analyze_import_files_in_parallel(song_dir, planned_files)?;
    batch.require_any_readable()?;
    merge_import_metrics(&mut metrics, &batch.metrics);
    let skipped_files = batch.skipped;

    for analyzed_file in batch.analyzed {
        let stem = analyzed_file
            .source_path
            .file_stem()
            .and_then(|value| value.to_str())
            .ok_or_else(|| ProjectError::InvalidFileName(analyzed_file.source_path.clone()))?;
        let track_slug = slugify(stem);
        let track_id = unique_entity_id("track", &track_slug, &mut used_track_ids);
        let clip_id = unique_entity_id("clip", &track_slug, &mut used_clip_ids);

        next_song.tracks.push(Track {
            eq: None,
            id: track_id.clone(),
            name: humanize_track_name(stem),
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
        });

        next_song.clips.push(Clip { owner_region_id: None,
            id: clip_id,
            track_id,
            file_path: analyzed_file
                .source_path
                .to_string_lossy()
                .replace('\\', "/"),
            timeline_start_seconds: 0.0,
            source_start_seconds: 0.0,
            duration_seconds: analyzed_file.metadata.duration_seconds,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        });

        let new_duration = next_song
            .duration_seconds
            .max(analyzed_file.metadata.duration_seconds);

        next_song.duration_seconds = new_duration;
    }

    validate_song(&next_song)?;
    Ok(AppendWavFilesResult {
        song: next_song,
        skipped: skipped_files,
        metrics,
    })
}

#[derive(Debug, Clone)]
struct PlannedImportFile {
    index: usize,
    source_path: PathBuf,
    imported_relative_path: PathBuf,
}

#[derive(Debug, Clone)]
struct AnalyzedImportFile {
    index: usize,
    source_path: PathBuf,
    imported_relative_path: PathBuf,
    metadata: AudioMetadata,
}

fn plan_import_files(audio_files: &[PathBuf]) -> Result<Vec<PlannedImportFile>, ProjectError> {
    audio_files
        .iter()
        .enumerate()
        .map(|(index, source_path)| {
            let absolute_path = source_path
                .canonicalize()
                .unwrap_or_else(|_| source_path.clone());
            Ok(PlannedImportFile {
                index,
                source_path: absolute_path.clone(),
                imported_relative_path: absolute_path,
            })
        })
        .collect()
}

fn announce_probe_progress(audio_files: &[PathBuf], on_progress: &mut impl FnMut(u8, String)) {
    let total = audio_files.len().max(1);
    for (index, source_path) in audio_files.iter().enumerate() {
        let file_name = source_path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_else(|| source_path.to_str().unwrap_or("audio"));
        let percent = 10 + (((index + 1) * 20) / total) as u8;
        on_progress(
            percent,
            format!(
                "Analizando archivo {} de {}: {}",
                index + 1,
                total,
                file_name
            ),
        );
    }
}

/// Read every planned file, keeping the ones that work and describing the ones
/// that do not. Nothing in here fails the batch: deciding what to do with an
/// import where NOTHING could be read belongs to the caller, which is the only
/// level that knows whether a song with no audio is worth creating.
fn analyze_import_files_in_parallel(
    _song_dir: &Path,
    planned_files: Vec<PlannedImportFile>,
) -> Result<AnalyzedImportBatch, ProjectError> {
    if planned_files.is_empty() {
        return Ok(AnalyzedImportBatch::default());
    }

    let worker_count = planned_files.len().min(
        thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1),
    );

    let mut metrics = ImportOperationMetrics {
        analysis_workers: worker_count,
        ..ImportOperationMetrics::default()
    };
    let mut analyzed_files = Vec::new();
    let mut skipped_files = Vec::new();
    let mut collected_results = planned_files
        .into_par_iter()
        .map(|next_file| {
            let analysis_started_at = Instant::now();
            let metadata = read_audio_metadata(&next_file.source_path);
            let wav_analysis_millis = analysis_started_at.elapsed().as_millis();
            let waveform_write_millis = 0;

            (
                next_file,
                metadata,
                wav_analysis_millis,
                waveform_write_millis,
            )
        })
        .collect::<Vec<_>>();
    collected_results.sort_by_key(|(planned, _, _, _)| planned.index);

    for (planned_file, metadata, wav_analysis_millis, waveform_write_millis) in collected_results {
        metrics.wav_analysis_millis += wav_analysis_millis;
        metrics.waveform_write_millis += waveform_write_millis;
        match metadata {
            Ok(metadata) => analyzed_files.push(AnalyzedImportFile {
                index: planned_file.index,
                source_path: planned_file.source_path,
                imported_relative_path: planned_file.imported_relative_path,
                metadata,
            }),
            Err(error) => skipped_files.push(SkippedImportFile {
                source_path: planned_file.source_path,
                reason: error.to_string(),
            }),
        }
    }

    analyzed_files.sort_by_key(|file| file.index);
    Ok(AnalyzedImportBatch {
        analyzed: analyzed_files,
        skipped: skipped_files,
        metrics,
    })
}

/// What `analyze_import_files_in_parallel` produced: the readable files, the
/// ones that were left out, and the timing for the whole pass.
#[derive(Debug, Default)]
struct AnalyzedImportBatch {
    analyzed: Vec<AnalyzedImportFile>,
    skipped: Vec<SkippedImportFile>,
    metrics: ImportOperationMetrics,
}

impl AnalyzedImportBatch {
    /// An import that read nothing is a failure, and it has to arrive as the
    /// reason the FIRST file was rejected rather than as an empty success the
    /// user has to notice on their own.
    fn require_any_readable(&self) -> Result<(), ProjectError> {
        if self.analyzed.is_empty() {
            if let Some(first) = self.skipped.first() {
                return Err(ProjectError::UnsupportedAudioFormat {
                    path: first.source_path.clone(),
                });
            }
        }

        Ok(())
    }
}

fn merge_import_metrics(target: &mut ImportOperationMetrics, source: &ImportOperationMetrics) {
    target.copy_millis += source.copy_millis;
    target.wav_analysis_millis += source.wav_analysis_millis;
    target.waveform_write_millis += source.waveform_write_millis;
    target.song_save_millis += source.song_save_millis;
    target.analysis_workers = target.analysis_workers.max(source.analysis_workers);
}

fn unique_entity_id(prefix: &str, slug: &str, used_ids: &mut HashSet<String>) -> String {
    let mut index = 0_u32;

    loop {
        let suffix = if index == 0 {
            String::new()
        } else {
            format!("-{index}")
        };
        let candidate = format!("{prefix}_{slug}{suffix}");

        if used_ids.insert(candidate.clone()) {
            return candidate;
        }

        index += 1;
    }
}

fn slugify(value: &str) -> String {
    let mut slug = String::new();
    let mut last_was_dash = false;

    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
            last_was_dash = false;
        } else if !last_was_dash {
            slug.push('-');
            last_was_dash = true;
        }
    }

    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "audio".to_string()
    } else {
        trimmed.to_string()
    }
}

fn humanize_track_name(value: &str) -> String {
    let words: Vec<String> = value
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = String::new();
                    word.push(first.to_ascii_uppercase());
                    word.push_str(&chars.as_str().to_ascii_lowercase());
                    word
                }
                None => String::new(),
            }
        })
        .collect();

    if words.is_empty() {
        "Audio".to_string()
    } else {
        words.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write_silent_wav(path: &Path, sample_rate: u32, frames: u32) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).expect("create wav");
        for _ in 0..frames {
            writer.write_sample(0_i16).expect("write");
        }
        writer.finalize().expect("finalize");
    }

    #[test]
    fn slugify_lowercases_and_collapses_separators() {
        assert_eq!(slugify("My Cool Track!"), "my-cool-track");
        assert_eq!(slugify("  ---  "), "audio");
        assert_eq!(slugify("Drum_Loop 01"), "drum-loop-01");
    }

    #[test]
    fn humanize_track_name_title_cases_words() {
        assert_eq!(humanize_track_name("my_cool-loop"), "My Cool Loop");
        assert_eq!(humanize_track_name("___"), "Audio");
        assert_eq!(humanize_track_name("BASS"), "Bass");
    }

    #[test]
    fn unique_entity_id_disambiguates_collisions() {
        let mut used = HashSet::new();
        assert_eq!(unique_entity_id("track", "kick", &mut used), "track_kick");
        assert_eq!(unique_entity_id("track", "kick", &mut used), "track_kick-1");
    }

    #[test]
    fn merge_import_metrics_sums_costs_and_takes_max_workers() {
        let mut target = ImportOperationMetrics {
            copy_millis: 5,
            analysis_workers: 2,
            ..ImportOperationMetrics::default()
        };
        let source = ImportOperationMetrics {
            copy_millis: 3,
            wav_analysis_millis: 7,
            analysis_workers: 4,
            ..ImportOperationMetrics::default()
        };
        merge_import_metrics(&mut target, &source);
        assert_eq!(target.copy_millis, 8);
        assert_eq!(target.wav_analysis_millis, 7);
        assert_eq!(target.analysis_workers, 4);
    }

    #[test]
    fn plan_import_files_preserves_order_and_indices() {
        let dir = tempdir().expect("tempdir");
        let a = dir.path().join("a.wav");
        let b = dir.path().join("b.wav");
        write_silent_wav(&a, 8_000, 8_000);
        write_silent_wav(&b, 8_000, 8_000);

        let planned = plan_import_files(&[a.clone(), b.clone()]).expect("plan");
        assert_eq!(planned.len(), 2);
        assert_eq!(planned[0].index, 0);
        assert_eq!(planned[1].index, 1);
    }

    #[test]
    fn read_audio_metadata_reports_duration_and_channels() {
        let dir = tempdir().expect("tempdir");
        let wav = dir.path().join("tone.wav");
        write_silent_wav(&wav, 8_000, 4_000); // 0.5s
        let meta = read_audio_metadata(&wav).expect("metadata");
        assert_eq!(meta.sample_rate, 8_000);
        assert_eq!(meta.channels, 1);
        assert!((meta.duration_seconds - 0.5).abs() < 0.05);
    }

    #[test]
    fn import_wav_song_rejects_an_empty_file_set() {
        let dir = tempdir().expect("tempdir");
        let request = ProjectImportRequest {
            song_id: "s".into(),
            title: "Empty".into(),
            artist: None,
            bpm: None,
            key: None,
            time_signature: "4/4".into(),
            wav_files: vec![],
        };
        let result = import_wav_song(dir.path(), "empty", &request, |_, _| {});
        assert!(matches!(result, Err(ProjectError::EmptyImportSet)));
    }

    #[test]
    fn import_wav_song_builds_a_valid_song_with_tracks_and_clips() {
        let dir = tempdir().expect("tempdir");
        let kick = dir.path().join("Kick Drum.wav");
        let snare = dir.path().join("snare.wav");
        write_silent_wav(&kick, 8_000, 8_000); // 1.0s
        write_silent_wav(&snare, 8_000, 4_000); // 0.5s

        let request = ProjectImportRequest {
            song_id: "song_1".into(),
            title: "My Set".into(),
            artist: Some("Me".into()),
            bpm: Some(128.0),
            key: None,
            time_signature: "4/4".into(),
            wav_files: vec![kick, snare],
        };

        let imported = import_wav_song(dir.path(), "my-set", &request, |_, _| {}).expect("import");

        assert_eq!(imported.song.tracks.len(), 2);
        assert_eq!(imported.song.clips.len(), 2);
        assert_eq!(imported.song.bpm, 128.0);
        // Track name derives from the humanized file stem.
        assert!(imported
            .song
            .tracks
            .iter()
            .any(|track| track.name == "Kick Drum"));
        // Song duration spans the longest clip.
        assert!((imported.song.duration_seconds - 1.0).abs() < 0.05);
        assert!(validate_song(&imported.song).is_ok());
    }
}
