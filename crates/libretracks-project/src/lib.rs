//! Persistencia y operaciones de proyecto.

pub mod cover;
pub mod crossfade_book;
pub mod cue_library;
pub mod eq_presets;
pub mod rhythm_library;
pub mod rhythm_package;
mod asset_path;
mod collect_files;
mod atomic_write;
mod disk_space;
pub use disk_space::{
    ensure_file_fits_volume, ensure_free_space, free_space_bytes, is_disk_full, max_file_size_bytes,
};
mod importer;
mod package;
mod prepared_audio;
pub mod reference;
mod session_package;
mod session_sample_rate;
mod song_store;
mod waveform;

pub use atomic_write::write_file_atomically;
pub use collect_files::{
    carry_waveform_to_collected_copy, copy_collect_item, ensure_space_for_collect,
    plan_collect_files, CollectItem, CollectKind, CollectPlan,
};
pub use asset_path::{
    set_asset_identity_resolver, set_asset_path_resolver, AssetIdentityResolver,
    AssetPathResolver,
};
pub use importer::{
    append_wav_files_to_song, import_wav_files_to_library, import_wav_song, read_audio_metadata,
    read_wav_metadata, AppendWavFilesResult, AudioMetadata, ImportLibraryAssetsResult,
    ImportOperationMetrics, ImportedAudioFile, ImportedLibraryAsset, ImportedSong,
    ProjectImportRequest, SkippedImportFile, WavMetadata,
};
pub use package::{
    export_region_as_package, extract_song_package, extract_song_package_from_reader,
    import_song_package, merge_extracted_song_package, ExtractedSongPackage,
    PackageLibraryAssetEntry, SongImportTrackMode, SongPackageExport, SongPackageImportResult,
    StagedPackageAudio,
    export_region_as_package_with_options, export_region_as_package_with_progress,
    export_region_as_package_with_reference,
    extract_song_package_from_reader_with_options,
    PackageVideoEntry, video_clips_in_region,
};
pub use prepared_audio::{prepare_audio_to_wav, prepared_relative_path, PreparedAudioInfo};
pub use session_package::{
    audio_folder_for_seconds, export_session_as_package_with_audio, sanitize_audio_folder_name,
    SessionPackageAudio,
    export_session_as_package, extract_session_package, extract_session_package_from_reader,
    ExtractedSessionPackage,
    export_session_as_package_with_options, export_session_as_package_with_reference, extract_session_package_from_reader_with_options,
    package_video_payload, session_video_payload, ExtractOptions, PackageVideoPayload,
    SessionPackageExport, SidecarFile,
};
pub use session_sample_rate::{
    plan_sample_rate, profile_sample_rates, read_sample_rate, SampleRatePlan,
    SessionSampleRateProfile,
};
pub use crossfade_book::{CrossfadeBook, CrossfadeJunction, CrossfadeRecovery};
pub use song_store::{
    create_song_folder, load_song, load_song_from_file, load_song_from_file_with_recovery, save_song, save_song_to_file,
    serialize_song_document, song_file_path, ProjectError, SONG_FILE_NAME,
};
pub use waveform::{
    analyze_wav_file, downsample_peaks_over_span, generate_waveform_summary,
    global_waveform_file_path, is_waveform_fresh, load_global_waveform,
    load_or_generate_global_waveform, load_waveform_summary, waveform_file_path,
    waveform_summary_from_channel_peaks, waveform_summary_from_peaks, write_global_waveform,
    write_waveform_summary, AnalyzedWav, SeekIndexEntry, SpannedPeaks, WaveformLod,
    WaveformSummary,
};

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use hound::{SampleFormat, WavSpec, WavWriter};
    use libretracks_core::{Clip, Marker, MarkerKind, Song, SongRegion, Track, TrackKind};
    use tempfile::tempdir;

    use crate::{
        analyze_wav_file, append_wav_files_to_song, create_song_folder,
        import_wav_files_to_library, import_wav_song, load_song, load_waveform_summary,
        read_wav_metadata, save_song, song_file_path, waveform_file_path, ProjectError,
        ProjectImportRequest,
    };

    fn demo_song() -> Song {
        Song {
            id: "song_001".into(),
            title: "Digno y Santo".into(),
            artist: Some("Ejemplo".into()),
            key: Some("D".into()),
            bpm: 72.0,
            time_signature: "4/4".into(),
            duration_seconds: 240.0,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            regions: vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
                drum_loop: None,
                lyrics: None,
                key_changes: Vec::new(),
                id: "region_intro".into(),
                name: "Cancion".into(),
                start_seconds: 0.0,
                end_seconds: 240.0,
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
            tracks: vec![Track {
                eq: None,
                id: "track_click".into(),
                name: "Click".into(),
                kind: TrackKind::Audio,
                parent_track_id: None,
                volume: 1.0,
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
            }],
            clips: vec![Clip { owner_region_id: None,
                id: "clip_click".into(),
                track_id: "track_click".into(),
                file_path: "audio/click.wav".into(),
                timeline_start_seconds: 0.0,
                source_start_seconds: 0.0,
                duration_seconds: 240.0,
                gain: 1.0,
                fade_in_seconds: None,
                fade_out_seconds: None,
                fade_in_curve: None,
                fade_out_curve: None,
                color: None,
            }],
            midi_clips: vec![],
            video_clips: vec![],
            section_markers: vec![Marker { owner_region_id: None,
                id: "section_intro".into(),
                name: "Intro".into(),
                start_seconds: 0.0,
                digit: Some(1),
                kind: MarkerKind::Custom,
                variant: None,
                color: None,
                category_override: None,
                cue_name: None,
            }],
        }
    }

    #[test]
    fn creates_song_folder_layout() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "digno-y-santo").expect("folder should be created");

        assert!(song_dir.exists());
        assert!(!song_dir.join("audio").exists());
        assert!(song_dir.join("cache").exists());
        assert!(song_dir.join("cache").join("waveforms").exists());
    }

    #[test]
    fn saves_and_loads_song_roundtrip() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "digno-y-santo").expect("folder should be created");
        let song = demo_song();

        save_song(&song_dir, &song).expect("song should save");
        let loaded = load_song(&song_dir).expect("song should load");

        assert_eq!(loaded, song);
    }

    #[test]
    fn saves_json_with_version_and_camel_case_fields() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "digno-y-santo").expect("folder should be created");

        save_song(&song_dir, &demo_song()).expect("song should save");

        let json = fs::read_to_string(song_file_path(&song_dir)).expect("song file should exist");
        // No video in the demo song, so it stays v7 for 1.12.x to open.
        assert!(json.contains("\"version\": 7"));
        assert!(json.contains("\"timeSignature\""));
        assert!(json.contains("\"regions\""));
        assert!(json.contains("\"timelineStartSeconds\""));
        assert!(json.contains("\"sectionMarkers\""));
    }

    #[test]
    fn roundtrips_region_and_track_transpose_defaults() {
        let song = demo_song();
        let json = serde_json::to_string(&song).expect("song should serialize");
        let loaded: Song = serde_json::from_str(&json).expect("song should deserialize");

        assert_eq!(loaded.regions[0].transpose_semitones, 0);
        assert!(loaded.tracks[0].transpose_enabled);
    }

    #[test]
    fn rejects_invalid_song_before_writing() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "digno-y-santo").expect("folder should be created");
        let mut song = demo_song();
        song.title.clear();

        let error = save_song(&song_dir, &song).expect_err("invalid song should fail");

        match error {
            ProjectError::InvalidSong(_) => {}
            other => panic!("unexpected error: {other}"),
        }
    }

    fn write_test_wav(path: &Path, sample_rate: u32, channels: u16, duration_seconds: u32) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("wav parent dir should exist");
        }
        let spec = WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };

        let mut writer = WavWriter::create(path, spec).expect("wav should be created");
        let total_frames = sample_rate * duration_seconds;

        for _ in 0..total_frames {
            for _ in 0..channels {
                writer
                    .write_sample(0_i16)
                    .expect("sample should be written");
            }
        }

        writer.finalize().expect("wav should finalize");
    }

    fn write_float_test_wav(path: &Path, sample_rate: u32, channels: u16, duration_seconds: u32) {
        let spec = WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };

        let mut writer = WavWriter::create(path, spec).expect("wav should be created");
        let total_frames = sample_rate * duration_seconds;

        for frame in 0..total_frames {
            let sample = if frame % 2 == 0 { 0.5_f32 } else { -0.25_f32 };
            for _ in 0..channels {
                writer
                    .write_sample(sample)
                    .expect("sample should be written");
            }
        }

        writer.finalize().expect("wav should finalize");
    }

    fn write_split_stereo_test_wav(path: &Path, sample_rate: u32, duration_seconds: u32) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("wav parent dir should exist");
        }
        let spec = WavSpec {
            channels: 2,
            sample_rate,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };

        let mut writer = WavWriter::create(path, spec).expect("wav should be created");
        let total_frames = sample_rate * duration_seconds;

        for frame in 0..total_frames {
            let left = if frame % 2 == 0 { 0.8_f32 } else { -0.8_f32 };
            let right = if frame % 2 == 0 { 0.25_f32 } else { -0.25_f32 };
            writer.write_sample(left).expect("left sample should write");
            writer
                .write_sample(right)
                .expect("right sample should write");
        }

        writer.finalize().expect("wav should finalize");
    }

    fn write_click_test_wav(
        path: &Path,
        sample_rate: u32,
        channels: u16,
        duration_seconds: u32,
        bpm: f64,
    ) {
        let spec = WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };

        let mut writer = WavWriter::create(path, spec).expect("wav should be created");
        let total_frames = sample_rate * duration_seconds;
        let frames_per_beat = ((f64::from(sample_rate) * 60.0) / bpm).round() as u32;
        let click_frames = (sample_rate / 80).max(1);

        for frame in 0..total_frames {
            let sample = if frame % frames_per_beat < click_frames {
                i16::MAX / 2
            } else {
                0_i16
            };
            for _ in 0..channels {
                writer
                    .write_sample(sample)
                    .expect("sample should be written");
            }
        }

        writer.finalize().expect("wav should finalize");
    }

    #[test]
    fn reads_wav_metadata_and_duration() {
        let root = tempdir().expect("temp dir should exist");
        let wav_path = root.path().join("drums.wav");
        write_test_wav(&wav_path, 48_000, 2, 2);

        let metadata = read_wav_metadata(&wav_path).expect("metadata should be readable");

        assert_eq!(metadata.channels, 2);
        assert_eq!(metadata.sample_rate, 48_000);
        assert!((metadata.duration_seconds - 2.0).abs() < 0.001);
    }

    #[test]
    fn imports_wav_files_and_creates_song_structure() {
        let root = tempdir().expect("temp dir should exist");
        let imports_dir = root.path().join("imports");
        fs::create_dir_all(&imports_dir).expect("imports dir should exist");

        let drums_path = imports_dir.join("drums.wav");
        let bass_path = imports_dir.join("bass.wav");
        write_test_wav(&drums_path, 44_100, 2, 3);
        write_test_wav(&bass_path, 44_100, 1, 2);

        let request = ProjectImportRequest {
            song_id: "song_002".into(),
            title: "Import Demo".into(),
            artist: Some("LibreTracks".into()),
            bpm: Some(120.0),
            key: None,
            time_signature: "4/4".into(),
            wav_files: vec![drums_path.clone(), bass_path.clone()],
        };

        let imported = import_wav_song(root.path(), "import-demo", &request, |_, _| {})
            .expect("wav import should succeed");

        assert_eq!(imported.song.title, "Import Demo");
        assert_eq!(imported.song.tracks.len(), 2);
        assert_eq!(imported.song.clips.len(), 2);
        assert!(imported.song.section_markers.is_empty());
        assert!((imported.song.duration_seconds - 3.0).abs() < 0.001);
        assert_eq!(
            imported.song.clips[0].file_path,
            drums_path
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        );
        assert_eq!(
            imported.song.clips[1].file_path,
            bass_path
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        );
        let drums_reader = hound::WavReader::open(&drums_path).expect("drums wav should open");
        let drums_spec = drums_reader.spec();
        assert_eq!(drums_spec.sample_rate, 44_100);
        assert_eq!(drums_spec.bits_per_sample, 16);
        assert_eq!(drums_spec.sample_format, SampleFormat::Int);
        assert_eq!(drums_spec.channels, 2);

        let bass_metadata = read_wav_metadata(&bass_path).expect("bass metadata should load");
        assert_eq!(bass_metadata.sample_rate, 44_100);
        assert_eq!(bass_metadata.channels, 1);
        assert!((bass_metadata.duration_seconds - 2.0).abs() < 0.01);

        let loaded = load_song(&imported.song_dir).expect("imported song should load");
        assert_eq!(loaded.tracks.len(), 2);
        assert_eq!(loaded.clips[0].timeline_start_seconds, 0.0);
    }

    #[test]
    fn imports_detected_tempo_and_prioritizes_click_like_file_names() {
        let root = tempdir().expect("temp dir should exist");
        let imports_dir = root.path().join("imports");
        fs::create_dir_all(&imports_dir).expect("imports dir should exist");

        let click_path = imports_dir.join("guide-click.wav");
        let drums_path = imports_dir.join("drums.wav");
        write_click_test_wav(&click_path, 44_100, 1, 8, 120.0);
        write_click_test_wav(&drums_path, 44_100, 1, 8, 90.0);

        let request = ProjectImportRequest {
            song_id: "song_004".into(),
            title: "Detected Tempo Demo".into(),
            artist: None,
            bpm: None,
            key: None,
            time_signature: "4/4".into(),
            wav_files: vec![drums_path, click_path],
        };

        let imported = import_wav_song(root.path(), "detected-tempo-demo", &request, |_, _| {})
            .expect("import should work");

        assert_eq!(imported.song.regions.len(), 1);
        assert!((imported.song.bpm - 120.0).abs() < 2.0);
        assert_eq!(imported.song.time_signature, "4/4");
    }

    #[test]
    fn analyzes_float_stereo_wav_without_buffering_the_full_file_shape() {
        let root = tempdir().expect("temp dir should exist");
        let wav_path = root.path().join("pads.wav");
        write_float_test_wav(&wav_path, 48_000, 2, 2);

        let analysis = analyze_wav_file(&wav_path).expect("analysis should succeed");

        assert_eq!(analysis.channels, 2);
        assert_eq!(analysis.sample_rate, 48_000);
        assert!((analysis.duration_seconds - 2.0).abs() < 0.001);
        let base_lod = analysis
            .waveform
            .primary_lod()
            .expect("analysis waveform lod should exist");
        assert_eq!(base_lod.min_peaks.len(), base_lod.max_peaks.len());
        assert_eq!(base_lod.resolution_frames, 256);
        assert!(analysis.waveform.lods.len() >= 3);
    }

    #[test]
    fn analyzes_and_roundtrips_stereo_waveform_channels_separately() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "split-stereo").expect("song dir should exist");
        let wav_path = song_dir.join("audio").join("split.wav");
        write_split_stereo_test_wav(&wav_path, 48_000, 1);

        let summary = crate::generate_waveform_summary(&song_dir, "audio/split.wav")
            .expect("waveform should generate");
        let loaded =
            load_waveform_summary(&song_dir, "audio/split.wav").expect("waveform should load");

        assert_eq!(summary, loaded);
        let base_lod = loaded.primary_lod().expect("base lod should exist");
        assert_eq!(base_lod.min_peaks.len(), base_lod.min_peaks_right.len());
        assert_eq!(base_lod.max_peaks.len(), base_lod.max_peaks_right.len());
        assert!(base_lod.max_peaks.iter().any(|peak| *peak > 0.7));
        assert!(base_lod.max_peaks_right.iter().any(|peak| *peak < 0.3));
    }

    #[test]
    fn load_waveform_summary_rejects_invalid_cache_instead_of_regenerating_inside_the_reader() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir = create_song_folder(root.path(), "invalid-waveform-cache")
            .expect("song dir should exist");
        let wav_path = song_dir.join("audio").join("click.wav");
        write_test_wav(&wav_path, 44_100, 2, 1);

        let cache_path = waveform_file_path(&song_dir, "audio/click.wav");
        fs::create_dir_all(cache_path.parent().expect("cache parent"))
            .expect("cache dir should be created");
        fs::write(&cache_path, b"not-a-valid-waveform-cache")
            .expect("invalid waveform should be written");

        let error = load_waveform_summary(&song_dir, "audio/click.wav")
            .expect_err("invalid waveform should fail");
        assert!(matches!(error, ProjectError::InvalidWaveformSummary(_)));
    }

    #[test]
    fn one_unreadable_file_does_not_cost_the_rest_of_the_import() {
        let root = tempdir().expect("temp dir should exist");
        let good_one = root.path().join("voz.wav");
        let good_two = root.path().join("bateria.wav");
        write_test_wav(&good_one, 44_100, 2, 1);
        write_test_wav(&good_two, 44_100, 2, 1);
        // Sits BETWEEN the two good files on purpose: the analysis runs in
        // parallel and reorders by index, so a middle failure is what catches a
        // batch that gives up early or pairs results with the wrong input.
        let unreadable = root.path().join("roto.ogg");
        fs::write(&unreadable, b"not audio at all").expect("fixture should be written");

        let result = import_wav_files_to_library(
            root.path(),
            &[good_one.clone(), unreadable.clone(), good_two.clone()],
            |_, _| {},
        )
        .expect("the readable files should still import");

        let imported: Vec<_> = result
            .assets
            .iter()
            .map(|asset| asset.source_path.file_name().expect("file name").to_owned())
            .collect();
        assert_eq!(imported, vec!["voz.wav", "bateria.wav"]);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(
            result.skipped[0].source_path.file_name(),
            unreadable.file_name()
        );
        assert!(
            result.skipped[0].reason.contains("unsupported audio format"),
            "the reason must say why: {}",
            result.skipped[0].reason
        );
    }

    #[test]
    fn an_import_where_nothing_is_readable_is_still_an_error() {
        let root = tempdir().expect("temp dir should exist");
        let unreadable = root.path().join("roto.ogg");
        fs::write(&unreadable, b"not audio at all").expect("fixture should be written");

        let error = import_wav_files_to_library(root.path(), &[unreadable], |_, _| {})
            .expect_err("an import that read nothing must fail");
        assert!(matches!(error, ProjectError::UnsupportedAudioFormat { .. }));
    }

    #[test]
    fn rejects_non_wav_imports() {
        let root = tempdir().expect("temp dir should exist");
        let text_path = root.path().join("notes.txt");
        fs::write(&text_path, "not audio").expect("fixture should be written");

        let request = ProjectImportRequest {
            song_id: "song_003".into(),
            title: "Bad Import".into(),
            artist: None,
            bpm: Some(100.0),
            key: None,
            time_signature: "4/4".into(),
            wav_files: vec![text_path],
        };

        let error = import_wav_song(root.path(), "bad-import", &request, |_, _| {})
            .expect_err("import should fail");

        match error {
            ProjectError::UnsupportedAudioFormat { .. } => {}
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn appends_wav_files_without_replacing_existing_tracks() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "append-demo").expect("song dir should exist");
        let existing_audio_path = song_dir.join("audio").join("click.wav");
        write_test_wav(&existing_audio_path, 44_100, 2, 2);

        // The original fixture had clip.duration=4.0 spanning past
        // region.end=2.0, which the new "clip inside one region" invariant
        // rejects. Pin both to 2.0 so the clip fits and the test still
        // covers the append-without-replace behaviour it was written for.
        let mut song = demo_song();
        song.duration_seconds = 4.0;
        song.regions[0].end_seconds = 2.0;
        song.clips[0].duration_seconds = 2.0;
        save_song(&song_dir, &song).expect("song should save");

        let imports_dir = root.path().join("imports");
        fs::create_dir_all(&imports_dir).expect("imports dir should exist");
        let duplicate_click_path = imports_dir.join("click.wav");
        // Keep the appended clip short enough to fit inside the existing
        // region (ends at 2s). Auto-extending the region to make room for
        // a longer clip lives in step 4.4 of the song-model plan; this
        // test only covers the append-without-replace behaviour, so
        // shorter audio is fine.
        write_test_wav(&duplicate_click_path, 44_100, 2, 1);

        let appended_song =
            append_wav_files_to_song(&song_dir, &song, &[duplicate_click_path.clone()], |_, _| {})
                .expect("append should succeed");

        assert_eq!(appended_song.song.tracks.len(), 2);
        assert_eq!(appended_song.song.clips.len(), 2);
        assert!(appended_song
            .song
            .tracks
            .iter()
            .any(|track| track.id == "track_click"));
        assert!(appended_song
            .song
            .tracks
            .iter()
            .any(|track| track.id == "track_click-1" && track.name == "Click"));
        assert!(appended_song
            .song
            .clips
            .iter()
            .any(|clip| clip.track_id == "track_click-1"
                && clip.file_path
                    == duplicate_click_path
                        .canonicalize()
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")));
        assert!(duplicate_click_path.exists());
        assert!((appended_song.song.duration_seconds - 4.0).abs() < 0.001);
        assert!((appended_song.song.regions[0].end_seconds - 2.0).abs() < 0.001);
    }

    #[test]
    fn imports_wav_files_into_library_without_creating_song_structure() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "library-demo").expect("song dir should exist");
        let imports_dir = root.path().join("imports");
        fs::create_dir_all(&imports_dir).expect("imports dir should exist");

        let click_path = imports_dir.join("click.wav");
        write_test_wav(&click_path, 44_100, 2, 3);

        let imported = import_wav_files_to_library(&song_dir, &[click_path.clone()], |_, _| {})
            .expect("library import should succeed");

        assert_eq!(imported.assets.len(), 1);
        assert_eq!(
            imported.assets[0].imported_relative_path,
            click_path.canonicalize().unwrap()
        );
        assert!((imported.assets[0].duration_seconds - 3.0).abs() < 0.001);
        assert!(click_path.exists());
        assert!(!song_file_path(&song_dir).exists());
    }

    #[test]
    fn rejects_legacy_group_projects_with_a_clear_error() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "legacy-groups").expect("folder should be created");

        fs::write(
            song_file_path(&song_dir),
            r#"{
  "version": 1,
  "id": "legacy",
  "title": "Legacy Song",
  "artist": null,
  "bpm": 120.0,
  "key": null,
  "timeSignature": "4/4",
  "durationSeconds": 10.0,
  "tracks": [
    {
      "id": "track_1",
      "name": "Track 1",
      "groupId": "group_1",
      "volume": 1.0,
      "pan": 0.0,
      "muted": false,
      "solo": false,
      "audioTo": "master"
    }
  ],
  "groups": [
    {
      "id": "group_1",
      "name": "Old Group",
      "volume": 1.0,
      "muted": false,
      "audioTo": "master"
    }
  ],
  "clips": [],
  "sections": []
}"#,
        )
        .expect("legacy song should be written");

        let error = load_song(&song_dir).expect_err("legacy song should be rejected");
        assert!(matches!(error, ProjectError::LegacyGroupFormatUnsupported));
    }

    #[test]
    fn migrates_v2_sections_to_v3_markers_on_load() {
        let root = tempdir().expect("temp dir should exist");
        let song_dir =
            create_song_folder(root.path(), "migrate-v2").expect("folder should be created");

        fs::write(
            song_file_path(&song_dir),
            r#"{
  "version": 2,
  "id": "legacy-song",
  "title": "Legacy Song",
  "artist": null,
  "bpm": 98.0,
  "key": null,
  "timeSignature": "4/4",
  "durationSeconds": 90.0,
  "tracks": [],
  "clips": [],
  "sections": [
    {
      "id": "section_verse",
      "name": "Verse",
      "startSeconds": 32.0,
      "endSeconds": 48.0
    },
    {
      "id": "section_intro",
      "name": "Intro",
      "startSeconds": 8.0,
      "endSeconds": 16.0
    }
  ]
}"#,
        )
        .expect("legacy song should be written");

        let migrated = load_song(&song_dir).expect("legacy song should migrate");

        assert_eq!(migrated.section_markers.len(), 2);
        assert_eq!(migrated.section_markers[0].id, "section_intro");
        assert_eq!(migrated.section_markers[0].start_seconds, 8.0);
        assert_eq!(migrated.section_markers[0].digit, None);
        assert_eq!(migrated.section_markers[1].id, "section_verse");
        assert_eq!(migrated.regions.len(), 1);
        assert_eq!(migrated.bpm, 98.0);
    }
}
