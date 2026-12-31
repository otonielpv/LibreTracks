use std::{fs, path::Path, thread, time::Duration};

use libretracks_audio::{JumpTrigger, PendingMarkerJump, PlaybackState, TransitionType};
use libretracks_core::{
    source_seconds_at_view, validate_song, warp_timeline_seconds_at, Clip, Marker, MarkerKind,
    Song, SongRegion, TempoMarker, TimeSignatureMarker, Track, TrackKind,
};
use libretracks_project::{
    create_song_folder, export_region_as_package, generate_waveform_summary, load_song, save_song,
    save_song_to_file, SONG_FILE_NAME,
};
use tempfile::tempdir;

use crate::audio::automation::AutomationDocument;
use crate::models::view::{musical_position_summary, song_to_view};
use crate::models::LibraryAssetSummary;

use super::automation_runtime::{
    native_region_jump_trigger_view_seconds, scheduled_jump_fade_out_due,
};
use super::{
    build_empty_song, list_library_assets, next_downbeat_after_in_view_timeline,
    place_bundled_audio_and_repoint, plan_audio_settings_change,
    realign_regions_after_warp_tempo_change, reconcile_regions_and_clips, write_library_manifest,
    write_library_manifest_assets, AudioFileImportPayload, AudioFilePathImportPayload,
    ClipMoveRequest, CreateAudioTrackWithClipRequest, CreateClipRequest, DesktopSession,
    TransportClock, WaveformMemoryCache,
};

#[test]
fn immediate_fade_native_jump_lands_after_the_fade() {
    let song = demo_song();
    let pending = PendingMarkerJump {
        target_marker_id: "region_1".into(),
        target_marker_name: "Move Demo".into(),
        target_digit: None,
        trigger: JumpTrigger::Immediate,
        execute_at_seconds: 1.25,
        transition: TransitionType::FadeOut {
            duration_seconds: 0.35,
        },
    };

    assert!((native_region_jump_trigger_view_seconds(&song, &pending) - 1.6).abs() < 1e-9);
}

#[test]
fn delayed_fade_native_jump_keeps_its_musical_trigger() {
    let song = demo_song();
    let pending = PendingMarkerJump {
        target_marker_id: "region_1".into(),
        target_marker_name: "Move Demo".into(),
        target_digit: None,
        trigger: JumpTrigger::AfterBars(2),
        execute_at_seconds: 4.0,
        transition: TransitionType::FadeOut {
            duration_seconds: 0.35,
        },
    };

    assert!((native_region_jump_trigger_view_seconds(&song, &pending) - 4.0).abs() < 1e-9);
}

fn fade_pending(trigger: JumpTrigger, execute_at_seconds: f64, fade: Option<f64>) -> PendingMarkerJump {
    PendingMarkerJump {
        target_marker_id: "region_1".into(),
        target_marker_name: "Move Demo".into(),
        target_digit: None,
        trigger,
        execute_at_seconds,
        transition: match fade {
            Some(duration_seconds) => TransitionType::FadeOut { duration_seconds },
            None => TransitionType::Instant,
        },
    }
}

/// Every programmed trigger with "fade out" must fade on the native path,
/// ending on the jump. Before the fix only the legacy fallback faded, so
/// "next marker + fade out" (and the rest) cut dry in the real app.
#[test]
fn every_programmed_trigger_fades_out_before_its_jump() {
    let triggers = [
        JumpTrigger::NextMarker,
        JumpTrigger::NextSection,
        JumpTrigger::NextCue,
        JumpTrigger::RegionEnd,
        JumpTrigger::AfterBars(2),
        JumpTrigger::AfterBars(4),
    ];
    for trigger in triggers {
        let pending = fade_pending(trigger.clone(), 10.0, Some(2.0));
        assert_eq!(scheduled_jump_fade_out_due(7.0, &pending), None, "{trigger:?} too early");
        let at_window = scheduled_jump_fade_out_due(8.0, &pending).expect("window start");
        assert!((at_window - 2.0).abs() < 1e-9, "{trigger:?} full fade");
        let late = scheduled_jump_fade_out_due(9.5, &pending).expect("inside window");
        assert!((late - 0.5).abs() < 1e-9, "{trigger:?} fade ends on the jump");
        assert_eq!(scheduled_jump_fade_out_due(10.0, &pending), None, "{trigger:?} landed");

        let instant = fade_pending(trigger.clone(), 10.0, None);
        assert_eq!(scheduled_jump_fade_out_due(9.0, &instant), None, "{trigger:?} instant");
    }
}

/// "Immediate" fades from the click, never again from the tick.
#[test]
fn immediate_fade_is_not_restarted_by_the_tick() {
    let pending = fade_pending(JumpTrigger::Immediate, 3.0, Some(2.0));
    assert_eq!(scheduled_jump_fade_out_due(3.0, &pending), None);
}

/// A jump armed closer than its fade (next marker 0.5 s away, 2 s fade)
/// still fades, shortened so it ends on the jump.
#[test]
fn fade_armed_inside_its_window_is_shortened() {
    let pending = fade_pending(JumpTrigger::NextMarker, 1.0, Some(2.0));
    let seconds = scheduled_jump_fade_out_due(0.5, &pending).expect("due");
    assert!((seconds - 0.5).abs() < 1e-9);
}

/// The fade pulls the master down; a jump that never lands must give the
/// level back (cancel, seek, stop), or the song keeps playing in silence.
#[test]
fn abandoned_jump_fade_gives_the_master_back() {
    let mut session = session_with_song_dir("jump-fade-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    session.play(&audio).expect("play");
    session.seek(9.0, &audio).expect("seek near the region end");
    session
        .schedule_region_jump(
            "region_1",
            JumpTrigger::RegionEnd,
            TransitionType::FadeOut {
                duration_seconds: 4.0,
            },
            &audio,
        )
        .expect("schedule");
    session.start_pending_jump_fade_if_due(&audio).expect("tick");
    assert!(session.pending_jump_fade_started, "region end + fade must fade");

    session.cancel_marker_jump(&audio).expect("cancel");
    assert!(!session.pending_jump_fade_started);

    session
        .schedule_region_jump(
            "region_1",
            JumpTrigger::RegionEnd,
            TransitionType::FadeOut {
                duration_seconds: 4.0,
            },
            &audio,
        )
        .expect("schedule again");
    session.start_pending_jump_fade_if_due(&audio).expect("tick");
    assert!(session.pending_jump_fade_started);
    session.seek(1.0, &audio).expect("seek away");
    assert!(!session.pending_jump_fade_started, "seek gives the level back");
    session.start_pending_jump_fade_if_due(&audio).expect("tick");
    assert!(!session.pending_jump_fade_started, "out of the window: no fade");

    session.seek(9.0, &audio).expect("back into the window");
    session.start_pending_jump_fade_if_due(&audio).expect("tick");
    assert!(session.pending_jump_fade_started);
    session.stop(&audio).expect("stop");
    assert!(!session.pending_jump_fade_started, "stop gives the level back");
}

pub(crate) fn demo_song() -> Song {
    Song {
        id: "song_move".into(),
        title: "Move Demo".into(),
        artist: None,
        key: None,
        bpm: 120.0,
        time_signature: "4/4".into(),
        duration_seconds: 12.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: "region_1".into(),
            name: "Move Demo".into(),
            start_seconds: 0.0,
            end_seconds: 12.0,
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
            id: "track_1".into(),
            name: "Track 1".into(),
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
        clips: vec![Clip { owner_region_id: None,
            id: "clip_1".into(),
            track_id: "track_1".into(),
            file_path: "audio/test.wav".into(),
            timeline_start_seconds: 1.0,
            source_start_seconds: 0.0,
            duration_seconds: 4.0,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        }],
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![],
    }
}

fn demo_song_with_section() -> Song {
    let mut song = demo_song();
    song.section_markers.push(Marker { owner_region_id: None,
        id: "section_1".into(),
        name: "Intro".into(),
        start_seconds: 1.0,
        digit: Some(1),
        kind: MarkerKind::Custom,
        variant: None,
        color: None,
        category_override: None,
        cue_name: None,
    });
    song
}

fn demo_song_with_varispeed_region() -> Song {
    let mut song = demo_song();
    song.duration_seconds = 24.0;
    song.regions = vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
        drum_loop: None,
        lyrics: None,
        key_changes: Vec::new(),
        id: "region_varispeed".into(),
        name: "Varispeed".into(),
        start_seconds: 5.0,
        end_seconds: 20.0,
        transpose_semitones: 3,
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
    }];
    // Keep the clip inside the varispeed region ([5, 20]) so the song
    // satisfies the clip-inside-region invariant.
    song.clips[0].timeline_start_seconds = 5.0;
    song.clips[0].duration_seconds = 15.0;
    song
}

#[test]
fn musical_position_summary_uses_time_signature_beat_unit() {
    let mut song = demo_song();
    song.time_signature = "6/8".into();
    song.bpm = 120.0;

    let summary = musical_position_summary(&song, 0.25);

    assert_eq!(summary.bar_number, 1);
    assert_eq!(summary.beat_in_bar, 2);
    assert_eq!(summary.display, "1.2.00");
}

#[test]
fn musical_position_summary_remains_stable_for_long_positions() {
    let song = demo_song();

    let summary = musical_position_summary(&song, 3600.125);

    assert_eq!(summary.bar_number, 1801);
    assert_eq!(summary.beat_in_bar, 1);
    assert_eq!(summary.sub_beat, 25);
    assert_eq!(summary.display, "1801.1.25");
}

#[test]
fn musical_position_summary_uses_tempo_markers_beyond_song_duration() {
    let mut song = demo_song();
    song.duration_seconds = 8.0;
    song.bpm = 120.0;
    song.tempo_markers = vec![TempoMarker {
        id: "tempo_far".into(),
        start_seconds: 12.0,
        bpm: 60.0,
        ramp: false,
        source_bpm: None,
    }];

    let summary = musical_position_summary(&song, 13.0);

    assert_eq!(summary.bar_number, 7);
    assert_eq!(summary.beat_in_bar, 2);
    assert_eq!(summary.sub_beat, 0);
    assert_eq!(summary.display, "7.2.00");
}

#[test]
fn musical_position_summary_restarts_the_bar_at_a_time_signature_marker_off_the_grid() {
    // 120 BPM 4/4: bars of 2 s. A time signature marker at 5 s (mid bar 3)
    // starts bar 4 even with the same meter, as the engine's metronome does.
    // A tempo marker alone keeps the beat phase, like the timeline grid.
    let mut song = demo_song();
    song.bpm = 120.0;
    song.time_signature_markers = vec![TimeSignatureMarker {
        id: "sig_mid_bar".into(),
        start_seconds: 5.0,
        signature: "4/4".into(),
    }];
    assert_eq!(musical_position_summary(&song, 5.0).display, "4.1.00");
    assert_eq!(musical_position_summary(&song, 5.5).display, "4.2.00");

    song.time_signature_markers.clear();
    song.tempo_markers = vec![TempoMarker {
        id: "tempo_mid_bar".into(),
        start_seconds: 5.0,
        bpm: 60.0,
        ramp: false,
        source_bpm: None,
    }];
    assert_eq!(musical_position_summary(&song, 5.0).display, "3.3.00");
}

pub(crate) fn demo_song_with_two_sections() -> Song {
    let mut song = demo_song_with_section();
    song.section_markers.push(Marker { owner_region_id: None,
        id: "section_2".into(),
        name: "Verse".into(),
        start_seconds: 4.0,
        digit: Some(2),
        kind: MarkerKind::Custom,
        variant: None,
        color: None,
        category_override: None,
        cue_name: None,
    });
    song
}

fn demo_song_with_three_sections() -> Song {
    let mut song = demo_song_with_two_sections();
    song.section_markers.push(Marker { owner_region_id: None,
        id: "section_3".into(),
        name: "Bridge".into(),
        start_seconds: 8.0,
        digit: Some(3),
        kind: MarkerKind::Custom,
        variant: None,
        color: None,
        category_override: None,
        cue_name: None,
    });
    song
}

pub(crate) fn demo_song_with_region_changes_and_sections() -> Song {
    let mut song = demo_song();
    song.duration_seconds = 18.0;
    song.regions = vec![
        SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: "region_1".into(),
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
            id: "region_2".into(),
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
            id: "region_3".into(),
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
    ];
    // Keep the clip inside region_1 ([0, 8]) — and small enough that it
    // still fits after the reflow test shrinks region_1 to [0, 6] — so the
    // song satisfies the clip-inside-region invariant. These tests exercise
    // region/marker geometry and jumps, not the clip itself.
    song.clips[0].timeline_start_seconds = 1.0;
    song.clips[0].duration_seconds = 4.0;
    song.section_markers = vec![
        Marker { owner_region_id: None,
            id: "section_1".into(),
            name: "Intro".into(),
            start_seconds: 1.0,
            digit: Some(1),
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        },
        Marker { owner_region_id: None,
            id: "section_2".into(),
            name: "Outro".into(),
            start_seconds: 15.0,
            digit: Some(2),
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        },
    ];
    song
}

fn demo_song_with_folder_track() -> Song {
    let mut song = demo_song();
    song.tracks.insert(
        0,
        Track {
            eq: None,
            id: "folder_1".into(),
            name: "Folder".into(),
            kind: TrackKind::Folder,
            parent_track_id: None,
            volume: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            transpose_enabled: false,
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
    );
    // Make the audio track a child of the folder.
    if let Some(t) = song.tracks.iter_mut().find(|t| t.id == "track_1") {
        t.parent_track_id = Some("folder_1".into());
    }
    song
}

pub(crate) fn write_silent_test_wav(path: &Path, duration_seconds: u32) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("wav parent dir should exist");
    }
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).expect("wav should be created");
    for _ in 0..(44_100 * duration_seconds) {
        writer.write_sample(0_i16).expect("sample should write");
        writer.write_sample(0_i16).expect("sample should write");
    }
    writer.finalize().expect("wav should finalize");
}

pub(crate) fn session_with_song_dir(song_name: &str, song: Song) -> DesktopSession {
    let root = tempdir().expect("temp dir should exist");
    let root_path = root.keep();
    let song_dir = create_song_folder(&root_path, song_name).expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    write_silent_test_wav(&song_dir.join("audio").join("test.wav"), 12);
    save_song(&song_dir, &song).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_file_path = Some(song_dir.join(SONG_FILE_NAME));
    session.song_dir = Some(song_dir);
    session
        .engine
        .load_song(song)
        .expect("song should load into engine");
    session
}

fn hierarchy_song() -> Song {
    Song {
        id: "song_hierarchy".into(),
        title: "Hierarchy Demo".into(),
        artist: None,
        key: None,
        bpm: 120.0,
        time_signature: "4/4".into(),
        duration_seconds: 12.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: "region_1".into(),
            name: "Hierarchy Demo".into(),
            start_seconds: 0.0,
            end_seconds: 12.0,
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
                id: "track_folder_a".into(),
                name: "Folder A".into(),
                kind: TrackKind::Folder,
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
            },
            Track {
                eq: None,
                id: "track_child_a".into(),
                name: "Child A".into(),
                kind: TrackKind::Audio,
                parent_track_id: Some("track_folder_a".into()),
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
            },
            Track {
                eq: None,
                id: "track_folder_b".into(),
                name: "Folder B".into(),
                kind: TrackKind::Folder,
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
            },
            Track {
                eq: None,
                id: "track_child_b".into(),
                name: "Child B".into(),
                kind: TrackKind::Audio,
                parent_track_id: Some("track_folder_b".into()),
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
            },
        ],
        clips: vec![],
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![],
    }
}

#[test]
fn transport_clock_advances_only_while_running() {
    let mut clock = TransportClock::default();
    clock.start_from(1.25);

    thread::sleep(Duration::from_millis(20));
    let running_position = clock.current_position(PlaybackState::Playing);
    assert!(running_position > 1.25);

    clock.pause_at(running_position);
    thread::sleep(Duration::from_millis(20));

    let paused_position = clock.current_position(PlaybackState::Paused);
    assert!((paused_position - running_position).abs() < 0.02);
}

#[test]
fn transport_clock_seek_reanchors_without_accumulating_old_elapsed_time() {
    let mut clock = TransportClock::default();
    clock.start_from(0.5);

    thread::sleep(Duration::from_millis(12));
    let advanced_position = clock.current_position(PlaybackState::Playing);
    assert!(advanced_position > 0.5);

    clock.seek_to(3.0);
    thread::sleep(Duration::from_millis(12));

    let seek_position = clock.current_position(PlaybackState::Paused);
    assert!((seek_position - 3.0).abs() < 0.001);

    clock.start_from(seek_position);
    thread::sleep(Duration::from_millis(12));
    let resumed_position = clock.current_position(PlaybackState::Playing);
    assert!(resumed_position > 3.0);
    assert!(resumed_position < 3.2);
}

#[test]
fn snapshot_exposes_transport_clock_summary_after_immediate_jump() {
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(demo_song_with_section())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .schedule_marker_jump(
            "section_1",
            JumpTrigger::Immediate,
            TransitionType::Instant,
            &audio,
        )
        .expect("immediate jump should execute");

    assert_eq!(snapshot.transport_clock.anchor_position_seconds, 1.0);
    assert_eq!(
        snapshot.transport_clock.last_seek_position_seconds,
        Some(1.0)
    );
    assert_eq!(snapshot.transport_clock.last_start_position_seconds, None);
    assert_eq!(snapshot.transport_clock.last_jump_position_seconds, None);
    assert!(!snapshot.transport_clock.running);
}

#[test]
fn extending_last_region_right_grows_the_song_duration() {
    // Bug: with a single region whose end sits at the song end, dragging the
    // right edge outward did nothing because the song duration capped it.
    // Extending the last region right is allowed and the song must grow to
    // envelop it (otherwise the engine validator rejects "Region outside
    // song"). Contents are NOT moved — only the named span grows.
    let mut session = session_with_song_dir("extend_region", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .update_song_region("region_1", "Move Demo", 0.0, 30.0, &audio)
        .expect("extending the last region right should succeed");

    let song = session.engine.song().expect("song should be loaded");
    let region = song
        .regions
        .iter()
        .find(|region| region.id == "region_1")
        .expect("region should still exist");
    assert_eq!(region.end_seconds, 30.0);
    // The song duration grew to cover the extended region.
    assert_eq!(song.duration_seconds, 30.0);
    // The clip inside was untouched.
    let clip = &song.clips[0];
    assert_eq!(clip.timeline_start_seconds, 1.0);
    assert_eq!(clip.duration_seconds, 4.0);
}

#[test]
fn snapshot_exposes_transport_clock_summary_after_seek() {
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(demo_song())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session.seek(2.75, &audio).expect("seek should succeed");

    assert_eq!(snapshot.position_seconds, 2.75);
    assert_eq!(snapshot.transport_clock.anchor_position_seconds, 2.75);
    assert_eq!(
        snapshot.transport_clock.last_seek_position_seconds,
        Some(2.75)
    );
    assert_eq!(snapshot.transport_clock.last_start_position_seconds, None);
    assert_eq!(snapshot.transport_clock.last_jump_position_seconds, None);
    assert!(!snapshot.transport_clock.running);

    let drift = snapshot
        .last_drift_sample
        .expect("seek should capture drift sample");
    assert_eq!(drift.event, "seek");
    assert_eq!(drift.transport_position_seconds, 2.75);
    assert_eq!(drift.engine_position_seconds, 2.75);
    assert_eq!(drift.transport_minus_engine_seconds, 0.0);
}

#[test]
fn snapshot_reports_seek_position_in_view_seconds_for_varispeed_region() {
    let song = demo_song_with_varispeed_region();
    let expected_source_seconds = source_seconds_at_view(&song, 10.0);
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(song)
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session.seek(10.0, &audio).expect("seek should succeed");

    assert!(
        (session.engine.position_seconds() - expected_source_seconds).abs() < 1e-9,
        "engine should seek source-time"
    );
    assert!(
        (snapshot.position_seconds - 10.0).abs() < 1e-9,
        "snapshot should report view-time"
    );
    assert!(
        (snapshot.transport_clock.anchor_position_seconds - 10.0).abs() < 1e-9,
        "transport clock anchor should report view-time"
    );
    assert!(
        (snapshot
            .transport_clock
            .last_seek_position_seconds
            .expect("seek anchor should be recorded")
            - 10.0)
            .abs()
            < 1e-9
    );
}

#[test]
fn scheduled_jump_snapshot_reports_execute_time_in_view_seconds_for_varispeed_region() {
    let mut song = demo_song_with_varispeed_region();
    song.section_markers.push(Marker { owner_region_id: None,
        id: "section_target".into(),
        name: "Target".into(),
        start_seconds: 18.0,
        digit: Some(1),
        kind: MarkerKind::Custom,
        variant: None,
        color: None,
        category_override: None,
        cue_name: None,
    });
    let expected_execute_seconds = warp_timeline_seconds_at(&song, 18.0);
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(song)
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    session.seek(10.0, &audio).expect("seek should succeed");
    let snapshot = session
        .schedule_marker_jump(
            "section_target",
            JumpTrigger::NextMarker,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    let pending = snapshot
        .pending_marker_jump
        .expect("pending jump should be exposed");
    assert!(
        (pending.execute_at_seconds - expected_execute_seconds).abs() < 1e-9,
        "snapshot pending execute time should be view-time"
    );
}

#[test]
fn transport_timeline_scales_bpm_inside_varispeed_region() {
    let mut song = demo_song_with_varispeed_region();
    song.bpm = 120.0;
    song.regions[0].transpose_semitones = -2;
    let runtime = super::song_with_warped_timeline_for_transport(&song);
    let scale = 2.0_f64.powf(-2.0 / 12.0);
    let start_marker = runtime
        .tempo_markers
        .iter()
        .find(|marker| marker.id == "region_varispeed_varispeed_start")
        .expect("varispeed start tempo marker should be injected");
    let end_marker = runtime
        .tempo_markers
        .iter()
        .find(|marker| marker.id == "region_varispeed_varispeed_end")
        .expect("varispeed end tempo marker should be injected");

    assert!((start_marker.start_seconds - 5.0).abs() < 1e-9);
    assert!((start_marker.bpm - 120.0 * scale).abs() < 1e-9);
    assert!((end_marker.bpm - 120.0).abs() < 1e-9);
    assert!(end_marker.start_seconds > song.regions[0].end_seconds);
}

#[test]
fn transport_timing_song_gives_the_same_musical_position_as_the_full_warp() {
    let mut song = demo_song_with_varispeed_region();
    song.bpm = 120.0;
    song.regions[0].transpose_semitones = -2;
    song.time_signature_markers = vec![TimeSignatureMarker {
        id: "sig_late".into(),
        start_seconds: 9.0,
        signature: "3/4".into(),
    }];
    let full = super::song_with_warped_timeline_for_transport(&song);
    let timing = super::song_timing_for_transport(&song);

    assert!(timing.clips.is_empty() && timing.tracks.is_empty());
    assert_eq!(timing.tempo_markers, full.tempo_markers);
    assert_eq!(timing.time_signature_markers, full.time_signature_markers);
    for tenth in 0..200 {
        let seconds = f64::from(tenth) * 0.1;
        assert_eq!(
            musical_position_summary(&timing, seconds).display,
            musical_position_summary(&full, seconds).display,
            "musical position differs at {seconds} s"
        );
    }
}

#[test]
fn snapshot_after_playing_seek_keeps_visual_clock_running() {
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(demo_song())
        .expect("song should load into engine");
    session.engine.play().expect("engine should enter playback");
    session.engine.seek(3.5).expect("engine seek should work");
    session.transport_clock.seek_while_playing(3.5);

    let snapshot = session.snapshot();

    assert_eq!(snapshot.playback_state, "playing");
    assert!(snapshot.position_seconds >= 3.5);
    assert!(snapshot.position_seconds < 3.55);
    assert_eq!(snapshot.transport_clock.anchor_position_seconds, 3.5);
    assert_eq!(
        snapshot.transport_clock.last_seek_position_seconds,
        Some(3.5)
    );
    assert!(snapshot.transport_clock.running);
}

#[test]
fn pause_freezes_position_after_real_playback() {
    let mut session = session_with_song_dir("pause-freeze-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let playing_snapshot = session.play(&audio).expect("play should succeed");
    assert_eq!(playing_snapshot.playback_state, "playing");

    let drift = playing_snapshot
        .last_drift_sample
        .expect("play should capture drift sample");
    assert_eq!(drift.event, "play");
    assert!(drift.runtime_running);
    assert!(drift.max_observed_delta_seconds < 0.05);

    thread::sleep(Duration::from_millis(35));

    let paused_snapshot = session.pause(&audio).expect("pause should succeed");
    let paused_position = paused_snapshot.position_seconds;

    assert_eq!(paused_snapshot.playback_state, "paused");
    assert!(paused_position > 0.0);
    assert!(!paused_snapshot.transport_clock.running);

    thread::sleep(Duration::from_millis(35));
    let frozen_snapshot = session
        .snapshot_with_sync(&audio)
        .expect("snapshot should keep paused position");

    assert_eq!(frozen_snapshot.playback_state, "paused");
    assert!((frozen_snapshot.position_seconds - paused_position).abs() < 0.01);
}

#[test]
fn play_does_not_synchronously_prepare_missing_audio() {
    let root = tempdir().expect("temp dir should exist");
    let root_path = root.keep();
    let song = demo_song();
    let song_dir =
        create_song_folder(&root_path, "async-play-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &song).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_file_path = Some(song_dir.join(SONG_FILE_NAME));
    session.song_dir = Some(song_dir);
    session
        .engine
        .load_song(song)
        .expect("song should load into engine");
    let audio = crate::audio::engine::AudioController::default();

    let snapshot = session
        .play(&audio)
        .expect("play should not prepare inline");

    assert_eq!(snapshot.playback_state, "playing");
}

#[test]
// Needs the real engine's playhead estimate; the no-link stub reports a
// static snapshot. Runs under `npm run test:native`.
#[cfg_attr(feature = "no-link", ignore = "requires real engine output")]
fn repeated_seeks_while_playing_keep_latest_seek_anchor() {
    let mut session = session_with_song_dir("rapid-seek-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play should succeed");
    thread::sleep(Duration::from_millis(15));
    session
        .seek(2.0, &audio)
        .expect("first seek should succeed");
    let snapshot = session
        .seek(3.5, &audio)
        .expect("second seek should succeed");

    assert_eq!(snapshot.playback_state, "playing");
    assert!(snapshot.position_seconds >= 3.5);
    assert!(snapshot.position_seconds < 3.65);
    assert_eq!(
        snapshot.transport_clock.last_seek_position_seconds,
        Some(3.5)
    );
    assert!(snapshot.transport_clock.running);

    let debug_snapshot = audio
        .debug_snapshot()
        .expect("debug snapshot should succeed");
    assert!(debug_snapshot.command_count >= 4);
    assert_eq!(
        debug_snapshot.playhead.last_start_reason.as_deref(),
        Some("seek")
    );
    assert!(debug_snapshot.playhead.running);
    assert!(
        debug_snapshot
            .playhead
            .estimated_position_seconds
            .unwrap_or_default()
            >= 3.5
    );

    let drift = snapshot
        .last_drift_sample
        .expect("seek should capture drift sample while playing");
    assert_eq!(drift.event, "seek");
    assert!(drift.runtime_running);
    assert!(drift.runtime_estimated_position_seconds.unwrap_or_default() >= 3.5);
}

#[test]
fn move_track_supports_inserting_before_another_track() {
    let mut tracks = hierarchy_song().tracks;

    super::reparent_track(
        &mut tracks,
        "track_folder_b",
        None,
        Some("track_folder_a"),
        None,
    )
    .expect("folder should move before another folder");

    let ordered_ids = tracks
        .iter()
        .map(|track| track.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        ordered_ids,
        vec![
            "track_folder_b",
            "track_child_b",
            "track_folder_a",
            "track_child_a"
        ]
    );
}

#[test]
fn reparent_track_sets_inherit_route_when_entering_new_folder() {
    let mut tracks = hierarchy_song().tracks;
    let folder_b = tracks
        .iter_mut()
        .find(|track| track.id == "track_folder_b")
        .expect("folder should exist");
    folder_b.audio_to = "ext:2-3".to_string();

    super::reparent_track(
        &mut tracks,
        "track_folder_b",
        Some("track_child_a"),
        None,
        Some("track_folder_a"),
    )
    .expect("moving into a folder should succeed");

    let moved = tracks
        .iter()
        .find(|track| track.id == "track_folder_b")
        .expect("moved track should exist");
    assert_eq!(moved.parent_track_id.as_deref(), Some("track_folder_a"));
    assert_eq!(moved.audio_to, "inherit");
}

// Leaving every folder must not keep "inherit": the selector only offers it
// inside a folder and showed the raw word; Master is what the engine plays.
#[test]
fn reparent_track_out_of_every_folder_turns_inherit_into_master() {
    let mut tracks = hierarchy_song().tracks;
    let child_a = tracks
        .iter_mut()
        .find(|track| track.id == "track_child_a")
        .expect("child should exist");
    child_a.audio_to = "inherit".to_string();

    super::reparent_track(&mut tracks, "track_child_a", None, None, None)
        .expect("moving to the top level should succeed");

    let moved = tracks
        .iter()
        .find(|track| track.id == "track_child_a")
        .expect("moved track should exist");
    assert_eq!(moved.parent_track_id, None);
    assert_eq!(moved.audio_to, "master");
}

#[test]
fn deleting_a_top_level_folder_turns_its_inheriting_children_to_master() {
    let mut tracks = hierarchy_song().tracks;
    for track in tracks.iter_mut().filter(|t| t.parent_track_id.as_deref() == Some("track_folder_a")) {
        track.audio_to = "inherit".to_string();
    }

    super::delete_track_and_repair_hierarchy(&mut tracks, "track_folder_a")
        .expect("deleting the folder should succeed");

    let child = tracks
        .iter()
        .find(|track| track.id == "track_child_a")
        .expect("child should survive its folder");
    assert_eq!(child.parent_track_id, None);
    assert_eq!(child.audio_to, "master");
}

#[test]
fn reparent_track_keeps_manual_route_when_reordering_inside_same_folder() {
    let mut tracks = hierarchy_song().tracks;
    let child_a = tracks
        .iter_mut()
        .find(|track| track.id == "track_child_a")
        .expect("child should exist");
    child_a.audio_to = "ext:2-3".to_string();

    super::reparent_track(
        &mut tracks,
        "track_child_a",
        None,
        Some("track_child_b"),
        Some("track_folder_a"),
    )
    .expect("reordering inside same folder should succeed");

    let moved = tracks
        .iter()
        .find(|track| track.id == "track_child_a")
        .expect("moved track should exist");
    assert_eq!(moved.parent_track_id.as_deref(), Some("track_folder_a"));
    assert_eq!(moved.audio_to, "ext:2-3");
}

#[test]
fn song_to_view_preserves_track_ids_and_parent_ids_verbatim() {
    let song = Song {
        id: "song_ids".into(),
        title: "ID Audit".into(),
        artist: None,
        key: None,
        bpm: 120.0,
        time_signature: "4/4".into(),
        duration_seconds: 8.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: "region_1".into(),
            name: "ID Audit".into(),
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
        }],
        tracks: vec![
            Track {
                eq: None,
                id: "folder_main".into(),
                name: "Folder".into(),
                kind: TrackKind::Folder,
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
            },
            Track {
                eq: None,
                id: "track-drums_01".into(),
                name: "Drums".into(),
                kind: TrackKind::Audio,
                parent_track_id: Some("folder_main".into()),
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
            },
        ],
        clips: vec![],
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![],
    };

    let view = song_to_view(
        &song,
        &AutomationDocument::default(),
        &std::collections::HashMap::new(),
        &WaveformMemoryCache::default(),
        7,
        None,
        true,
    );

    assert_eq!(view.tracks[0].id, "folder_main");
    assert_eq!(view.tracks[0].parent_track_id, None);
    assert_eq!(view.tracks[1].id, "track-drums_01");
    assert_eq!(
        view.tracks[1].parent_track_id.as_deref(),
        Some("folder_main")
    );
}

#[test]
// Asserts on real playback drift; the no-link stub does not run audio.
// Runs under `npm run test:native`.
#[cfg_attr(feature = "no-link", ignore = "requires real engine output")]
fn executing_section_jump_reanchors_transport_and_runtime() {
    let mut session = session_with_song_dir("jump-resync-demo", demo_song_with_three_sections());
    let audio = crate::audio::engine::AudioController::default();

    session.seek(3.95, &audio).expect("seek should succeed");
    session.play(&audio).expect("play should succeed");
    session
        .schedule_marker_jump(
            "section_3",
            JumpTrigger::NextMarker,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    thread::sleep(Duration::from_millis(70));
    let snapshot = session
        .snapshot_with_sync(&audio)
        .expect("sync should execute jump");

    assert_eq!(snapshot.playback_state, "playing");
    assert!(snapshot.pending_marker_jump.is_none());
    assert!(snapshot.position_seconds >= 8.0);
    assert!(snapshot.position_seconds < 8.3);
    assert_eq!(
        snapshot
            .current_marker
            .expect("current marker should exist after jump")
            .name,
        "Bridge"
    );
    assert!(
        snapshot
            .transport_clock
            .last_jump_position_seconds
            .unwrap_or_default()
            >= 8.0
    );

    let drift = snapshot
        .last_drift_sample
        .expect("jump should capture drift sample");
    assert_eq!(drift.event, "jump");
    assert!(drift.runtime_running);
    assert!(drift.transport_position_seconds >= 8.0);
    assert!(drift.max_observed_delta_seconds < 0.1);

    let debug_snapshot = audio
        .debug_snapshot()
        .expect("debug snapshot should succeed");
    assert_eq!(
        debug_snapshot.playhead.last_start_reason.as_deref(),
        Some("transport_resync")
    );
}

#[test]
fn playback_continues_after_song_end_is_reached() {
    let mut session = session_with_song_dir("song-end-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session.seek(11.98, &audio).expect("seek should succeed");
    session.play(&audio).expect("play should succeed");

    thread::sleep(Duration::from_millis(60));
    let snapshot = session
        .snapshot_with_sync(&audio)
        .expect("sync should keep transport running past song end");

    assert_eq!(snapshot.playback_state, "playing");
    assert!(snapshot.position_seconds > 12.0);
    assert!(snapshot.transport_clock.running);
    assert!(snapshot.transport_clock.anchor_position_seconds > 12.0);
    assert_eq!(
        snapshot
            .last_drift_sample
            .as_ref()
            .map(|drift| drift.event.as_str()),
        Some("play")
    );

    let debug_snapshot = audio
        .debug_snapshot()
        .expect("debug snapshot should succeed");
    assert!(debug_snapshot.playhead.running);
}

#[test]
fn moving_a_clip_stays_in_memory_until_save() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir = create_song_folder(root.path(), "move-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &demo_song()).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(demo_song())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .move_clip("clip_1", 6.5, &audio)
        .expect("clip should move");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");

    assert_eq!(snapshot.playback_state, "stopped");
    assert_eq!(
        song_view
            .clips
            .first()
            .expect("clip summary should exist")
            .timeline_start_seconds,
        6.5
    );

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.clips[0].timeline_start_seconds, 1.0);
    assert_eq!(session.engine.playback_state(), PlaybackState::Stopped);
}

#[test]
fn batch_move_can_reassign_clip_to_another_track() {
    // Dragging a clip vertically onto another lane: the batch move
    // carries target_track_id, so position and track change together in
    // one operation. The origin track (auto_created) is then pruned
    // because it lost its only clip.
    let mut song = demo_song();
    song.tracks[0].auto_created = true;
    song.tracks.push(Track {
        eq: None,
        id: "track_2".into(),
        name: "Track 2".into(),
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
    let mut session = session_with_song_dir("batch-move-track", song);
    let audio = crate::audio::engine::AudioController::default();

    session
        .move_clips_batch(
            &[ClipMoveRequest {
                clip_id: "clip_1".into(),
                timeline_start_seconds: 3.0,
                target_track_id: Some("track_2".into()),
            }],
            &audio,
        )
        .expect("batch move with track change should succeed");

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    let clip = song_view
        .clips
        .iter()
        .find(|clip| clip.id == "clip_1")
        .expect("clip should still exist");
    assert_eq!(clip.track_id, "track_2");
    assert_eq!(clip.timeline_start_seconds, 3.0);
    // Origin track was auto-created and is now empty → pruned.
    assert!(song_view.tracks.iter().all(|track| track.id != "track_1"));
}

#[test]
fn batch_move_rejects_folder_as_target_track() {
    let mut song = demo_song_with_folder_track();
    let folder_id = song
        .tracks
        .iter()
        .find(|track| track.kind == TrackKind::Folder)
        .expect("folder track should exist")
        .id
        .clone();
    let mut session = session_with_song_dir("batch-move-folder", song);
    let audio = crate::audio::engine::AudioController::default();

    let result = session.move_clips_batch(
        &[ClipMoveRequest {
            clip_id: "clip_1".into(),
            timeline_start_seconds: 1.0,
            target_track_id: Some(folder_id),
        }],
        &audio,
    );
    assert!(result.is_err(), "moving a clip onto a folder must fail");
}

#[test]
fn moving_a_clip_before_bar_one_clamps_to_the_timeline_start() {
    // The clip-inside-region invariant no longer allows a clip to start
    // before 0 (it would fall outside every region), so moving to a
    // negative position clamps the clip to the timeline start.
    let mut session = session_with_song_dir("negative-clip-start", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .move_clip("clip_1", -1.5, &audio)
        .expect("clip should move");
    let song = session.engine.song().expect("song should remain loaded");

    assert_eq!(song.clips[0].timeline_start_seconds, 0.0);
}

#[test]
fn live_track_mix_updates_skip_disk_model_and_project_revision() {
    let mut session = session_with_song_dir("live-mix-demo", demo_song());
    let song_dir = session
        .song_dir
        .clone()
        .expect("song dir should exist for loaded session");
    save_song(&song_dir, &demo_song()).expect("seed song should save");

    let audio = crate::audio::engine::AudioController::default();
    let initial_revision = session.snapshot().project_revision;

    // Category A: bridge-only, no model mutation, no undo, no revision bump.
    audio
        .update_live_track_mix(
            "track_1",
            Some(0.61),
            Some(-0.22),
            Some(true),
            Some(true),
            None,
        )
        .expect("live mix update should succeed");

    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.live_mix_realtime_command_count, 1);
    assert_eq!(diagnostics.session_rebuild_count, 0);
    assert_eq!(diagnostics.live_mix_ensure_live_track_count, 0);

    let updated_song = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    let updated_track = updated_song
        .tracks
        .into_iter()
        .find(|track| track.id == "track_1")
        .expect("updated track should exist");

    // Rust model must NOT have changed — Category A is bridge-only.
    assert_eq!(session.snapshot().project_revision, initial_revision);
    assert_eq!(updated_track.volume, 1.0);
    assert_eq!(updated_track.pan, 0.0);
    assert!(!updated_track.muted);
    assert!(!updated_track.solo);

    let saved_song = load_song(&song_dir).expect("song json should load");
    let saved_track = saved_song
        .tracks
        .into_iter()
        .find(|track| track.id == "track_1")
        .expect("saved track should exist");
    assert_eq!(saved_track.volume, 1.0);
    assert_eq!(saved_track.pan, 0.0);
    assert!(!saved_track.muted);
    assert!(!saved_track.solo);
}

#[test]
fn realtime_slider_drag_does_not_sync_session() {
    let audio = crate::audio::engine::AudioController::default();

    for i in 0..200 {
        audio
            .update_live_track_mix("track_1", Some(i as f64 / 200.0), None, None, None, None)
            .expect("realtime gain update should send");
    }

    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.live_mix_realtime_command_count, 200);
    assert_eq!(diagnostics.session_rebuild_count, 0);
    assert_eq!(diagnostics.live_mix_ensure_live_track_count, 0);
}

#[test]
fn realtime_pan_drag_does_not_rebuild_session() {
    let audio = crate::audio::engine::AudioController::default();

    for i in 0..200 {
        let pan = -1.0 + (i as f64 / 100.0);
        audio
            .update_live_track_mix("track_1", None, Some(pan), None, None, None)
            .expect("realtime pan update should send");
    }

    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.live_mix_realtime_command_count, 200);
    assert_eq!(diagnostics.session_rebuild_count, 0);
    assert_eq!(diagnostics.live_mix_ensure_live_track_count, 0);
}

#[test]
fn metronome_realtime_commands_do_not_use_full_config_path() {
    let audio = crate::audio::engine::AudioController::default();

    for i in 0..20 {
        audio
            .set_metronome_enabled_realtime(i % 2 == 0)
            .expect("realtime metronome toggle should send");
    }
    audio
        .set_metronome_volume_realtime(0.42)
        .expect("realtime metronome volume should send");

    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.metronome_realtime_toggle_count, 20);
    assert_eq!(diagnostics.metronome_realtime_volume_count, 1);
    assert_eq!(diagnostics.session_rebuild_count, 0);
    assert_eq!(diagnostics.live_mix_ensure_live_track_count, 0);
}

#[test]
fn live_track_mix_commit_undoes_in_single_step() {
    let mut session = session_with_song_dir("live-mix-undo-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    // Category A bridge: realtime command only, no model mutation, no undo entry.
    audio
        .update_live_track_mix(
            "track_1",
            Some(0.61),
            Some(-0.22),
            Some(true),
            Some(true),
            None,
        )
        .expect("live mix update should succeed");
    assert_eq!(session.undo_stack.len(), 0);

    session
        .commit_track_mix_model_and_command(
            "track_1",
            Some(0.61),
            Some(-0.22),
            Some(true),
            Some(true),
            None,
            &audio,
        )
        .expect("mix commit should succeed");
    assert_eq!(session.undo_stack.len(), 1);

    session.undo_action(&audio).expect("undo should succeed");
    let track = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist")
        .tracks
        .into_iter()
        .find(|track| track.id == "track_1")
        .expect("track should exist after undo");

    assert_eq!(track.volume, 1.0);
    assert_eq!(track.pan, 0.0);
    assert!(!track.muted);
    assert!(!track.solo);
}

#[test]
fn automatic_warp_starts_only_when_transpose_changes() {
    let mut session = session_with_song_dir("auto-warp-transpose", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session.update_song_region_transpose("region_1", 0, &audio).expect("unchanged pitch");
    assert!(!session.engine.song().expect("song").regions[0].warp_enabled);

    session.update_song_region_transpose("region_1", 2, &audio).expect("change pitch");
    let region = &session.engine.song().expect("song").regions[0];
    assert!(region.warp_enabled);
    assert_eq!(region.warp_source_bpm, Some(120.0));
    assert_eq!(region.transpose_semitones, 2);
}

#[test]
fn automatic_warp_turns_off_when_pitch_and_tempo_return_to_original() {
    let mut session = session_with_song_dir("auto-warp-reset", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session.update_song_region_transpose("region_1", 2, &audio).expect("pitch");
    session.update_song_region_transpose("region_1", 0, &audio).expect("reset pitch");
    assert!(!session.engine.song().expect("song").regions[0].warp_enabled);

    session.set_song_region_tempo("region_1", 130.0, &audio).expect("tempo");
    session.set_song_region_tempo("region_1", 120.0, &audio).expect("reset tempo");
    assert!(!session.engine.song().expect("song").regions[0].warp_enabled);
    session.undo_action(&audio).expect("undo reset");
    assert!(session.engine.song().expect("song").regions[0].warp_enabled);
}

#[test]
fn automatic_warp_stays_on_until_both_pitch_and_tempo_are_original() {
    let mut session = session_with_song_dir("auto-warp-mixed", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session.update_song_region_transpose("region_1", 2, &audio).expect("pitch");
    session.set_song_region_tempo("region_1", 130.0, &audio).expect("tempo");
    session.update_song_region_transpose("region_1", 0, &audio).expect("reset pitch");
    assert!(session.engine.song().expect("song").regions[0].warp_enabled);
    session.set_song_region_tempo("region_1", 120.0, &audio).expect("reset tempo");
    assert!(!session.engine.song().expect("song").regions[0].warp_enabled);

    session.update_song_region_transpose("region_1", 2, &audio).expect("pitch again");
    session.set_song_region_tempo("region_1", 130.0, &audio).expect("tempo again");
    session.set_song_region_tempo("region_1", 120.0, &audio).expect("reset tempo first");
    assert!(session.engine.song().expect("song").regions[0].warp_enabled);
    session.update_song_region_transpose("region_1", 0, &audio).expect("reset pitch last");
    assert!(!session.engine.song().expect("song").regions[0].warp_enabled);
}

#[test]
fn automatic_warp_reset_clears_existing_varispeed_pitch() {
    let audio = crate::audio::engine::AudioController::default();
    let mut song = demo_song();
    song.regions[0].transpose_semitones = 2;
    let mut session = session_with_song_dir("auto-warp-varispeed-reset", song);
    session.update_song_region_transpose("region_1", 0, &audio).expect("reset varispeed pitch");
    assert!(!session.engine.song().expect("song").regions[0].warp_enabled);
}

#[test]
fn repeated_region_transpose_changes_group_into_one_undo_entry() {
    let mut session = session_with_song_dir("transpose-undo-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .update_song_region_transpose("region_1", 1, &audio)
        .expect("first transpose change should succeed");
    session
        .update_song_region_transpose("region_1", 2, &audio)
        .expect("second transpose change should succeed");

    assert!(session.engine.song().expect("song").regions[0].warp_enabled);
    assert_eq!(session.undo_stack.len(), 1);

    session.undo_action(&audio).expect("undo should succeed");
    let region = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist")
        .regions
        .into_iter()
        .find(|region| region.id == "region_1")
        .expect("region should exist after undo");

    assert_eq!(region.transpose_semitones, 0);
    assert!(!region.warp_enabled);
}

#[test]
fn live_clip_move_commit_undoes_in_single_step() {
    let mut session = session_with_song_dir("live-clip-move-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let initial_revision = session.snapshot().project_revision;

    session
        .move_clip_live("clip_1", 3.0, &audio)
        .expect("first live move should succeed");
    session
        .move_clip_live("clip_1", 4.5, &audio)
        .expect("second live move should succeed");
    assert_eq!(session.snapshot().project_revision, initial_revision);
    assert_eq!(session.undo_stack.len(), 0);

    session
        .move_clip("clip_1", 6.0, &audio)
        .expect("clip commit should succeed");
    assert_eq!(session.undo_stack.len(), 1);

    session.undo_action(&audio).expect("undo should succeed");
    let clip = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist")
        .clips
        .into_iter()
        .find(|clip| clip.id == "clip_1")
        .expect("clip should exist after undo");

    assert!((clip.timeline_start_seconds - 1.0).abs() < 0.0001);
}

#[test]
fn importing_wavs_into_a_loaded_song_appends_tracks_instead_of_replacing_them() {
    let mut session = session_with_song_dir("append-import-demo", demo_song());
    let song_dir = session
        .song_dir
        .clone()
        .expect("song dir should exist for loaded session");
    save_song(&song_dir, &demo_song()).expect("seed song should save");

    let imports_root = tempdir().expect("temp dir should exist");
    let imported_click = imports_root.path().join("click.wav");
    write_silent_test_wav(&imported_click, 6);

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .import_audio_files_into_current_song(&[imported_click], &audio, |_, _| {})
        .expect("import should append tracks");
    let snapshot_song = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");
    assert_eq!(snapshot.project_revision, snapshot_song.project_revision);
    assert_eq!(snapshot_song.tracks.len(), 2);
    assert_eq!(snapshot_song.clips.len(), 2);
    assert!(snapshot_song
        .tracks
        .iter()
        .any(|track| track.id == "track_1"));
    assert!(snapshot_song
        .tracks
        .iter()
        .any(|track| track.id == "track_click" || track.id == "track_click-1"));

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.tracks.len(), 1);
    assert_eq!(saved_song.clips.len(), 1);
}

#[test]
fn importing_library_assets_keeps_the_current_arrangement_unchanged() {
    let mut session = session_with_song_dir("library-import-demo", demo_song());
    let imports_root = tempdir().expect("temp dir should exist");
    let imported_click = imports_root.path().join("click.wav");
    write_silent_test_wav(&imported_click, 6);
    let imported_click_path = imported_click
        .canonicalize()
        .unwrap_or_else(|_| imported_click.clone())
        .to_string_lossy()
        .replace('\\', "/");

    let before = session
        .song_view()
        .expect("song view should build")
        .expect("song should be loaded");
    let assets = session
        .import_audio_files_into_library(&[imported_click], |_, _| {})
        .expect("library import should succeed");
    let after = session
        .song_view()
        .expect("song view should build")
        .expect("song should stay loaded");

    assert_eq!(before.tracks.len(), after.tracks.len());
    assert_eq!(before.clips.len(), after.clips.len());
    assert!(assets
        .iter()
        .any(|asset| asset.file_path.replace('\\', "/") == imported_click_path));
}

#[test]
fn import_audio_files_from_bytes_returns_only_newly_imported_assets() {
    let mut session = session_with_song_dir("library-import-bytes-demo", demo_song());
    let song_dir = session.song_dir.clone().expect("song dir should exist");

    write_silent_test_wav(&song_dir.join("audio").join("existing-a.wav"), 2);
    write_silent_test_wav(&song_dir.join("audio").join("existing-b.wav"), 3);
    write_silent_test_wav(&song_dir.join("audio").join("existing-c.wav"), 4);
    write_library_manifest_assets(
        &song_dir,
        &[
            LibraryAssetSummary {
                file_name: "existing-a.wav".into(),
                file_path: "audio/existing-a.wav".into(),
                duration_seconds: 2.0,
                is_missing: false,
                folder_path: None,
            },
            LibraryAssetSummary {
                file_name: "existing-b.wav".into(),
                file_path: "audio/existing-b.wav".into(),
                duration_seconds: 3.0,
                is_missing: false,
                folder_path: None,
            },
            LibraryAssetSummary {
                file_name: "existing-c.wav".into(),
                file_path: "audio/existing-c.wav".into(),
                duration_seconds: 4.0,
                is_missing: false,
                folder_path: None,
            },
        ],
    )
    .expect("manifest should save");

    let imports_root = tempdir().expect("temp dir should exist");
    let dropped_a = imports_root.path().join("dropped-a.wav");
    let dropped_b = imports_root.path().join("dropped-b.wav");
    write_silent_test_wav(&dropped_a, 5);
    write_silent_test_wav(&dropped_b, 6);

    let imported_assets = session
        .import_audio_files_from_bytes(&[
            AudioFileImportPayload {
                file_name: "dropped-a.wav".into(),
                bytes: fs::read(&dropped_a).expect("first dropped wav should read"),
            },
            AudioFileImportPayload {
                file_name: "dropped-b.wav".into(),
                bytes: fs::read(&dropped_b).expect("second dropped wav should read"),
            },
        ])
        .expect("byte import should succeed");

    assert_eq!(imported_assets.assets.len(), 2);
    assert!(imported_assets
        .assets
        .iter()
        .any(|asset| asset.file_path == "audio/dropped-a.wav"));
    assert!(imported_assets
        .assets
        .iter()
        .any(|asset| asset.file_path == "audio/dropped-b.wav"));
    assert!(imported_assets
        .assets
        .iter()
        .all(|asset| asset.file_name.starts_with("dropped-")));

    let all_assets = session
        .get_library_assets()
        .expect("full library assets should still load");
    assert_eq!(all_assets.len(), 6);
}

#[test]
fn import_audio_files_from_paths_registers_original_without_project_audio_copy() {
    let mut session = session_with_song_dir("library-import-paths-demo", demo_song());
    let song_dir = session.song_dir.clone().expect("song dir should exist");

    let imports_root = tempdir().expect("temp dir should exist");
    let external_audio = imports_root.path().join("external-loop.wav");
    write_silent_test_wav(&external_audio, 5);
    let external_audio_path = external_audio
        .canonicalize()
        .unwrap_or_else(|_| external_audio.clone())
        .to_string_lossy()
        .replace('\\', "/");

    let imported_assets = session
        .import_audio_files_from_paths(&[AudioFilePathImportPayload {
            file_name: "external-loop.wav".into(),
            source_path: external_audio.to_string_lossy().to_string(),
        }])
        .expect("path import should succeed");

    assert_eq!(imported_assets.assets.len(), 1);
    assert_eq!(imported_assets.assets[0].file_path, external_audio_path);
    assert!(
        !song_dir.join("audio").join("external-loop.wav").exists(),
        "path-based imports must not copy source audio into the project audio folder"
    );

    let all_assets = session
        .get_library_assets()
        .expect("full library assets should load");
    assert!(all_assets
        .iter()
        .any(|asset| asset.file_path == external_audio_path));
}

#[test]
// Package import asks the engine for source peaks, which the no-link stub
// cannot produce. Runs under `npm run test:native`.
#[cfg_attr(feature = "no-link", ignore = "requires real engine output")]
fn import_song_package_returns_library_assets_for_missing_audio_references() {
    let source_root = tempdir().expect("temp dir should exist");
    let source_song_dir = create_song_folder(source_root.path(), "package-source")
        .expect("source song dir should exist");
    let source_song = demo_song();
    save_song(&source_song_dir, &source_song).expect("source song should save");
    write_library_manifest_assets(
        &source_song_dir,
        &[LibraryAssetSummary {
            file_name: "test.wav".into(),
            file_path: "audio/test.wav".into(),
            duration_seconds: 4.0,
            is_missing: false,
            folder_path: Some("Imported/Refs".into()),
        }],
    )
    .expect("source manifest should save");

    let package_path = source_song_dir.join("demo.ltpkg");
    let export_cache_root = tempdir().expect("export cache root");
    export_region_as_package(
        export_cache_root.path(),
        &source_song_dir,
        &source_song,
        "region_1",
        &package_path,
        false,
    )
    .expect("package should export");

    let target_root = tempdir().expect("temp dir should exist");
    let target_song_dir = create_song_folder(target_root.path(), "package-import-target")
        .expect("target song dir should exist");
    let target_song = build_empty_song("song_target".into(), "Target".into());
    save_song(&target_song_dir, &target_song).expect("target song should save");

    let mut session = DesktopSession::default();
    session.song_file_path = Some(target_song_dir.join(SONG_FILE_NAME));
    session.song_dir = Some(target_song_dir);
    session
        .engine
        .load_song(target_song)
        .expect("target song should load into engine");
    let audio = crate::audio::engine::AudioController::default();

    let result = session
        .import_song_package(
            &package_path.to_string_lossy(),
            0.0,
            &audio,
            libretracks_project::SongImportTrackMode::default(),
        )
        .expect("package import should succeed");

    let imported_asset = result
        .library_assets
        .iter()
        .find(|asset| asset.file_path == "audio/test.wav")
        .unwrap_or_else(|| {
            panic!(
                "missing imported asset in response: {:?}",
                result.library_assets
            )
        });
    assert!(imported_asset.is_missing);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    assert!(song_view
        .clips
        .iter()
        .any(|clip| { clip.file_path == "audio/test.wav" && clip.is_missing }));
    assert_eq!(result.snapshot.project_revision, song_view.project_revision);
}

#[test]
fn create_clip_adds_a_library_asset_to_an_existing_audio_track() {
    let mut session = session_with_song_dir("create-clip-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .create_clip("track_1", "audio/test.wav", 4.0, &audio)
        .expect("clip should be created");

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    assert_eq!(song_view.clips.len(), 2);
    assert!(song_view.clips.iter().any(|clip| {
        clip.track_id == "track_1"
            && clip.file_path == "audio/test.wav"
            && (clip.timeline_start_seconds - 4.0).abs() < 0.0001
    }));

    let saved_song = load_song(
        session
            .song_dir
            .as_ref()
            .expect("song dir should remain available"),
    )
    .expect("song file should save");
    assert_eq!(saved_song.clips.len(), 1);
}

#[test]
fn create_clips_batch_persists_multiple_clips_with_one_song_update() {
    let mut session = session_with_song_dir("create-clips-batch-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    write_silent_test_wav(&song_dir.join("audio").join("test-2.wav"), 5);

    let snapshot = session
        .create_clips_batch(
            &[
                CreateClipRequest {
                    track_id: "track_1".into(),
                    file_path: "audio/test.wav".into(),
                    timeline_start_seconds: 4.0,
                },
                CreateClipRequest {
                    track_id: "track_1".into(),
                    file_path: "audio/test-2.wav".into(),
                    timeline_start_seconds: 9.5,
                },
            ],
            &audio,
        )
        .expect("clips batch should succeed");

    assert_eq!(snapshot.project_revision, 1);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    assert_eq!(song_view.clips.len(), 3);
    assert!(song_view.clips.iter().any(|clip| {
        clip.file_path == "audio/test.wav" && (clip.timeline_start_seconds - 4.0).abs() < 0.0001
    }));
    assert!(song_view.clips.iter().any(|clip| {
        clip.file_path == "audio/test-2.wav"
            && (clip.timeline_start_seconds - 9.5).abs() < 0.0001
            && (clip.duration_seconds - 5.0).abs() < 0.0001
    }));

    let saved_song = load_song(&song_dir).expect("song file should stay unchanged until save");
    assert_eq!(saved_song.clips.len(), 1);
}

#[test]
fn create_audio_tracks_with_clips_adds_tracks_and_clips_in_one_update() {
    let mut session = session_with_song_dir("create-audio-tracks-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    write_silent_test_wav(&song_dir.join("audio").join("loop-a.wav"), 3);
    write_silent_test_wav(&song_dir.join("audio").join("loop-b.wav"), 4);

    let snapshot = session
        .create_audio_tracks_with_clips(
            &[
                CreateAudioTrackWithClipRequest {
                    track_name: "Loop A".into(),
                    file_path: "audio/loop-a.wav".into(),
                    timeline_start_seconds: 0.0,
                },
                CreateAudioTrackWithClipRequest {
                    track_name: "Loop B".into(),
                    file_path: "audio/loop-b.wav".into(),
                    timeline_start_seconds: 0.0,
                },
            ],
            &audio,
        )
        .expect("batch track+clip creation should succeed");

    // The whole batch is a single song update regardless of asset count —
    // this is the property that makes a second drop instant instead of
    // rebuilding the session once per asset.
    assert_eq!(snapshot.project_revision, 1);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    // demo_song starts with 1 track + 1 clip; the batch added 2 of each.
    assert_eq!(song_view.tracks.len(), 3);
    assert_eq!(song_view.clips.len(), 3);
    // New tracks are persistent (not auto-created one-shots).
    assert!(song_view
        .tracks
        .iter()
        .any(|track| track.name == "Loop A" && !track.auto_created));
    assert!(song_view
        .tracks
        .iter()
        .any(|track| track.name == "Loop B" && !track.auto_created));
}

#[test]
fn a_batch_of_new_tracks_comes_out_in_different_colours() {
    // Paso 02 del plan de feedback de testers: "cada track tiene que tener un
    // color diferente". Soltar un multitrack entero es el caso que lo hace
    // evidente, y era donde todas salian del mismo gris.
    let mut session = session_with_song_dir("auto-colour-batch", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    let requests: Vec<CreateAudioTrackWithClipRequest> = (0..5)
        .map(|index| {
            let name = format!("loop-{index}.wav");
            write_silent_test_wav(&song_dir.join("audio").join(&name), 3);
            CreateAudioTrackWithClipRequest {
                track_name: format!("Stem {index}"),
                file_path: format!("audio/{name}"),
                timeline_start_seconds: 0.0,
            }
        })
        .collect();

    session
        .create_audio_tracks_with_clips(&requests, &audio)
        .expect("batch track+clip creation should succeed");

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    let colours: Vec<String> = song_view
        .tracks
        .iter()
        .filter(|track| track.name.starts_with("Stem "))
        .map(|track| {
            track
                .color
                .clone()
                .expect("una pista nueva del lote tiene que traer color")
        })
        .collect();
    assert_eq!(colours.len(), 5);
    let unique: std::collections::HashSet<&String> = colours.iter().collect();
    assert_eq!(
        unique.len(),
        5,
        "las cinco pistas del mismo lote salieron con colores repetidos: {colours:?}"
    );
}

#[test]
fn new_tracks_keep_the_historical_grey_when_the_setting_is_off() {
    // Quien colorea a mano no quiere que le pinten nada: con el interruptor
    // apagado la pista nueva sale sin color, como antes del paso 02.
    let mut session = session_with_song_dir("auto-colour-off", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let mut settings = audio.current_settings().expect("settings");
    settings.auto_color_new_tracks = false;
    audio.replace_settings(settings).expect("replace settings");
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    write_silent_test_wav(&song_dir.join("audio").join("loop-a.wav"), 3);

    session
        .create_audio_tracks_with_clips(
            &[CreateAudioTrackWithClipRequest {
                track_name: "Loop A".into(),
                file_path: "audio/loop-a.wav".into(),
                timeline_start_seconds: 0.0,
            }],
            &audio,
        )
        .expect("batch track+clip creation should succeed");

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    let track = song_view
        .tracks
        .iter()
        .find(|track| track.name == "Loop A")
        .expect("la pista existe");
    assert!(track.color.is_none());
}

#[test]
fn create_audio_tracks_with_clips_rejects_empty_track_name() {
    let mut session = session_with_song_dir("create-audio-tracks-empty", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    write_silent_test_wav(&song_dir.join("audio").join("loop-a.wav"), 3);

    let result = session.create_audio_tracks_with_clips(
        &[CreateAudioTrackWithClipRequest {
            track_name: "   ".into(),
            file_path: "audio/loop-a.wav".into(),
            timeline_start_seconds: 0.0,
        }],
        &audio,
    );

    assert!(result.is_err());
}

#[test]
fn get_library_assets_reads_audio_files_from_the_session_audio_directory() {
    let root = tempdir().expect("temp dir should exist");
    let root_path = root.keep();
    let song_dir =
        create_song_folder(&root_path, "library-assets-demo").expect("song dir should exist");
    let imported_a = song_dir.join("audio").join("alpha.wav");
    let imported_b = song_dir.join("audio").join("beta.wav");
    write_silent_test_wav(&imported_b, 4);
    write_silent_test_wav(&imported_a, 2);

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir);

    let assets = session
        .get_library_assets()
        .expect("library assets should load");

    assert_eq!(assets.len(), 2);
    assert_eq!(assets[0].file_name, "alpha.wav");
    assert_eq!(assets[0].file_path, "audio/alpha.wav");
    assert!((assets[0].duration_seconds - 2.0).abs() < 0.001);
    assert_eq!(assets[1].file_name, "beta.wav");
}

#[test]
fn get_library_assets_preserves_folder_from_manifest() {
    let root = tempdir().expect("temp dir should exist");
    let root_path = root.keep();
    let song_dir =
        create_song_folder(&root_path, "library-bpm-demo").expect("song dir should exist");
    let audio_path = song_dir.join("audio").join("click.wav");
    write_silent_test_wav(&audio_path, 2);
    write_library_manifest_assets(
        &song_dir,
        &[LibraryAssetSummary {
            file_name: "click.wav".into(),
            file_path: "audio/click.wav".into(),
            duration_seconds: 2.0,
            is_missing: false,
            folder_path: Some("Percusion/Clicks".into()),
        }],
    )
    .expect("manifest should save");

    let assets = list_library_assets(&song_dir, None).expect("library assets should load");

    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].file_path, "audio/click.wav");
    assert_eq!(assets[0].folder_path.as_deref(), Some("Percusion/Clicks"));
}

#[test]
fn library_manifest_overrides_audio_directory_scanning_for_empty_songs() {
    let root = tempdir().expect("temp dir should exist");
    let root_path = root.keep();
    let song_dir =
        create_song_folder(&root_path, "library-manifest-demo").expect("song dir should exist");
    write_silent_test_wav(&song_dir.join("audio").join("carry-over.wav"), 3);
    write_library_manifest(&song_dir, &[]).expect("manifest should save");

    let assets = list_library_assets(
        &song_dir,
        Some(&build_empty_song("song_1".into(), "Nueva".into())),
    )
    .expect("library assets should load");

    assert!(assets.is_empty());
}

#[test]
fn delete_library_asset_removes_unused_files_from_the_song_library() {
    let mut session = session_with_song_dir(
        "library-delete-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    let audio_path = song_dir.join("audio").join("remove-me.wav");
    write_silent_test_wav(&audio_path, 5);
    write_library_manifest(&song_dir, &["audio/remove-me.wav".to_string()])
        .expect("manifest should save");

    let assets = session
        .delete_library_asset("audio/remove-me.wav")
        .expect("delete should succeed");

    assert!(assets.is_empty());
    assert!(!audio_path.exists());
}

/// Paso 07: importar por referencia significa que el asset apunta al fichero
/// DEL USUARIO. Quitarlo de la biblioteca tiene que olvidar la entrada y **no
/// tocar los bytes**. Es el criterio del paso con nombre propio, y el fallo que
/// evita es borrarle a alguien una grabación.
#[test]
fn deleting_a_referenced_asset_never_deletes_the_users_own_file() {
    let mut session = session_with_song_dir(
        "library-delete-referenced",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");

    // El original vive FUERA de la sesión, como cuando se referencia.
    let outside = song_dir
        .parent()
        .expect("parent")
        .join("mis-multitracks-del-usuario");
    std::fs::create_dir_all(&outside).expect("mkdir");
    let original = outside.join("voz-del-usuario.wav");
    write_silent_test_wav(&original, 5);
    let referenced = original.to_string_lossy().replace('\\', "/");

    write_library_manifest(&song_dir, &[referenced.clone()]).expect("manifest should save");

    let assets = session
        .delete_library_asset(&referenced)
        .expect("delete should succeed");

    assert!(assets.is_empty(), "la entrada de biblioteca si se olvida");
    assert!(
        original.is_file(),
        "borrar el asset NO puede borrar el fichero del usuario"
    );
}

/// Y el `content://` de Android cuenta como de fuera igual que una ruta
/// absoluta. Aquí no se puede montar un proveedor de contenido, así que lo que
/// se afirma es la regla que lo decide — la misma que consulta el borrado.
#[test]
fn an_android_content_uri_counts_as_the_users_own_file() {
    use crate::platform::content_uri::is_external_audio_path;
    assert!(is_external_audio_path(
        "content://com.android.externalstorage.documents/document/primary%3AMusic%2Fvoz.wav"
    ));
    assert!(!is_external_audio_path("audio/voz.wav"));
}

#[test]
fn delete_library_asset_rejects_files_used_by_existing_clips() {
    let mut session = session_with_song_dir("library-delete-used-demo", demo_song());

    let error = session
        .delete_library_asset("audio/test.wav")
        .expect_err("delete should be rejected");

    assert!(error.to_string().contains("already used on the timeline"));
}

/// A library entry spelled in a different case than the clip that uses it is
/// the SAME file on Windows/macOS/Android external storage. Deleting it there
/// unlinked audio another song was still playing — reported from the field as
/// "faltan archivos" on songs the user never touched.
#[test]
fn delete_library_asset_rejects_a_case_variant_a_clip_still_uses() {
    let mut session = session_with_song_dir("library-delete-case-demo", demo_song());
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    let audio_path = song_dir.join("audio").join("test.wav");

    let error = session
        .delete_library_asset("audio/TEST.wav")
        .expect_err("delete should be rejected");

    assert!(error.to_string().contains("already used on the timeline"));
    assert!(audio_path.exists(), "the clip's audio must survive");
}

/// A session that arrived in a `.ltset` keeps the original casing of its
/// audio, and imports used to lowercase their names. On a case-insensitive
/// filesystem both spellings are one file, so handing out the other spelling
/// as "free" silently replaced the other song's audio. Imports keep their case
/// now, which makes the clash direct: the same name must still not be reused.
#[test]
fn import_never_overwrites_an_existing_file_that_differs_only_in_case() {
    let mut session = session_with_song_dir(
        "library-import-case-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");

    let existing_path = song_dir.join("audio").join("Bajo.wav");
    write_silent_test_wav(&existing_path, 5);
    write_library_manifest(&song_dir, &["audio/Bajo.wav".to_string()])
        .expect("manifest should save");
    let existing_bytes = fs::read(&existing_path).expect("existing audio should read");

    let incoming_path = song_dir.join("incoming-bajo.wav");
    write_silent_test_wav(&incoming_path, 2);
    let incoming_bytes = fs::read(&incoming_path).expect("incoming audio should read");

    let imported = session
        .import_audio_files_from_bytes(&[AudioFileImportPayload {
            file_name: "Bajo.wav".into(),
            bytes: incoming_bytes,
        }])
        .expect("import should succeed");

    assert_eq!(imported.assets.len(), 1);
    assert_eq!(imported.assets[0].file_path, "audio/Bajo-1.wav");
    assert_eq!(
        fs::read(&existing_path).expect("existing audio should still read"),
        existing_bytes,
        "the audio already in the session must not be replaced"
    );
}

/// The reserved set is built from the manifest plus the clips, so audio sitting
/// in `audio/` that neither knows about (a forgotten import, leftovers from an
/// interrupted extraction) used to be a free name — and a failed import's
/// rollback would then delete it.
#[test]
fn import_never_overwrites_audio_missing_from_the_manifest() {
    let mut session = session_with_song_dir(
        "library-import-orphan-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");

    let orphan_path = song_dir.join("audio").join("huerfano.wav");
    write_silent_test_wav(&orphan_path, 5);
    write_library_manifest(&song_dir, &[]).expect("manifest should save");
    let orphan_bytes = fs::read(&orphan_path).expect("orphan audio should read");

    let incoming_path = song_dir.join("incoming-huerfano.wav");
    write_silent_test_wav(&incoming_path, 2);
    let incoming_bytes = fs::read(&incoming_path).expect("incoming audio should read");

    let imported = session
        .import_audio_files_from_bytes(&[AudioFileImportPayload {
            file_name: "huerfano.wav".into(),
            bytes: incoming_bytes,
        }])
        .expect("import should succeed");

    assert_eq!(imported.assets[0].file_path, "audio/huerfano-1.wav");
    assert_eq!(
        fs::read(&orphan_path).expect("orphan audio should still read"),
        orphan_bytes
    );
}

/// Android names a picked document after its SAF id when the provider gives
/// nothing better, and Downloads hands out `msf:28` — so a WAV arrived named
/// "28". Reported from the field as "the file extension is not valid".
#[test]
fn staged_import_of_a_wav_named_without_extension_gets_one_from_its_contents() {
    let session = session_with_song_dir(
        "library-import-no-extension-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    write_library_manifest(&song_dir, &[]).expect("manifest should save");

    let staged_path = song_dir.join("cache").join("saf-import").join("0").join("28");
    write_silent_test_wav(&staged_path, 2);

    let imported = super::import_staged_audio_files_to_library(
        &song_dir,
        None,
        &[AudioFilePathImportPayload {
            file_name: "28".into(),
            source_path: staged_path.to_string_lossy().into_owned(),
        }],
    )
    .expect("a WAV without extension in its name should import");

    assert!(imported.skipped.is_empty(), "{:?}", imported.skipped);
    assert_eq!(imported.assets.len(), 1);
    assert_eq!(imported.assets[0].file_path, "audio/28.wav");
    assert!(song_dir.join("audio").join("28.wav").is_file());
}

/// Same name problem on the bytes route (the WebView chooser).
#[test]
fn bytes_import_of_a_wav_named_without_extension_gets_one_from_its_contents() {
    let mut session = session_with_song_dir(
        "library-import-bytes-no-extension-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    write_library_manifest(&song_dir, &[]).expect("manifest should save");

    let incoming_path = song_dir.join("incoming");
    write_silent_test_wav(&incoming_path, 2);
    let incoming_bytes = fs::read(&incoming_path).expect("incoming audio should read");

    let imported = session
        .import_audio_files_from_bytes(&[AudioFileImportPayload {
            file_name: "Bajo".into(),
            bytes: incoming_bytes,
        }])
        .expect("a WAV without extension in its name should import");

    assert_eq!(imported.assets[0].file_path, "audio/Bajo.wav");
}

/// A name with no extension AND contents that are not audio still fails with
/// the same message as before — sniffing must not invent a format.
#[test]
fn bytes_import_without_extension_of_unknown_contents_is_still_rejected() {
    let mut session = session_with_song_dir(
        "library-import-unknown-no-extension-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );

    let error = session
        .import_audio_files_from_bytes(&[AudioFileImportPayload {
            file_name: "notas".into(),
            bytes: b"esto no es audio".to_vec(),
        }])
        .expect_err("unknown contents without extension must be rejected");

    assert!(
        error.to_string().contains("imported file extension is invalid"),
        "{error}"
    );
}

fn song_with_folder_hierarchy() -> Song {
    let mut song = demo_song();
    // A parent folder track + a child audio routed to a custom bus, plus the
    // existing "track_1" — enough to exercise hierarchy + routing survival.
    song.tracks.insert(
        0,
        Track {
            eq: None,
            id: "folder_1".into(),
            name: "Drums".into(),
            kind: TrackKind::Folder,
            parent_track_id: None,
            volume: 0.5,
            pan: -0.3,
            muted: true,
            solo: true,
            transpose_enabled: false,
            audio_to: "bus_a".to_string(),
            channel_mode: Default::default(),
            color: Some("#ff0000".into()),
            auto_created: true,
            midi_port: None,
            midi_channel: 1,
            midi_enabled: true,
            collapsed: false,
            height_offset: None,
            match_aliases: vec!["drums".into(), "kick".into()],
            guide: None,
            song_region_id: Some("region_1".into()),
        },
    );
    song.tracks.push(Track {
        eq: None,
        id: "track_child".into(),
        name: "Kick".into(),
        kind: TrackKind::Audio,
        parent_track_id: Some("folder_1".into()),
        volume: 0.8,
        pan: 0.2,
        muted: false,
        solo: false,
        transpose_enabled: true,
        audio_to: "bus_a".to_string(),
        channel_mode: Default::default(),
        color: Some("#00ff00".into()),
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
    song
}

#[test]
fn strip_song_to_template_keeps_structure_and_drops_content() {
    let template = super::strip_song_to_template(song_with_folder_hierarchy());

    // Content is gone.
    assert!(template.clips.is_empty());
    assert!(template.regions.is_empty());
    assert!(template.section_markers.is_empty());
    assert!(template.tempo_markers.is_empty());

    // Structure survives: same three tracks with hierarchy + routing intact.
    assert_eq!(template.tracks.len(), 3);
    let folder = &template.tracks[0];
    assert_eq!(folder.id, "folder_1");
    assert_eq!(folder.kind, TrackKind::Folder);
    assert_eq!(folder.audio_to, "bus_a");
    assert_eq!(folder.color.as_deref(), Some("#ff0000"));
    // The aliases are layout and travel with the template; the song a track
    // was made for does not, because a template has no songs.
    assert_eq!(folder.match_aliases, vec!["drums", "kick"]);
    assert_eq!(folder.song_region_id, None);
    let child = template
        .tracks
        .iter()
        .find(|track| track.id == "track_child")
        .expect("child track survives");
    assert_eq!(child.parent_track_id.as_deref(), Some("folder_1"));
    assert_eq!(child.audio_to, "bus_a");

    // Pan and T belong to the part and travel with the template (a click
    // with T off must stay off in every new song).
    assert_eq!(folder.pan, -0.3);
    assert!(!folder.transpose_enabled);
    assert_eq!(child.pan, 0.2);
    assert!(child.transpose_enabled);

    // Level and mute/solo are reset, and every track is pinned as explicit
    // so the layout is not eroded by the empty-auto-track cleanup.
    for track in &template.tracks {
        assert_eq!(track.volume, 1.0);
        assert!(!track.muted);
        assert!(!track.solo);
        assert!(!track.auto_created);
    }
}

#[test]
fn build_template_song_stamps_fresh_id_and_title() {
    let song = super::build_template_song(
        song_with_folder_hierarchy(),
        "song_new".into(),
        "My Show".into(),
    );
    assert_eq!(song.id, "song_new");
    assert_eq!(song.title, "My Show");
    assert!(song.clips.is_empty());
    assert_eq!(song.tracks.len(), 3);
}

#[test]
fn creating_over_an_existing_folder_is_refused_from_the_desktop_dialog() {
    let temp = tempdir().expect("temp dir");
    fs::create_dir(temp.path().join("Show")).expect("existing folder");
    let mut session = DesktopSession::default();
    let audio = crate::audio::engine::AudioController::default();

    let result = session.create_song_at_path(
        temp.path().join("Show.ltsession"),
        super::ExistingProjectDir::Refuse,
        &audio,
    );

    assert!(result.is_err(), "the desktop dialog must not reuse a folder");
    assert!(!temp.path().join("Show").join("Show.ltsession").exists());
}

#[test]
fn the_folder_picker_flow_reuses_a_folder_without_a_session() {
    let temp = tempdir().expect("temp dir");
    fs::create_dir(temp.path().join("Show")).expect("picked folder");
    let mut session = DesktopSession::default();
    let audio = crate::audio::engine::AudioController::default();

    session
        .create_song_at_path(
            temp.path().join("Show.ltsession"),
            super::ExistingProjectDir::ReuseIfNoSession,
            &audio,
        )
        .expect("empty picked folder is reused");

    assert!(temp.path().join("Show").join("Show.ltsession").exists());
    assert!(!temp.path().join("Show").join("Show").exists());
}

#[test]
fn the_folder_picker_flow_never_overwrites_a_session() {
    let temp = tempdir().expect("temp dir");
    let existing = temp.path().join("Show");
    fs::create_dir(&existing).expect("existing session folder");
    fs::write(existing.join("Show.ltsession"), b"{}").expect("existing session");
    let mut session = DesktopSession::default();
    let audio = crate::audio::engine::AudioController::default();

    let result = session.create_song_at_path(
        temp.path().join("Show.ltsession"),
        super::ExistingProjectDir::ReuseIfNoSession,
        &audio,
    );

    assert!(result.is_err());
    assert_eq!(fs::read(existing.join("Show.ltsession")).unwrap(), b"{}");
}

#[test]
fn create_song_from_template_path_builds_project_with_template_structure() {
    // Arrange: write a template file to disk from a structured song.
    let temp = tempfile::tempdir().expect("tempdir");
    let template_path = temp.path().join("band.lttemplate");
    let template = super::strip_song_to_template(song_with_folder_hierarchy());
    save_song_to_file(&template_path, &template).expect("template saves");

    // Act: create a brand-new project from that template.
    let mut session = DesktopSession::default();
    let audio = crate::audio::engine::AudioController::default();
    let target_pick = temp.path().join("NewProject.ltsession");
    session
        .create_song_from_template_path(
            template_path,
            target_pick,
            super::ExistingProjectDir::Refuse,
            &audio,
        )
        .expect("create from template succeeds");

    // Assert: the loaded song carries the template's tracks and no clips.
    let song = session.engine.song().cloned().expect("song is loaded");
    assert_eq!(song.title, "NewProject");
    assert_eq!(song.tracks.len(), 3);
    assert!(song.clips.is_empty());
    assert!(song.regions.is_empty());
    assert!(temp.path().join("NewProject").join("audio").is_dir());
}

#[test]
fn create_library_folder_persists_empty_virtual_folders() {
    let mut session = session_with_song_dir(
        "library-create-folder-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );

    let folders = session
        .create_library_folder("Sets/Intro")
        .expect("folder should be created");

    assert_eq!(folders, vec!["Sets/Intro".to_string()]);
    assert_eq!(
        session
            .get_library_folders()
            .expect("folders should load after creation"),
        vec!["Sets/Intro".to_string()]
    );
}

#[test]
fn move_library_asset_updates_virtual_folder_without_moving_files() {
    let mut session = session_with_song_dir(
        "library-move-folder-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    let audio_path = song_dir.join("audio").join("move-me.wav");
    write_silent_test_wav(&audio_path, 3);
    write_library_manifest_assets(
        &song_dir,
        &[LibraryAssetSummary {
            file_name: "move-me.wav".into(),
            file_path: "audio/move-me.wav".into(),
            duration_seconds: 3.0,
            is_missing: false,
            folder_path: None,
        }],
    )
    .expect("manifest should save");

    session
        .create_library_folder("Set A")
        .expect("folder should be created");
    let assets = session
        .move_library_asset("audio/move-me.wav", Some("Set A".into()))
        .expect("asset should move logically");

    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].folder_path.as_deref(), Some("Set A"));
    assert!(audio_path.exists());
    assert_eq!(
        session
            .get_library_folders()
            .expect("folders should still exist"),
        vec!["Set A".to_string()]
    );
}

#[test]
fn rename_library_folder_updates_assets_and_nested_folders() {
    let mut session = session_with_song_dir(
        "library-rename-folder-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    let audio_path = song_dir.join("audio").join("move-me.wav");
    write_silent_test_wav(&audio_path, 3);
    write_library_manifest_assets(
        &song_dir,
        &[LibraryAssetSummary {
            file_name: "move-me.wav".into(),
            file_path: "audio/move-me.wav".into(),
            duration_seconds: 3.0,
            is_missing: false,
            folder_path: Some("Set A/Sub".into()),
        }],
    )
    .expect("manifest should save");
    session
        .create_library_folder("Set A")
        .expect("parent folder should exist");
    session
        .create_library_folder("Set A/Sub")
        .expect("child folder should exist");

    let assets = session
        .rename_library_folder("Set A", "Set B")
        .expect("folder should rename");

    assert_eq!(assets[0].folder_path.as_deref(), Some("Set B/Sub"));
    assert_eq!(
        session.get_library_folders().expect("folders should load"),
        vec!["Set B".to_string(), "Set B/Sub".to_string()]
    );
}

#[test]
fn delete_library_folder_moves_assets_back_to_root() {
    let mut session = session_with_song_dir(
        "library-delete-folder-demo",
        build_empty_song("song_1".into(), "Nueva".into()),
    );
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    let audio_path = song_dir.join("audio").join("move-me.wav");
    write_silent_test_wav(&audio_path, 3);
    write_library_manifest_assets(
        &song_dir,
        &[LibraryAssetSummary {
            file_name: "move-me.wav".into(),
            file_path: "audio/move-me.wav".into(),
            duration_seconds: 3.0,
            is_missing: false,
            folder_path: Some("Set A/Sub".into()),
        }],
    )
    .expect("manifest should save");
    session
        .create_library_folder("Set A")
        .expect("parent folder should exist");
    session
        .create_library_folder("Set A/Sub")
        .expect("child folder should exist");

    let assets = session
        .delete_library_folder("Set A")
        .expect("folder should delete");

    assert_eq!(assets[0].folder_path, None);
    assert!(session
        .get_library_folders()
        .expect("folders should load")
        .is_empty());
}

#[test]
fn build_empty_song_starts_with_an_empty_arrangement_at_120_bpm() {
    let song = super::build_empty_song("song_empty".into(), "Nueva Cancion".into());

    assert!(song.regions.is_empty());
    assert_eq!(song.bpm, 120.0);
    assert_eq!(song.time_signature, "4/4");
    assert!(song.tracks.is_empty());
    assert!(song.clips.is_empty());
    assert!(song.section_markers.is_empty());
}

#[test]
fn project_revision_changes_after_mutating_the_song_structure() {
    let mut session = session_with_song_dir("project-revision-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let initial_snapshot = session.snapshot();

    let updated_snapshot = session
        .move_clip("clip_1", 4.25, &audio)
        .expect("clip should move");

    assert!(updated_snapshot.project_revision > initial_snapshot.project_revision);
}

#[test]
fn undo_and_redo_restore_song_state() {
    let mut session = session_with_song_dir("undo-redo-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let moved_snapshot = session
        .move_clip("clip_1", 4.25, &audio)
        .expect("clip should move");
    let moved_song = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    assert!(moved_snapshot.project_revision > 0);
    assert!(moved_song
        .clips
        .iter()
        .find(|clip| clip.id == "clip_1")
        .map(|clip| (clip.timeline_start_seconds - 4.25).abs() < 0.0001)
        .unwrap_or(false));

    let undone_snapshot = session.undo_action(&audio).expect("undo should succeed");
    let undone_song = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    assert!(undone_snapshot.project_revision > moved_snapshot.project_revision);
    assert!(undone_song
        .clips
        .iter()
        .find(|clip| clip.id == "clip_1")
        .map(|clip| (clip.timeline_start_seconds - 1.0).abs() < 0.0001)
        .unwrap_or(false));

    let redone_snapshot = session.redo_action(&audio).expect("redo should succeed");
    let redone_song = session
        .song_view()
        .expect("song view should build")
        .expect("song should exist");
    assert!(redone_snapshot.project_revision > undone_snapshot.project_revision);
    assert!(redone_song
        .clips
        .iter()
        .find(|clip| clip.id == "clip_1")
        .map(|clip| (clip.timeline_start_seconds - 4.25).abs() < 0.0001)
        .unwrap_or(false));
}

#[test]
// Exercises the real engine's waveform cache counters; the no-link stub
// performs no analysis. Runs under `npm run test:native`.
#[cfg_attr(feature = "no-link", ignore = "requires real engine output")]
fn waveform_requests_reuse_the_in_memory_cache_after_song_load() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "waveform-cache-demo").expect("song dir should exist");
    let wav_path = song_dir.join("audio").join("test.wav");
    write_silent_test_wav(&wav_path, 6);
    generate_waveform_summary(&song_dir, "audio/test.wav").expect("waveform should generate");
    save_song(&song_dir, &demo_song()).expect("song should save");

    let mut session = DesktopSession::default();
    let audio = crate::audio::engine::AudioController::default();
    session
        .load_song_from_path(demo_song(), song_dir, &audio)
        .expect("song should load");

    let perf_after_load = session.performance_snapshot();
    let first_waveform = session
        .load_waveforms_internal(&["audio/test.wav".to_string()], None, None)
        .expect("waveform should load");
    let perf_after_first_request = session.performance_snapshot();
    let second_waveform = session
        .load_waveforms_internal(&["audio/test.wav".to_string()], None, None)
        .expect("waveform should load from cache");
    let perf_after_second_request = session.performance_snapshot();

    assert_eq!(first_waveform.len(), 1);
    assert_eq!(second_waveform.len(), 1);
    assert!(perf_after_load.waveform_cache_misses > 0);
    assert!(
        perf_after_second_request.waveform_cache_hits
            > perf_after_first_request.waveform_cache_hits
    );
}

#[test]
fn waveform_cache_miss_does_not_decode_inline() {
    // Regression guard for the post-import UI freeze: a cache MISS must NOT
    // be decoded synchronously (that held the session lock for seconds).
    // With no background queue wired, a miss now yields an EMPTY result
    // instead of decoding inline (which previously returned 1).
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "waveform-miss-demo").expect("song dir should exist");
    let wav_path = song_dir.join("audio").join("test.wav");
    write_silent_test_wav(&wav_path, 6);
    // NOTE: intentionally NO generate_waveform_summary() here, so the lookup
    // is a genuine cache miss.
    save_song(&song_dir, &demo_song()).expect("song should save");

    let mut session = DesktopSession::default();
    let audio = crate::audio::engine::AudioController::default();
    session
        .load_song_from_path(demo_song(), song_dir, &audio)
        .expect("song should load");

    let result = session
        .load_waveforms_internal(&["audio/test.wav".to_string()], None, None)
        .expect("call should succeed");

    // Old behavior decoded inline and returned 1; new behavior enqueues
    // (here: no queue) and returns nothing for the miss.
    assert!(
        result.is_empty(),
        "a cache miss must not be decoded synchronously"
    );
}

#[test]
fn waveform_queue_test_helper_tracks_pending() {
    // The test-only queue does not drain, so enqueued keys stay in_flight.
    // (We can't build a real AppHandle here, so this exercises the queue's
    // pending bookkeeping in isolation rather than through load_*_waveforms.)
    let queue = super::WaveformGenerationQueue::new_for_test();
    assert_eq!(queue.pending_count(), 0);
}

#[test]
fn prime_job_key_cannot_collide_with_a_waveform_key() {
    // Priming is deduplicated in the same in_flight set as per-file generation.
    // If the two key spaces could collide, a queued prime would swallow a real
    // waveform job for that file (or vice versa) and the waveform would never
    // be generated.
    let song_dir = std::path::Path::new("/songs/demo");
    let prime = super::prime_job_key(song_dir);

    for key in [
        "audio/test.wav",
        "prime",
        "",
        // The literal suffix, in case someone reuses the naming scheme.
        "\u{0}prime",
    ] {
        assert_ne!(
            prime,
            super::waveform_job_key(song_dir, key),
            "prime key must not collide with waveform key {key:?}"
        );
    }
}

#[test]
fn a_poll_budget_must_measure_elapsed_time_not_the_sum_of_sleeps() {
    // Regression guard for a real field bug. The waveform worker's poll loop
    // capped itself with `waited_ms += POLL_MS` on each iteration — counting
    // only the sleeps. Each iteration ALSO calls into the engine (taking its
    // state lock), which is nearly free on an idle machine and expensive on a
    // busy one. A log from a 4-core PC showed polls of 887-1218 ms against a
    // nominal 400 ms budget.
    //
    // This models both accounting styles against a loop whose non-sleep work is
    // as costly as the sleep, and pins that only the elapsed-time one honours
    // the budget.
    const BUDGET_MS: u64 = 40;
    const POLL_MS: u64 = 10;
    const WORK_MS: u64 = 10; // the contended lock acquisition

    // Buggy accounting: sum of sleeps only.
    let mut counted_ms = 0u64;
    let mut buggy_iterations = 0u64;
    while counted_ms < BUDGET_MS {
        std::thread::sleep(std::time::Duration::from_millis(POLL_MS));
        std::thread::sleep(std::time::Duration::from_millis(WORK_MS)); // "work"
        counted_ms += POLL_MS;
        buggy_iterations += 1;
    }

    // Fixed accounting: real elapsed time.
    let started = std::time::Instant::now();
    let mut fixed_iterations = 0u64;
    while (started.elapsed().as_millis() as u64) < BUDGET_MS {
        std::thread::sleep(std::time::Duration::from_millis(POLL_MS));
        std::thread::sleep(std::time::Duration::from_millis(WORK_MS));
        fixed_iterations += 1;
    }

    // Assert on loop decisions, not wall-clock upper bounds: a shared CI runner
    // may deschedule this process for an arbitrary amount of time. The old
    // counter always performs four iterations; elapsed accounting performs at
    // most two, and an external pause can only make it stop sooner.
    assert_eq!(buggy_iterations, BUDGET_MS / POLL_MS);
    assert!(
        fixed_iterations < buggy_iterations,
        "elapsed accounting used {fixed_iterations} iterations; sleep-only used {buggy_iterations}"
    );
}

#[test]
fn needs_prime_stops_asking_once_the_pass_is_queued_or_done() {
    // needs_prime gates cloning the whole Song under the session lock. The
    // frontend polls every ~600 ms for the life of the session, so answering
    // "yes" after the pass is queued (or finished) would re-clone a 25-stem
    // song on every poll and re-run a full prime for nothing.
    let queue = super::WaveformGenerationQueue::new_for_test();
    let song_dir = std::path::PathBuf::from("/songs/demo");
    let key = super::prime_job_key(&song_dir);

    // Nothing known yet: the pass is worth building.
    assert!(queue.needs_prime(Some(&song_dir)));

    // Queued / running: skip.
    queue.in_flight.lock().expect("lock").insert(key.clone());
    assert!(!queue.needs_prime(Some(&song_dir)));

    // Finished: still skip, for the rest of the session.
    queue.in_flight.lock().expect("lock").remove(&key);
    queue.primed.lock().expect("lock").insert(key);
    assert!(!queue.needs_prime(Some(&song_dir)));

    // A different song is unaffected.
    let other = std::path::PathBuf::from("/songs/other");
    assert!(queue.needs_prime(Some(&other)));

    // No song dir: nothing to prime.
    assert!(!queue.needs_prime(None));
}

#[test]
fn priming_is_deduplicated_per_song_dir() {
    // The frontend re-requests waveforms every ~600 ms while any are missing.
    // Priming a 25-stem song costs seconds, so without dedup every poll would
    // queue another full pass behind the one already running and the backlog
    // would grow faster than the worker drains it.
    let queue = super::WaveformGenerationQueue::new_for_test();
    let song_dir = std::path::PathBuf::from("/songs/demo");

    assert_eq!(queue.pending_count(), 0);

    // Two different songs each get a slot; repeats of either do not.
    let other_dir = std::path::PathBuf::from("/songs/other");
    {
        let mut in_flight = queue.in_flight.lock().expect("lock");
        assert!(in_flight.insert(super::prime_job_key(&song_dir)));
        assert!(!in_flight.insert(super::prime_job_key(&song_dir)));
        assert!(in_flight.insert(super::prime_job_key(&other_dir)));
    }

    assert_eq!(queue.pending_count(), 2);
}

#[test]
fn creating_a_section_marker_stays_in_memory_until_save() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir = create_song_folder(root.path(), "section-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &demo_song()).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(demo_song())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .create_section_marker(2.0, None, None, None, &audio)
        .expect("section marker should be created");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert_eq!(song_view.section_markers.len(), 1);
    assert_eq!(song_view.section_markers[0].name, "Marker 0");

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert!(saved_song.section_markers.is_empty());
}

#[test]
fn deleting_a_clip_stays_in_memory_until_save() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "clip-delete-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &demo_song()).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(demo_song())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .delete_clip("clip_1", &audio)
        .expect("clip should delete");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert!(song_view.clips.is_empty());

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.clips.len(), 1);
    assert_eq!(session.engine.playback_state(), PlaybackState::Stopped);
}

#[test]
fn deleting_the_last_clip_shrinks_song_duration_even_if_markers_remain() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "clip-delete-shrink-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");

    let mut song = demo_song();
    song.section_markers.push(Marker { owner_region_id: None,
        id: "section_far".into(),
        name: "Far".into(),
        start_seconds: 6.0,
        digit: None,
        kind: MarkerKind::Custom,
        variant: None,
        color: None,
        category_override: None,
        cue_name: None,
    });
    save_song(&song_dir, &song).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(song)
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .delete_clip("clip_1", &audio)
        .expect("clip should delete");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert!(song_view.clips.is_empty());
    assert_eq!(song_view.duration_seconds, 1.0);
    assert_eq!(song_view.section_markers.len(), 1);
    assert_eq!(song_view.section_markers[0].start_seconds, 6.0);
}

#[test]
fn updating_a_clip_window_stays_in_memory_until_save() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "clip-window-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");

    let wav_path = song_dir.join("audio").join("test.wav");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 44_100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&wav_path, spec).expect("wav should be created");
    for _ in 0..(44_100 * 8) {
        writer.write_sample(0_i16).expect("sample should write");
        writer.write_sample(0_i16).expect("sample should write");
    }
    writer.finalize().expect("wav should finalize");
    save_song(&song_dir, &demo_song()).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(demo_song())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .update_clip_window("clip_1", 2.0, 1.5, 2.25, &audio)
        .expect("clip window should update");
    let updated_clip = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist")
        .clips
        .into_iter()
        .find(|clip| clip.id == "clip_1")
        .expect("updated clip should exist");

    assert!(snapshot.project_revision > 0);
    assert_eq!(updated_clip.timeline_start_seconds, 2.0);
    assert_eq!(updated_clip.source_start_seconds, 1.5);
    assert_eq!(updated_clip.duration_seconds, 2.25);

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.clips[0].timeline_start_seconds, 1.0);
    assert_eq!(saved_song.clips[0].source_start_seconds, 0.0);
    assert_eq!(saved_song.clips[0].duration_seconds, 4.0);
}

#[test]
fn duplicating_a_clip_stays_in_memory_until_save() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "clip-duplicate-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &demo_song()).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(demo_song())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .duplicate_clip("clip_1", 6.0, &audio)
        .expect("clip should duplicate");
    let snapshot_song = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");
    assert_eq!(snapshot.project_revision, snapshot_song.project_revision);
    assert_eq!(snapshot_song.clips.len(), 2);
    assert!(snapshot_song
        .clips
        .iter()
        .any(|clip| clip.id != "clip_1" && clip.timeline_start_seconds == 6.0));
    let duplicated_clip = snapshot_song
        .clips
        .iter()
        .find(|clip| clip.id != "clip_1")
        .expect("duplicated clip should exist");
    assert_eq!(duplicated_clip.file_path, "audio/test.wav");
    assert_eq!(
        fs::read_dir(song_dir.join("audio"))
            .expect("audio dir should be readable")
            .count(),
        0
    );

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.clips.len(), 1);
}

#[test]
// Pre-dates the clip-inside-region invariant: it duplicates a clip to a
// position outside every region, which save_song now rejects. Kept for
// reference until the region/clip duplication behaviour is revisited.
#[ignore = "scenario invalid under the clip-inside-region invariant; revisit duplication behaviour"]
fn duplicating_a_clip_does_not_stretch_the_last_region() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir = create_song_folder(root.path(), "clip-duplicate-region-demo")
        .expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");

    let mut song = demo_song();
    song.regions[0].end_seconds = 2.0;
    // Shrink the clip to fit inside the shortened region ([0, 2]) so the
    // starting song is valid; the test then checks that duplicating the
    // clip past the region does not stretch the region.
    song.clips[0].timeline_start_seconds = 0.0;
    song.clips[0].duration_seconds = 2.0;
    save_song(&song_dir, &song).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(song)
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .duplicate_clip("clip_1", 6.0, &audio)
        .expect("clip should duplicate without stretching regions");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert!(snapshot.project_revision > 0);
    assert_eq!(song_view.duration_seconds, 10.0);
    assert_eq!(song_view.regions.len(), 1);
    assert_eq!(song_view.regions[0].end_seconds, 2.0);
}

#[test]
fn scheduling_and_cancelling_a_section_jump_updates_snapshot() {
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(demo_song_with_section())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let scheduled_snapshot = session
        .schedule_marker_jump(
            "section_1",
            JumpTrigger::AfterBars(6),
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    let pending_jump = scheduled_snapshot
        .pending_marker_jump
        .expect("pending jump should exist");
    assert_eq!(pending_jump.target_marker_id, "section_1");
    assert_eq!(pending_jump.target_marker_name, "Intro");
    assert_eq!(pending_jump.trigger, "after_bars:6");

    let cancelled_snapshot = session
        .cancel_marker_jump(&audio)
        .expect("jump should cancel");
    assert!(cancelled_snapshot.pending_marker_jump.is_none());
}

#[test]
fn scheduling_after_bars_across_regions_exposes_cumulative_execute_time_in_snapshot() {
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(demo_song_with_region_changes_and_sections())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    session.seek(7.0, &audio).expect("seek should work");

    let snapshot = session
        .schedule_marker_jump(
            "section_2",
            JumpTrigger::AfterBars(2),
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    let pending_jump = snapshot
        .pending_marker_jump
        .expect("pending jump should exist");
    assert_eq!(pending_jump.target_marker_id, "section_2");
    assert_eq!(pending_jump.target_marker_name, "Outro");
    assert_eq!(pending_jump.trigger, "after_bars:2");
    assert!((pending_jump.execute_at_seconds - 10.0).abs() < 0.0001);
}

#[test]
fn transport_only_updates_preserve_cross_region_after_bars_schedule() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir = create_song_folder(root.path(), "transport-only-cross-region-pending-jump")
        .expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir);
    session
        .engine
        .load_song(demo_song_with_region_changes_and_sections())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    session.seek(7.0, &audio).expect("seek should work");
    session
        .schedule_marker_jump(
            "section_2",
            JumpTrigger::AfterBars(2),
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    let snapshot = session
        .update_section_marker("section_1", "Intro B", 1.0, None, &audio)
        .expect("section marker update should succeed");

    let pending_jump = snapshot
        .pending_marker_jump
        .expect("pending jump should survive transport-only change");
    assert_eq!(pending_jump.target_marker_id, "section_2");
    assert_eq!(pending_jump.target_marker_name, "Outro");
    assert_eq!(pending_jump.trigger, "after_bars:2");
    assert!((pending_jump.execute_at_seconds - 10.0).abs() < 0.0001);
}

#[test]
fn moving_a_marker_and_changing_its_lane_in_one_drag_stores_both() {
    // Reported: dragging a section marker sideways and THEN down into the cue
    // row left it still announcing with a count-in. A drag that changes both
    // position and lane arrives as a single update, so both must stick.
    // Con carpeta de cancion: `update_section_marker` persiste el cambio, y sin
    // `song_dir` falla con NoSongLoaded antes de llegar a lo que se comprueba.
    let mut session = session_with_song_dir("marker-move-and-lane", demo_song_with_section());
    let audio = crate::audio::engine::AudioController::default();

    session
        .update_section_marker(
            "section_1",
            "Intro",
            3.5,
            Some(libretracks_core::MarkerCategory::Cue),
            &audio,
        )
        .expect("move + lane change should succeed");

    let marker = session
        .engine
        .song()
        .and_then(|song| song.section_markers.first())
        .cloned()
        .expect("marker should exist");
    assert!(
        (marker.start_seconds - 3.5).abs() < 1e-6,
        "position should move, got {}",
        marker.start_seconds
    );
    assert_eq!(
        marker.category_override,
        Some(libretracks_core::MarkerCategory::Cue),
        "the lane change must survive alongside the move"
    );
    assert_eq!(marker.category(), libretracks_core::MarkerCategory::Cue);
}

#[test]
fn dragging_a_marker_to_the_other_lane_stores_a_category_override() {
    // Idem: `update_section_marker` persiste, asi que necesita carpeta.
    let mut session = session_with_song_dir("marker-lane-override", demo_song_with_section());
    let audio = crate::audio::engine::AudioController::default();

    // A move with no lane change must not invent an override.
    session
        .update_section_marker("section_1", "Intro", 1.0, None, &audio)
        .expect("plain move should succeed");
    let marker = session
        .engine
        .song()
        .and_then(|song| song.section_markers.first())
        .cloned()
        .expect("marker should exist");
    assert_eq!(marker.category_override, None);
    assert_eq!(marker.category(), libretracks_core::MarkerCategory::Section);

    // Dropped into the cue row: stored, and it now governs the category.
    session
        .update_section_marker(
            "section_1",
            "Intro",
            1.0,
            Some(libretracks_core::MarkerCategory::Cue),
            &audio,
        )
        .expect("lane change should succeed");
    let marker = session
        .engine
        .song()
        .and_then(|song| song.section_markers.first())
        .cloned()
        .expect("marker should exist");
    assert_eq!(
        marker.category_override,
        Some(libretracks_core::MarkerCategory::Cue)
    );
    assert_eq!(marker.category(), libretracks_core::MarkerCategory::Cue);

    // Dropped back where its kind belongs: the override is cleared rather than
    // pinned, so the marker follows its kind again.
    session
        .update_section_marker(
            "section_1",
            "Intro",
            1.0,
            Some(libretracks_core::MarkerCategory::Section),
            &audio,
        )
        .expect("lane change back should succeed");
    let marker = session
        .engine
        .song()
        .and_then(|song| song.section_markers.first())
        .cloned()
        .expect("marker should exist");
    assert_eq!(marker.category_override, None);
}

#[test]
fn scheduling_an_immediate_section_jump_updates_position_and_current_marker() {
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(demo_song_with_section())
        .expect("song should load into engine");
    session.engine.seek(0.0).expect("seek should work");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .schedule_marker_jump(
            "section_1",
            JumpTrigger::Immediate,
            TransitionType::Instant,
            &audio,
        )
        .expect("immediate jump should execute");

    assert!(snapshot.pending_marker_jump.is_none());
    assert_eq!(snapshot.position_seconds, 1.0);
    assert_eq!(
        snapshot
            .current_marker
            .expect("current marker should exist")
            .name,
        "Intro"
    );
}

#[test]
fn transport_only_updates_preserve_pending_jump_when_target_survives() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir = create_song_folder(root.path(), "transport-only-pending-jump")
        .expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir);
    session
        .engine
        .load_song(demo_song_with_two_sections())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    session
        .schedule_marker_jump(
            "section_2",
            JumpTrigger::NextMarker,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    let snapshot = session
        .update_section_marker("section_1", "Intro B", 1.0, None, &audio)
        .expect("section marker update should succeed");

    let pending_jump = snapshot
        .pending_marker_jump
        .expect("pending jump should survive transport-only change");
    assert_eq!(pending_jump.target_marker_id, "section_2");
    assert_eq!(pending_jump.target_marker_name, "Verse");
    assert_eq!(pending_jump.trigger, "next_marker");
}

#[test]
fn transport_only_updates_drop_pending_jump_when_target_moves_before_position() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir = create_song_folder(root.path(), "transport-only-stale-pending-jump")
        .expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir);
    session
        .engine
        .load_song(demo_song_with_two_sections())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    session.seek(5.0, &audio).expect("seek should work");
    session
        .schedule_marker_jump(
            "section_2",
            JumpTrigger::NextMarker,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    let snapshot = session
        .update_section_marker("section_2", "Verse", 3.0, None, &audio)
        .expect("section marker update should succeed");

    assert_eq!(snapshot.position_seconds, 5.0);
    assert!(snapshot.pending_marker_jump.is_none());
}

#[test]
fn deleting_target_section_clears_pending_jump() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir = create_song_folder(root.path(), "delete-target-pending-jump")
        .expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir);
    session
        .engine
        .load_song(demo_song_with_two_sections())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    session
        .schedule_marker_jump(
            "section_2",
            JumpTrigger::AfterBars(2),
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    let snapshot = session
        .delete_section_marker("section_2", &audio)
        .expect("target section marker should delete");

    assert!(snapshot.pending_marker_jump.is_none());
}

#[test]
fn seek_to_pending_jump_target_clears_pending_jump_in_snapshot() {
    let mut session = DesktopSession::default();
    session
        .engine
        .load_song(demo_song_with_two_sections())
        .expect("song should load into engine");
    session.engine.seek(1.5).expect("seek should work");

    let audio = crate::audio::engine::AudioController::default();
    session
        .schedule_marker_jump(
            "section_2",
            JumpTrigger::NextMarker,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should schedule");

    let snapshot = session
        .seek(4.0, &audio)
        .expect("seek should clear pending jump");

    assert_eq!(snapshot.position_seconds, 4.0);
    assert!(snapshot.pending_marker_jump.is_none());
    assert_eq!(
        snapshot.transport_clock.last_seek_position_seconds,
        Some(4.0)
    );
}

#[test]
fn updating_a_section_marker_stays_in_memory_until_save() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "section-update-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &demo_song_with_section()).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(demo_song_with_section())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .update_section_marker("section_1", "Verse", 2.5, None, &audio)
        .expect("section marker should update");
    let updated_section = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist")
        .section_markers
        .into_iter()
        .find(|section| section.id == "section_1")
        .expect("updated section should exist");
    assert!(snapshot.project_revision > 0);
    assert_eq!(updated_section.name, "Verse");
    assert_eq!(updated_section.start_seconds, 2.5);

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.section_markers[0].name, "Intro");
    assert_eq!(saved_song.section_markers[0].start_seconds, 1.0);
}

#[test]
fn deleting_a_section_marker_stays_in_memory_until_save() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "section-delete-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &demo_song_with_section()).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(demo_song_with_section())
        .expect("song should load into engine");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .delete_section_marker("section_1", &audio)
        .expect("section marker should delete");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert!(song_view.section_markers.is_empty());

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.section_markers.len(), 1);
}

#[test]
fn creating_a_song_region_splits_the_existing_range() {
    // No clips: splitting the single region at 2..5 would otherwise leave
    // demo_song's [1, 5] clip crossing the new boundary. This test checks
    // region-split geometry, so an empty timeline is the right fixture.
    let mut song = demo_song();
    song.clips.clear();
    let mut session = session_with_song_dir("region-create-demo", song);
    let song_dir = session.song_dir.clone().expect("song dir should exist");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .create_song_region(2.0, 5.0, &audio)
        .expect("song region should be created");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");
    let created_region = song_view
        .regions
        .iter()
        .find(|region| region.start_seconds == 2.0 && region.end_seconds == 5.0)
        .expect("created region should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert_eq!(song_view.regions.len(), 3);
    // One region already exists, so the new one is named "Song 2".
    assert_eq!(created_region.name, "Song 2");

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.regions.len(), 1);
}

#[test]
fn creating_a_song_region_beyond_song_duration_preserves_its_bounds() {
    let mut session = session_with_song_dir("region-beyond-duration-demo", demo_song());
    let song_dir = session.song_dir.clone().expect("song dir should exist");

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .create_song_region(12.0, 24.0, &audio)
        .expect("song region should be created beyond song duration");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");
    let created_region = song_view
        .regions
        .iter()
        .find(|region| region.start_seconds == 12.0 && region.end_seconds == 24.0)
        .expect("created region should exist");

    assert!(snapshot.project_revision > 0);
    // La cancion se estira para envolver la region. Este test esperaba 12.0,
    // que era el comportamiento de antes de `refresh_song_duration` en
    // `create_song_region`: dejar la duracion corta guardaba una sesion que
    // luego el validador del motor se negaba a abrir ("Region X is outside its
    // song"). Nadie lo vio porque el arnes de tests de este crate no arrancaba.
    assert_eq!(song_view.duration_seconds, 24.0);
    assert_eq!(song_view.regions.len(), 2);
    // One region already exists, so the new one is named "Song 2".
    assert_eq!(created_region.name, "Song 2");

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.regions.len(), 1);
    assert_eq!(saved_song.regions[0].end_seconds, 12.0);
}

#[test]
fn updating_a_song_region_reflows_neighbors_and_preserves_coverage() {
    let mut session = session_with_song_dir(
        "region-update-demo",
        demo_song_with_region_changes_and_sections(),
    );

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .update_song_region("region_2", "Song B", 6.0, 16.0, &audio)
        .expect("song region should update");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");
    let updated_region = song_view
        .regions
        .iter()
        .find(|region| region.id == "region_2")
        .expect("updated region should exist");

    assert!(snapshot.project_revision > 0);
    assert_eq!(song_view.regions.len(), 3);
    assert_eq!(song_view.regions[0].start_seconds, 0.0);
    assert_eq!(song_view.regions[0].end_seconds, 6.0);
    assert_eq!(updated_region.name, "Song B");
    assert_eq!(updated_region.start_seconds, 6.0);
    assert_eq!(updated_region.end_seconds, 16.0);
    assert_eq!(song_view.regions[2].start_seconds, 16.0);
    assert_eq!(song_view.regions[2].end_seconds, 18.0);
}

#[test]
fn deleting_a_song_region_preserves_neighbor_region_bounds() {
    let mut session = session_with_song_dir(
        "region-delete-demo",
        demo_song_with_region_changes_and_sections(),
    );

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .delete_song_region("region_2", &audio)
        .expect("song region should delete");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert_eq!(song_view.regions.len(), 2);
    assert_eq!(song_view.regions[0].id, "region_1");
    assert_eq!(song_view.regions[0].start_seconds, 0.0);
    assert_eq!(song_view.regions[0].end_seconds, 8.0);
    assert_eq!(song_view.regions[1].id, "region_3");
    assert_eq!(song_view.regions[1].start_seconds, 14.0);
    assert_eq!(song_view.regions[1].end_seconds, 18.0);
}

#[test]
fn splitting_a_song_region_divides_it_in_two_at_the_cursor() {
    let mut session = session_with_song_dir(
        "region-split-demo",
        demo_song_with_region_changes_and_sections(),
    );
    let audio = crate::audio::engine::AudioController::default();

    // region_1 "Intro" spans [0, 8]. Split at 4s (no warp, so view==source).
    session
        .split_song_region("region_1", 4.0, &audio)
        .expect("region should split");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    // Now four regions; the split halves are contiguous and tile [0, 8].
    assert_eq!(song_view.regions.len(), 4);
    let left = song_view
        .regions
        .iter()
        .find(|r| r.id == "region_1")
        .expect("left half keeps the original id");
    assert_eq!(left.start_seconds, 0.0);
    assert_eq!(left.end_seconds, 4.0);
    assert_eq!(left.name, "Intro");

    let right = song_view
        .regions
        .iter()
        .find(|r| (r.start_seconds - 4.0).abs() < 0.0001 && r.id != "region_1")
        .expect("right half exists at the cut");
    assert_eq!(right.end_seconds, 8.0);
    assert_eq!(right.name, "Intro (2)");

    // The clip at [1,5] crossed the cut at 4, so it was split into [1,4] and
    // [4,5] — each half now sits entirely inside one song (no clip straddles
    // the new boundary, which the engine would reject).
    assert_eq!(song_view.clips.len(), 2);
    let mut starts: Vec<f64> = song_view
        .clips
        .iter()
        .map(|clip| clip.timeline_start_seconds)
        .collect();
    starts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert!((starts[0] - 1.0).abs() < 0.0001);
    assert!((starts[1] - 4.0).abs() < 0.0001);
    let total: f64 = song_view.clips.iter().map(|c| c.duration_seconds).sum();
    assert!(
        (total - 4.0).abs() < 0.0001,
        "no audio lost: 1..5 = 4s total"
    );
}

#[test]
fn splitting_a_song_after_a_stretched_song_cuts_its_clips_at_the_cursor() {
    // Issue: varias canciones con distinto BPM, warp/transposición. Los clips
    // se guardan en tiempo de fuente; el cursor llega en tiempo de vista. Con
    // una canción estirada delante, los dos relojes se separan y el corte de
    // los clips caía antes que el de la canción.
    let mut song = demo_song_with_region_changes_and_sections();
    // +12 semitonos sin warp → varispeed ×2: region_1 [0,8] dura 4s en vista,
    // así que region_2 [8,14] se ve en [4,10].
    song.regions[0].transpose_semitones = 12;
    song.clips[0].timeline_start_seconds = 9.0;
    song.clips[0].duration_seconds = 4.0;
    let mut session = session_with_song_dir("region-split-after-stretch", song);
    let audio = crate::audio::engine::AudioController::default();

    // Vista 6 = fuente 10, dentro del clip [9,13].
    session
        .split_song_region("region_2", 6.0, &audio)
        .expect("region should split");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    let right = song_view
        .regions
        .iter()
        .find(|r| r.name == "Bridge (2)")
        .expect("right half exists");
    assert!((right.start_seconds - 6.0).abs() < 0.0001);

    let mut clips: Vec<(f64, f64)> = song_view
        .clips
        .iter()
        .map(|clip| (clip.timeline_start_seconds, clip.source_start_seconds))
        .collect();
    clips.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    assert_eq!(clips.len(), 2, "the clip crossing the cut is split");
    assert!((clips[0].0 - 5.0).abs() < 0.0001);
    assert!((clips[1].0 - 6.0).abs() < 0.0001, "cut lands on the cursor");
    assert!(
        (clips[1].1 - (clips[0].1 + 1.0)).abs() < 0.0001,
        "right half resumes the audio 1 source second later"
    );
}

#[test]
fn splitting_a_song_region_outside_its_range_is_rejected() {
    let mut session = session_with_song_dir(
        "region-split-invalid",
        demo_song_with_region_changes_and_sections(),
    );
    let audio = crate::audio::engine::AudioController::default();

    // 12s is inside region_2, not region_1 → splitting region_1 there is invalid.
    let result = session.split_song_region("region_1", 12.0, &audio);
    assert!(matches!(
        result,
        Err(crate::infra::error::DesktopError::InvalidSplitPoint)
    ));

    // Region layout is untouched.
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");
    assert_eq!(song_view.regions.len(), 3);
}

#[test]
fn resolve_external_insert_keeps_free_position_but_bumps_overlap_to_setlist_end() {
    // Regions span [0,8], [8,14], [14,18] (duration 18).
    let session = session_with_song_dir(
        "external-insert-resolve",
        demo_song_with_region_changes_and_sections(),
    );

    // A 5s project dropped at 30s is past everything → no overlap → kept.
    assert!((session.resolve_external_insert_seconds(30.0, 5.0) - 30.0).abs() < 0.0001);

    // A 5s project dropped at 10s would cover [10,15], overlapping region_2
    // and region_3 → bumped to the setlist end (> 18).
    let bumped = session.resolve_external_insert_seconds(10.0, 5.0);
    assert!(
        bumped >= 18.0,
        "overlap should push the insert past the setlist end (18s), got {bumped}"
    );
}

#[test]
fn reconcile_regions_and_clips_keeps_a_clip_from_crossing_into_the_next_song() {
    // Two songs [0,100] and [100,200]. A clip in the first song is a hair
    // longer than the region end (100.05), which without reconciliation would
    // cross into the second song — the exact "clip spans the boundary" import
    // error (Reaper region end vs. audio item length mismatch).
    let mut song = demo_song();
    song.regions = vec![
        SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: "a".into(),
            name: "A".into(),
            start_seconds: 0.0,
            end_seconds: 100.0,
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
            id: "b".into(),
            name: "B".into(),
            start_seconds: 100.0,
            end_seconds: 200.0,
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
    ];
    song.clips = vec![Clip { owner_region_id: None,
        id: "c".into(),
        track_id: song.tracks[0].id.clone(),
        file_path: "audio/x.wav".into(),
        timeline_start_seconds: 0.0,
        source_start_seconds: 0.0,
        duration_seconds: 100.05,
        gain: 1.0,
        fade_in_seconds: None,
        fade_out_seconds: None,
        fade_in_curve: None,
        fade_out_curve: None,
        color: None,
    }];

    reconcile_regions_and_clips(&mut song);

    // The overrunning clip was split at the 100s boundary, so no clip crosses.
    for clip in &song.clips {
        let clip_end = clip.timeline_start_seconds + clip.duration_seconds;
        let crosses = song.regions.iter().any(|region| {
            clip.timeline_start_seconds < region.start_seconds - 0.0001
                && clip_end > region.start_seconds + 0.0001
        });
        assert!(
            !crosses,
            "no clip may cross a region boundary after reconcile"
        );
    }
    // First region still ends at/under the next region's start.
    assert!(song.regions[0].end_seconds <= 100.0 + 0.0001);
}

#[test]
fn deleting_a_song_region_evicts_section_markers_inside_its_range() {
    // Regression: section markers used to survive their song's deletion,
    // leaving an orphan marker whose frame fell outside any remaining song
    // range. The next LoadSession then failed C++ validation with
    // "Marker X is outside its song", so the user could only delete a song
    // after manually removing every marker first.
    let mut session = session_with_song_dir(
        "region-delete-section-markers",
        demo_song_with_region_changes_and_sections(),
    );

    let audio = crate::audio::engine::AudioController::default();
    // section_2 lives at 15.0s, inside region_3 ([14, 18]); section_1 at
    // 1.0s is inside region_1 and must be untouched.
    session
        .delete_song_region("region_3", &audio)
        .expect("song region should delete");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    let section_ids: Vec<&str> = song_view
        .section_markers
        .iter()
        .map(|marker| marker.id.as_str())
        .collect();
    assert_eq!(
        section_ids,
        vec!["section_1"],
        "the marker inside the deleted region should be evicted, the other kept"
    );
}

#[test]
fn deleting_the_last_song_region_leaves_the_song_without_regions() {
    let mut session = session_with_song_dir("region-delete-last-demo", demo_song_with_section());

    let audio = crate::audio::engine::AudioController::default();
    let snapshot = session
        .delete_song_region("region_1", &audio)
        .expect("last song region should delete");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert!(song_view.regions.is_empty());
}

#[test]
fn updating_song_tempo_without_regions_does_not_create_one() {
    let mut session = session_with_song_dir("song-tempo-without-regions", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    {
        let song = session.engine.song_mut().expect("song should exist");
        song.regions.clear();
    }

    let snapshot = session
        .update_song_tempo(148.0, &audio)
        .expect("song tempo update should not fail without regions");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert!(snapshot.project_revision > 0);
    assert!(song_view.regions.is_empty());
    assert_eq!(song_view.bpm, 148.0);
    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.transport_timing_update_count, 1);
    assert_eq!(
        diagnostics.session_rebuild_count, 0,
        "tempo commits must refresh native timing without reloading sources"
    );
}

#[test]
fn updating_song_tempo_preserves_existing_tempo_markers_while_updating_the_base_bpm() {
    let mut session = session_with_song_dir("song-tempo-reset-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .upsert_song_tempo_marker(12.0, 91.0, &audio)
        .expect("tempo marker should be created");

    let snapshot = session
        .update_song_tempo(91.0, &audio)
        .expect("song tempo should update");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert_eq!(song_view.bpm, 91.0);
    assert_eq!(song_view.tempo_markers.len(), 1);
    assert!((song_view.tempo_markers[0].start_seconds - 12.0).abs() < 0.0001);
    assert!((song_view.tempo_markers[0].bpm - 91.0).abs() < 0.0001);
}

#[test]
fn disabling_region_warp_restores_timeline_bpm_to_source_bpm() {
    let mut session = session_with_song_dir("region-warp-disable-bpm-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .update_song_tempo(91.0, &audio)
        .expect("source tempo should update");
    session
        .update_song_region_warp("region_1", true, Some(91.0), &audio)
        .expect("warp should enable");
    session
        .update_song_tempo(100.0, &audio)
        .expect("timeline tempo should update while warped");
    session
        .update_song_region_warp("region_1", false, None, &audio)
        .expect("warp should disable");

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(song_view.bpm, 91.0);
    assert_eq!(song_view.regions[0].warp_enabled, false);
    assert_eq!(song_view.regions[0].warp_source_bpm, Some(91.0));
}

#[test]
fn changing_warped_region_tempo_keeps_following_song_on_downbeat() {
    let mut song = demo_song();
    song.bpm = 120.0;
    song.time_signature = "4/4".into();
    song.tempo_markers = vec![
        TempoMarker {
            id: "tempo_middle".into(),
            start_seconds: 10.0,
            bpm: 130.0,
            ramp: false,
            source_bpm: None,
        },
        TempoMarker {
            id: "tempo_following".into(),
            start_seconds: 17.384615384615387,
            bpm: 140.0,
            ramp: false,
            source_bpm: None,
        },
    ];
    song.regions = vec![
        SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: "region_intro".into(),
            name: "Intro".into(),
            start_seconds: 0.0,
            end_seconds: 9.0,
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
            id: "region_middle".into(),
            name: "Warped".into(),
            start_seconds: 10.0,
            end_seconds: 17.0,
            transpose_semitones: 0,
            warp_enabled: true,
            warp_source_bpm: Some(130.0),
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
            id: "region_following".into(),
            name: "Following".into(),
            start_seconds: 17.384615384615387,
            end_seconds: 25.0,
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
    ];
    song.clips = vec![
        Clip { owner_region_id: None,
            id: "clip_middle".into(),
            track_id: "track_1".into(),
            file_path: "audio/middle.wav".into(),
            timeline_start_seconds: 10.0,
            source_start_seconds: 0.0,
            duration_seconds: 7.0,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        },
        Clip { owner_region_id: None,
            id: "clip_following".into(),
            track_id: "track_1".into(),
            file_path: "audio/following.wav".into(),
            timeline_start_seconds: 17.384615384615387,
            source_start_seconds: 0.0,
            duration_seconds: 7.0,
            gain: 1.0,
            fade_in_seconds: None,
            fade_out_seconds: None,
            fade_in_curve: None,
            fade_out_curve: None,
            color: None,
        },
    ];

    let previous_song = song.clone();
    song.tempo_markers[0].bpm = 110.0;
    realign_regions_after_warp_tempo_change(&previous_song, &mut song);

    let middle = song
        .regions
        .iter()
        .find(|region| region.id == "region_middle")
        .expect("middle region");
    let following = song
        .regions
        .iter()
        .find(|region| region.id == "region_following")
        .expect("following region");
    let following_clip = song
        .clips
        .iter()
        .find(|clip| clip.id == "clip_following")
        .expect("following clip");
    let following_tempo = song
        .tempo_markers
        .iter()
        .find(|marker| marker.id == "tempo_following")
        .expect("following tempo marker");

    let expected_view_start = next_downbeat_after_in_view_timeline(
        &song,
        warp_timeline_seconds_at(&song, middle.end_seconds),
    );
    let actual_view_start = warp_timeline_seconds_at(&song, following.start_seconds);
    assert!((actual_view_start - expected_view_start).abs() < 0.0001);
    assert!((following.start_seconds - following_clip.timeline_start_seconds).abs() < 0.0001);
    assert!((following.start_seconds - following_tempo.start_seconds).abs() < 0.0001);
    assert!(following.start_seconds > 17.384615384615387);
    validate_song(&song).expect("realigned song should validate");
}

#[test]
fn updating_song_time_signature_preserves_existing_time_signature_markers() {
    let mut session = session_with_song_dir("song-time-signature-reset-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .upsert_song_time_signature_marker(8.0, "3/4", &audio)
        .expect("time signature marker should be created");

    let snapshot = session
        .update_song_time_signature("6/8", &audio)
        .expect("song time signature should update");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert_eq!(snapshot.project_revision, song_view.project_revision);
    assert_eq!(song_view.time_signature, "6/8");
    assert_eq!(song_view.time_signature_markers.len(), 1);
    assert!((song_view.time_signature_markers[0].start_seconds - 8.0).abs() < 0.0001);
    assert_eq!(song_view.time_signature_markers[0].signature, "3/4");
}

#[test]
fn creating_a_section_marker_beyond_song_duration_preserves_its_position() {
    let mut session = session_with_song_dir("section-beyond-duration-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let snapshot = session
        .create_section_marker(24.0, None, None, None, &audio)
        .expect("section marker should be created beyond song duration");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert!(snapshot.project_revision > 0);
    assert_eq!(song_view.duration_seconds, 12.0);
    assert_eq!(song_view.section_markers.len(), 1);
    assert_eq!(song_view.section_markers[0].start_seconds, 24.0);
}

#[test]
fn creating_a_tempo_marker_beyond_song_duration_preserves_its_position() {
    let mut session = session_with_song_dir("tempo-beyond-duration-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let snapshot = session
        .upsert_song_tempo_marker(24.0, 91.0, &audio)
        .expect("tempo marker should be created beyond song duration");
    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");

    assert!(snapshot.project_revision > 0);
    assert_eq!(song_view.duration_seconds, 12.0);
    assert_eq!(song_view.tempo_markers.len(), 1);
    assert_eq!(song_view.tempo_markers[0].start_seconds, 24.0);
    assert_eq!(song_view.tempo_markers[0].bpm, 91.0);
}

// ── Phase 9: section marker MixerOnly path ────────────────────────────────

#[test]
fn section_marker_create_does_not_trigger_session_rebuild() {
    // Section markers are Rust-model-only — C++ must not receive a LoadSession.
    // Verified by checking that realtime_command_count stays at zero (no commands sent).
    let mut session = session_with_song_dir("section-create-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let initial_revision = session.snapshot().project_revision;

    let snapshot = session
        .create_section_marker(2.5, None, None, None, &audio)
        .expect("section marker should be created");

    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.live_mix_realtime_command_count, 0);
    assert_eq!(diagnostics.session_rebuild_count, 0);
    // Revision bumps (model changed) but no realtime commands were sent.
    assert!(snapshot.project_revision > initial_revision);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    assert_eq!(song_view.section_markers.len(), 1);
    assert_eq!(song_view.section_markers[0].start_seconds, 2.5);
}

#[test]
fn section_marker_update_does_not_trigger_session_rebuild() {
    let mut session = session_with_song_dir("section-update-demo", demo_song_with_section());
    let audio = crate::audio::engine::AudioController::default();

    session
        .update_section_marker("section_1", "Verse", 3.0, None, &audio)
        .expect("section marker update should succeed");

    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.live_mix_realtime_command_count, 0);
    assert_eq!(diagnostics.session_rebuild_count, 0);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    assert_eq!(song_view.section_markers[0].name, "Verse");
    assert_eq!(song_view.section_markers[0].start_seconds, 3.0);
}

#[test]
fn section_marker_delete_does_not_trigger_session_rebuild() {
    let mut session = session_with_song_dir("section-delete-demo", demo_song_with_section());
    let audio = crate::audio::engine::AudioController::default();

    session
        .delete_section_marker("section_1", &audio)
        .expect("section marker deletion should succeed");

    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.live_mix_realtime_command_count, 0);
    assert_eq!(diagnostics.session_rebuild_count, 0);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    assert_eq!(song_view.section_markers.len(), 0);
}

#[test]
fn section_marker_assign_digit_does_not_trigger_session_rebuild() {
    let mut session = session_with_song_dir("section-digit-demo", demo_song_with_section());
    let audio = crate::audio::engine::AudioController::default();

    session
        .assign_section_marker_digit("section_1", Some(3), &audio)
        .expect("assign digit should succeed");

    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.live_mix_realtime_command_count, 0);
    assert_eq!(diagnostics.session_rebuild_count, 0);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    assert_eq!(song_view.section_markers[0].digit, Some(3));
}

#[test]
fn set_section_marker_kind_updates_kind_without_session_rebuild() {
    let mut session = session_with_song_dir("section-kind-demo", demo_song_with_section());
    let audio = crate::audio::engine::AudioController::default();

    session
        .set_section_marker_kind("section_1", MarkerKind::Chorus, Some(2), None, &audio)
        .expect("set kind should succeed");

    // Changing kind/variant is a live marker update for the voice guide, not
    // a full session rebuild (which would interrupt playback).
    let diagnostics = audio.realtime_control_diagnostics();
    assert_eq!(diagnostics.session_rebuild_count, 0);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    assert_eq!(song_view.section_markers[0].kind, MarkerKind::Chorus);
    assert_eq!(song_view.section_markers[0].variant, Some(2));
}

#[test]
fn set_section_marker_kind_rejects_unknown_section() {
    let mut session = session_with_song_dir("section-kind-missing", demo_song_with_section());
    let audio = crate::audio::engine::AudioController::default();

    let result = session.set_section_marker_kind("nope", MarkerKind::Verse, None, None, &audio);
    assert!(matches!(
        result,
        Err(crate::infra::error::DesktopError::SectionNotFound(_))
    ));
}

// ── Phase 5: set_track_transpose_enabled_realtime path ───────────────────

#[test]
fn transpose_enabled_toggle_sends_realtime_command_not_load_session() {
    let mut session = session_with_song_dir("transpose-enabled-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let initial_revision = session.snapshot().project_revision;

    session
        .update_track_transpose_enabled("track_1", false, &audio)
        .expect("transpose enable toggle should succeed");

    let diagnostics = audio.realtime_control_diagnostics();
    // set_track_transpose_enabled_realtime sends one CmdSetTrackTransposeEnabled.
    // It is counted as a realtime command (live_mix_realtime_command_count).
    assert_eq!(diagnostics.session_rebuild_count, 0);
    // Revision bumps because the Rust model changed.
    assert!(session.snapshot().project_revision > initial_revision);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    let track = song_view
        .tracks
        .into_iter()
        .find(|t| t.id == "track_1")
        .expect("track should exist");
    assert!(!track.transpose_enabled);
}

#[test]
fn save_project_persists_pending_song_changes() {
    let mut session = session_with_song_dir("save-project-demo", demo_song());
    let song_dir = session
        .song_dir
        .clone()
        .expect("song dir should exist for loaded session");
    save_song(&song_dir, &demo_song()).expect("seed song should save");

    let audio = crate::audio::engine::AudioController::default();
    session
        .move_clip("clip_1", 6.5, &audio)
        .expect("clip should move");

    let unsaved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(unsaved_song.clips[0].timeline_start_seconds, 1.0);

    session.save_project().expect("save should succeed");

    let saved_song = load_song(&song_dir).expect("song json should load");
    assert_eq!(saved_song.clips[0].timeline_start_seconds, 6.5);
}

// ── Phase 11 (second pass): strict thin-bridge enforcement tests ──────────

/// Category A: realtime bridge sends command but must NOT mutate the Rust model.
#[test]
fn realtime_bridge_does_not_mutate_rust_model() {
    let mut session = session_with_song_dir("realtime-bridge-model-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let before = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist")
        .tracks
        .into_iter()
        .find(|t| t.id == "track_1")
        .expect("track should exist");

    // Category A: direct audio controller call, no session involvement.
    audio
        .update_live_track_mix("track_1", Some(0.5), Some(0.3), Some(true), None, None)
        .expect("realtime update should succeed");

    let after = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist")
        .tracks
        .into_iter()
        .find(|t| t.id == "track_1")
        .expect("track should exist");

    // Rust model must be unchanged — Category A is bridge-only.
    assert_eq!(after.volume, before.volume);
    assert_eq!(after.pan, before.pan);
    assert_eq!(after.muted, before.muted);
}

/// Category A: realtime bridge must not create an undo entry.
#[test]
fn realtime_bridge_does_not_create_undo_entry() {
    let mut session = session_with_song_dir("realtime-bridge-undo-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let undo_before = session.undo_stack.len();

    for _ in 0..10 {
        audio
            .update_live_track_mix("track_1", Some(0.8), None, None, None, None)
            .expect("realtime update should succeed");
    }

    assert_eq!(
        session.undo_stack.len(),
        undo_before,
        "undo stack must not grow from realtime commands"
    );
}

/// Category A: realtime bridge must not increment the project revision.
#[test]
fn realtime_bridge_does_not_bump_project_revision() {
    let mut session = session_with_song_dir("realtime-bridge-revision-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let revision_before = session.snapshot().project_revision;

    for i in 0..20 {
        audio
            .update_live_track_mix("track_1", Some(i as f64 / 20.0), None, None, None, None)
            .expect("realtime update should succeed");
    }

    assert_eq!(
        session.snapshot().project_revision,
        revision_before,
        "project revision must not change from Category A commands"
    );
}

/// Field report: a track muted by an automation cue could not be un-muted from
/// the UI — the button did nothing and only an app restart brought the audio
/// back. The mute reached the engine but never the Rust model, so the header
/// toggle (which sends `!model.muted`) kept computing `!false` and re-sent
/// "mute" forever. Automation mix actions must leave the model and the engine
/// agreeing, exactly as the UI commit path does.
#[test]
fn automation_track_mute_is_reflected_in_the_model() {
    let mut session = session_with_song_dir("automation-mute-model-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .apply_automation_action(
            &crate::audio::automation::AutomationAction::SetTrackMute {
                track_id: "track_1".into(),
                muted: true,
            },
            &audio,
        )
        .expect("automation mute should succeed");

    let track = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist")
        .tracks
        .into_iter()
        .find(|track| track.id == "track_1")
        .expect("track should exist");

    assert!(
        track.muted,
        "automation mute must be visible in the model, or the UI toggle re-sends mute instead of un-muting"
    );

    // And the inverse: automation un-mute must clear it, so a cue that restores
    // a track leaves the header showing an audible track.
    session
        .apply_automation_action(
            &crate::audio::automation::AutomationAction::SetTrackMute {
                track_id: "track_1".into(),
                muted: false,
            },
            &audio,
        )
        .expect("automation un-mute should succeed");

    let track = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist")
        .tracks
        .into_iter()
        .find(|track| track.id == "track_1")
        .expect("track should exist");

    assert!(!track.muted, "automation un-mute must clear the model flag");
}

/// Same desync class as the mute bug, for the sibling discrete action: a solo
/// applied by automation must land in the model too.
#[test]
fn automation_track_solo_is_reflected_in_the_model() {
    let mut session = session_with_song_dir("automation-solo-model-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .apply_automation_action(
            &crate::audio::automation::AutomationAction::SetTrackSolo {
                track_id: "track_1".into(),
                solo: true,
            },
            &audio,
        )
        .expect("automation solo should succeed");

    let track = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist")
        .tracks
        .into_iter()
        .find(|track| track.id == "track_1")
        .expect("track should exist");

    assert!(
        track.solo,
        "automation solo must be visible in the model, or the UI toggle re-sends solo instead of clearing it"
    );
}

/// Volume/pan set by automation must also be readable from the model, so the
/// fader shows where the cue left it instead of snapping back on the next drag.
#[test]
fn automation_track_mix_is_reflected_in_the_model() {
    let mut session = session_with_song_dir("automation-mix-model-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .apply_automation_action(
            &crate::audio::automation::AutomationAction::SetTrackMix {
                track_id: "track_1".into(),
                volume: Some(0.25),
                pan: Some(-0.5),
                ramp_seconds: None,
            },
            &audio,
        )
        .expect("automation mix should succeed");

    let track = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist")
        .tracks
        .into_iter()
        .find(|track| track.id == "track_1")
        .expect("track should exist");

    assert!(
        (track.volume - 0.25).abs() < 1e-9,
        "automation volume must be visible in the model, got {}",
        track.volume
    );
    assert!(
        (track.pan - (-0.5)).abs() < 1e-9,
        "automation pan must be visible in the model, got {}",
        track.pan
    );
}

/// Field report: muting a track by hand and then letting an automation cue
/// un-mute it left the red M lit. The model was right (see the tests above) but
/// nothing told the UI: automation must not bump `project_revision` (it is not
/// an edit — no autosave, no undo), and that counter was the only thing the
/// frontend refetched the song on. `mix_revision` is the signal it watches now.
#[test]
fn automation_mix_bumps_mix_revision_but_not_project_revision() {
    let mut session = session_with_song_dir("automation-mix-revision-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let before = session.snapshot();

    session
        .apply_automation_action(
            &crate::audio::automation::AutomationAction::SetTrackMute {
                track_id: "track_1".into(),
                muted: false,
            },
            &audio,
        )
        .expect("automation un-mute should succeed");

    let after = session.snapshot();
    assert!(
        after.mix_revision > before.mix_revision,
        "automation mute must tell the UI the mix changed"
    );
    assert_eq!(
        after.project_revision, before.project_revision,
        "automation is playback state, not an edit: no autosave, no undo"
    );

    for action in [
        crate::audio::automation::AutomationAction::SetTrackSolo {
            track_id: "track_1".into(),
            solo: true,
        },
        crate::audio::automation::AutomationAction::SetTrackMix {
            track_id: "track_1".into(),
            volume: Some(0.5),
            pan: None,
            ramp_seconds: None,
        },
    ] {
        let revision = session.snapshot().mix_revision;
        session
            .apply_automation_action(&action, &audio)
            .expect("automation action should succeed");
        assert!(
            session.snapshot().mix_revision > revision,
            "{action:?} must bump mix_revision"
        );
    }
}

/// Song fades are an edit like any other (undo, autosave) and can never be
/// longer than the song: a fade in longer than the song would never reach full
/// level.
#[test]
fn song_region_fades_are_stored_capped_and_validated() {
    let mut session = session_with_song_dir("song-fades-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let revision = session.snapshot().project_revision;

    session
        .update_song_region_fades("region_1", 3.0, 40.0, &audio)
        .expect("fades should be stored");

    let song = session.engine.song().expect("song should be loaded");
    assert_eq!(song.regions[0].master.fade_in_seconds, 3.0);
    assert_eq!(
        song.regions[0].master.fade_out_seconds, 12.0,
        "a fade is capped at the song's 12 s"
    );
    assert!(session.snapshot().project_revision > revision, "fades are an edit");

    assert!(session
        .update_song_region_fades("region_1", -1.0, 0.0, &audio)
        .is_err());
    assert!(session
        .update_song_region_fades("region_1", f64::NAN, 0.0, &audio)
        .is_err());
}

/// A song's own voice-guide count style is an edit like any other (undo,
/// `project_revision`) and `None` puts the song back on the global setting.
#[test]
fn song_region_voice_guide_count_style_is_stored_and_undoable() {
    use libretracks_core::VoiceGuideCountStyle;
    let mut session = session_with_song_dir("count-style-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let revision = session.snapshot().project_revision;

    session
        .update_song_region_voice_guide_count_style(
            "region_1",
            Some(VoiceGuideCountStyle::HalfThenFull),
            &audio,
        )
        .expect("count style should be stored");
    let song = session.engine.song().unwrap();
    assert_eq!(
        song.regions[0].voice_guide_count_style,
        Some(VoiceGuideCountStyle::HalfThenFull)
    );
    assert_eq!(
        crate::models::view::region_to_summary(song, &song.regions[0]).voice_guide_count_style,
        Some(VoiceGuideCountStyle::HalfThenFull),
        "the view carries it so the menu can tick the current style"
    );
    assert!(session.snapshot().project_revision > revision, "it is an edit");

    session.undo_action(&audio).expect("undo");
    assert_eq!(session.engine.song().unwrap().regions[0].voice_guide_count_style, None);

    assert!(session
        .update_song_region_voice_guide_count_style("missing", None, &audio)
        .is_err());
}

/// "Nivelar canciones" sets every song master in one edit: one undo puts them
/// all back, and a bad value or unknown song changes nothing.
#[test]
fn song_master_gains_are_set_together_and_undone_together() {
    let mut song = demo_song();
    let mut second = song.regions[0].clone();
    second.id = "region_2".into();
    second.start_seconds = 6.0;
    song.regions[0].end_seconds = 6.0;
    song.regions.push(second);
    let mut session = session_with_song_dir("level-songs-demo", song);
    let audio = crate::audio::engine::AudioController::default();

    session
        .update_song_region_master_gains(
            &[("region_1".into(), 0.5), ("region_2".into(), 1.5)],
            &audio,
        )
        .expect("gains should be stored");
    let gains = |session: &DesktopSession| -> Vec<f64> {
        session
            .engine
            .song()
            .expect("song")
            .regions
            .iter()
            .map(|region| region.master.gain)
            .collect()
    };
    assert_eq!(gains(&session), vec![0.5, 1.5]);

    assert!(session
        .update_song_region_master_gains(&[("region_1".into(), 2.0), ("nope".into(), 1.0)], &audio)
        .is_err());
    assert!(session
        .update_song_region_master_gains(&[("region_1".into(), f64::NAN)], &audio)
        .is_err());
    assert_eq!(gains(&session), vec![0.5, 1.5], "a rejected batch changes nothing");

    session.undo_action(&audio).expect("undo");
    assert_eq!(gains(&session), vec![1.0, 1.0], "one undo restores every song");
}

/// «Fade out y parar»: fades while playing, stops when the fade runs out, and
/// a second press stops at once. Pause cancels it. Every way out leaves the
/// fade cleared, or the next Play would start under a silenced master.
#[test]
fn fade_out_and_stop_fades_then_stops() {
    let mut session = session_with_song_dir("fade-stop-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let mut settings = audio.current_settings().expect("settings");
    settings.fade_out_pause = false;
    audio.replace_settings(settings).expect("replace settings");

    // Not playing: nothing to fade.
    let idle = session.fade_out_and_stop(5.0, &audio).expect("idle press is fine");
    assert!(!idle.fading_to_stop);

    session.play(&audio).expect("play should succeed");
    let fading = session.fade_out_and_stop(5.0, &audio).expect("fade should start");
    assert!(fading.fading_to_stop);
    assert_eq!(fading.playback_state, "playing", "it keeps playing while it fades");

    // Before the end, the sync tick leaves it playing.
    assert!(!session.finish_fade_stop_if_due(&audio).expect("tick"));
    session.expire_fade_stop_for_test();
    assert!(session.finish_fade_stop_if_due(&audio).expect("tick"));
    let stopped = session.snapshot();
    assert_eq!(stopped.playback_state, "stopped");
    assert!(!stopped.fading_to_stop);

    // Second press while fading = stop now.
    session.play(&audio).expect("play should succeed");
    session.fade_out_and_stop(5.0, &audio).expect("fade should start");
    let now = session.fade_out_and_stop(5.0, &audio).expect("second press");
    assert_eq!(now.playback_state, "stopped");
    assert!(!now.fading_to_stop);

    // Pause during the fade cancels it.
    session.play(&audio).expect("play should succeed");
    session.fade_out_and_stop(5.0, &audio).expect("fade should start");
    let paused = session.pause(&audio).expect("pause should succeed");
    assert!(!paused.fading_to_stop);
}

#[test]
fn fade_out_pauses_at_the_current_position_by_default() {
    let mut session = session_with_song_dir("fade-pause-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    session.seek(2.0, &audio).expect("seek");
    session.play(&audio).expect("play");
    session.fade_out_and_stop(5.0, &audio).expect("fade");
    session.expire_fade_stop_for_test();
    assert!(session.finish_fade_stop_if_due(&audio).expect("tick"));
    let paused = session.snapshot();
    assert_eq!(paused.playback_state, "paused");
    assert!(paused.position_seconds >= 2.0);
    assert!(!paused.fading_to_stop);
    let resumed = session.toggle_fade(5.0, &audio).expect("fade in");
    assert_eq!(resumed.playback_state, "playing");
    assert!(resumed.position_seconds >= 2.0);
}

#[test]
fn follower_finishes_fade_locally_while_transport_is_locked() {
    let mut session = session_with_song_dir("fade-follower-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    session.play(&audio).expect("play");
    session.set_transport_locked(true, None);
    {
        let _origin = session.intent_origin_scope(super::IntentOrigin::Follower);
        session.fade_out_and_stop(5.0, &audio).expect("fade");
    }
    session.expire_fade_stop_for_test();
    assert!(session.finish_fade_stop_if_due(&audio).expect("tick"));
    assert_eq!(session.snapshot().playback_state, "paused");
}

/// «Fade in y reproducir»: the same button with the transport stopped or
/// paused starts playback with the tracks ramping up. A press while it ramps
/// fades out; pause or stop while ramping clear it so the next Play is at
/// full level.
#[test]
fn toggle_fade_fades_in_when_stopped_and_out_when_playing() {
    let mut session = session_with_song_dir("fade-in-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    // Stopped: the press plays, fading in.
    let started = session.toggle_fade(3.0, &audio).expect("fade in should start");
    assert_eq!(started.playback_state, "playing");
    assert!(!started.fading_to_stop);
    assert!(session.is_fading_in());

    // Pressed again while ramping up: fade out from there.
    let fading = session.toggle_fade(3.0, &audio).expect("fade out should start");
    assert!(fading.fading_to_stop);
    assert!(!session.is_fading_in(), "the fade out owns the gain now");

    // Third press: stop at once, as before.
    let stopped = session.toggle_fade(3.0, &audio).expect("stop");
    assert_eq!(stopped.playback_state, "stopped");

    // Paused: fades in from the cursor; pausing mid-ramp clears it.
    session.toggle_fade(3.0, &audio).expect("fade in");
    session.pause(&audio).expect("pause");
    assert!(!session.is_fading_in());
    let resumed = session.toggle_fade(3.0, &audio).expect("fade in after pause");
    assert_eq!(resumed.playback_state, "playing");
    assert!(session.is_fading_in());
    session.stop(&audio).expect("stop");
    assert!(!session.is_fading_in());

    // The redundancy follower's own entry point never fades in.
    let idle = session.fade_out_and_stop(3.0, &audio).expect("idle");
    assert_eq!(idle.playback_state, "stopped");
}

/// Commit path (pointer-up): must bump revision and send exactly one realtime command.
#[test]
fn commit_track_mix_bumps_revision_and_sends_one_realtime_command() {
    let mut session = session_with_song_dir("commit-mix-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let revision_before = session.snapshot().project_revision;
    let diag_before = audio.realtime_control_diagnostics();

    session
        .commit_track_mix_model_and_command("track_1", Some(0.75), None, None, None, None, &audio)
        .expect("commit should succeed");

    let revision_after = session.snapshot().project_revision;
    let diag_after = audio.realtime_control_diagnostics();

    assert!(
        revision_after > revision_before,
        "commit must bump project revision"
    );
    assert_eq!(
        diag_after.live_mix_realtime_command_count - diag_before.live_mix_realtime_command_count,
        1,
        "commit must send exactly one targeted realtime command"
    );
    assert_eq!(
        diag_after.commit_mix_command_count,
        diag_before.commit_mix_command_count + 1,
        "commit must increment commit_mix_command_count"
    );
    assert_eq!(
        diag_after.session_rebuild_count, 0,
        "commit must not trigger a session rebuild"
    );
}

/// Commit path: must create one undo entry.
#[test]
fn commit_track_mix_creates_one_undo_entry() {
    let mut session = session_with_song_dir("commit-undo-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let undo_before = session.undo_stack.len();

    session
        .commit_track_mix_model_and_command("track_1", Some(0.5), None, None, None, None, &audio)
        .expect("commit should succeed");
    session
        .commit_track_mix_model_and_command("track_1", Some(0.6), None, None, None, None, &audio)
        .expect("commit should succeed");

    assert_eq!(
        session.undo_stack.len(),
        undo_before + 2,
        "each commit must create exactly one undo entry"
    );
}

/// Track name change must not send any audio command.
#[test]
fn update_track_name_does_not_send_audio_command() {
    let mut session = session_with_song_dir("name-change-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let diag_before = audio.realtime_control_diagnostics();

    // Name-only change via update_track_name_only.
    session
        .update_track_name_only("track_1", "New Name", &audio)
        .expect("name change should succeed");

    let diag_after = audio.realtime_control_diagnostics();

    assert_eq!(
        diag_after.live_mix_realtime_command_count, diag_before.live_mix_realtime_command_count,
        "name-only change must not send any audio command"
    );
    assert_eq!(diag_after.session_rebuild_count, 0);

    let song_view = session
        .song_view()
        .expect("song view should build")
        .expect("song view should exist");
    let track = song_view
        .tracks
        .into_iter()
        .find(|t| t.id == "track_1")
        .expect("track");
    assert_eq!(track.name, "New Name");
}

/// Legacy broad sync is deleted. Realtime slider drags must never trigger a session rebuild.
#[test]
fn realtime_slider_drags_never_trigger_session_rebuild() {
    let audio = crate::audio::engine::AudioController::default();

    // 100 realtime commands (slider drags) must NOT increment session_rebuild_count.
    for i in 0..100 {
        audio
            .update_live_track_mix("track_1", Some(i as f64 / 100.0), None, None, None, None)
            .expect("realtime update should succeed");
    }

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(diag.live_mix_realtime_command_count, 100);
    assert_eq!(
        diag.session_rebuild_count, 0,
        "realtime slider drags must never trigger a session rebuild"
    );
}

/// session_rebuild_count must increment only for structural changes, not for mixer changes.
#[test]
fn session_rebuild_count_does_not_increment_for_mixer_changes() {
    let audio = crate::audio::engine::AudioController::default();

    // Category A — no rebuild.
    audio
        .update_live_track_mix("track_1", Some(0.5), None, None, None, None)
        .expect("realtime update should succeed");
    audio
        .set_metronome_enabled_realtime(true)
        .expect("metronome toggle should succeed");
    audio
        .set_metronome_volume_realtime(0.7)
        .expect("metronome volume should succeed");
    audio
        .set_track_transpose_enabled_realtime("track_1", false)
        .expect("transpose enabled should succeed");

    assert_eq!(
        audio.realtime_control_diagnostics().session_rebuild_count,
        0,
        "Category A commands must never trigger a session rebuild"
    );
}

/// Metronome toggle must use realtime commands, not session rebuild.
#[test]
fn metronome_toggle_uses_realtime_command_not_session_rebuild() {
    let audio = crate::audio::engine::AudioController::default();

    for i in 0..10 {
        audio
            .set_metronome_enabled_realtime(i % 2 == 0)
            .expect("metronome toggle should succeed");
    }
    audio
        .set_metronome_volume_realtime(0.5)
        .expect("metronome volume should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(diag.metronome_realtime_toggle_count, 10);
    assert_eq!(diag.metronome_realtime_volume_count, 1);
    assert_eq!(
        diag.session_rebuild_count, 0,
        "metronome commands must never rebuild the session"
    );
}

/// Folder track volume change must use realtime command, not session rebuild.
#[test]
fn folder_track_volume_uses_realtime_command_not_session_rebuild() {
    let mut session = session_with_song_dir("folder-track-demo", demo_song_with_folder_track());
    let audio = crate::audio::engine::AudioController::default();

    // Folder track volume change — Category A bridge.
    audio
        .update_live_track_mix("folder_1", Some(0.6), None, None, None, None)
        .expect("folder track realtime update should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(
        diag.session_rebuild_count, 0,
        "folder track Category A command must not rebuild session"
    );
    assert_eq!(diag.live_mix_realtime_command_count, 1);

    // Commit the folder track volume change — Category B (commit), still no rebuild.
    session
        .commit_track_mix_model_and_command("folder_1", Some(0.6), None, None, None, None, &audio)
        .expect("folder track commit should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(
        diag.session_rebuild_count, 0,
        "folder track commit must not rebuild session"
    );
}

// ── Phase 10: new commit classification tests ─────────────────────────────

/// commit_track_mix_model_and_command must increment commit_mix_command_count.
#[test]
fn commit_mix_increments_commit_mix_command_count() {
    let mut session = session_with_song_dir("commit-mix-count-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    assert_eq!(
        audio
            .realtime_control_diagnostics()
            .commit_mix_command_count,
        0
    );

    session
        .commit_track_mix_model_and_command("track_1", Some(0.8), None, None, None, None, &audio)
        .expect("commit should succeed");

    assert_eq!(
        audio
            .realtime_control_diagnostics()
            .commit_mix_command_count,
        1,
        "commit_mix must increment commit_mix_command_count"
    );
    assert_eq!(
        audio.realtime_control_diagnostics().commit_model_only_count,
        0,
        "commit_mix must not increment commit_model_only_count"
    );
}

/// update_song_region_transpose must increment commit_pitch_command_count. The
/// counter is surfaced in the realtime-control diagnostics panel, so a pitch
/// commit that does not record leaves the panel reporting a flat zero.
#[test]
fn region_transpose_increments_commit_pitch_command_count() {
    let mut session = session_with_song_dir("region-transpose-count-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    assert_eq!(
        audio
            .realtime_control_diagnostics()
            .commit_pitch_command_count,
        0
    );

    session
        .update_song_region_transpose("region_1", 2, &audio)
        .expect("region transpose should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(
        diag.commit_pitch_command_count, 1,
        "update_song_region_transpose must increment commit_pitch_command_count"
    );
    assert_eq!(
        diag.commit_mix_command_count, 0,
        "region transpose must not increment commit_mix_command_count"
    );
}

/// update_track_transpose_enabled must increment commit_pitch_command_count.
#[test]
fn track_transpose_enabled_increments_commit_pitch_command_count() {
    let mut session = session_with_song_dir("track-transpose-count-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .update_track_transpose_enabled("track_1", true, &audio)
        .expect("track transpose toggle should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(
        diag.commit_pitch_command_count, 1,
        "update_track_transpose_enabled must increment commit_pitch_command_count"
    );
    assert_eq!(
        diag.commit_model_only_count, 0,
        "track transpose must not increment commit_model_only_count"
    );
}

/// update_track_metadata must increment commit_model_only_count and send no audio command.
#[test]
fn metadata_commit_increments_commit_model_only_count() {
    let mut session = session_with_song_dir("metadata-count-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    assert_eq!(
        audio.realtime_control_diagnostics().commit_model_only_count,
        0
    );

    session
        .update_track_metadata("track_1", "Renamed", &audio)
        .expect("metadata update should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(
        diag.commit_model_only_count, 1,
        "update_track_metadata must increment commit_model_only_count"
    );
    assert_eq!(
        diag.commit_mix_command_count, 0,
        "update_track_metadata must not increment commit_mix_command_count"
    );
    assert_eq!(
        diag.live_mix_realtime_command_count, 0,
        "update_track_metadata must not send any realtime audio command"
    );
}

/// Mute commit uses Category B (targeted command), never a full session reload.
#[test]
fn commit_mute_sends_targeted_command_not_session_reload() {
    let mut session = session_with_song_dir("commit-mute-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .commit_track_mix_model_and_command("track_1", None, None, Some(true), None, None, &audio)
        .expect("mute commit should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(
        diag.session_rebuild_count, 0,
        "mute commit must not rebuild session"
    );
    assert_eq!(
        diag.live_mix_realtime_command_count, 1,
        "mute commit must send exactly one command"
    );
    assert_eq!(diag.commit_mix_command_count, 1);
}

/// Solo commit uses Category B (targeted command), never a full session reload.
#[test]
fn commit_solo_sends_targeted_command_not_session_reload() {
    let mut session = session_with_song_dir("commit-solo-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .commit_track_mix_model_and_command("track_1", None, None, None, Some(true), None, &audio)
        .expect("solo commit should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(
        diag.session_rebuild_count, 0,
        "solo commit must not rebuild session"
    );
    assert_eq!(
        diag.live_mix_realtime_command_count, 1,
        "solo commit must send exactly one command"
    );
    assert_eq!(diag.commit_mix_command_count, 1);
}

/// Pan commit uses Category B (targeted command), never a full session reload.
#[test]
fn commit_pan_sends_targeted_command_not_session_reload() {
    let mut session = session_with_song_dir("commit-pan-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .commit_track_mix_model_and_command("track_1", None, Some(-0.5), None, None, None, &audio)
        .expect("pan commit should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(
        diag.session_rebuild_count, 0,
        "pan commit must not rebuild session"
    );
    assert_eq!(
        diag.live_mix_realtime_command_count, 1,
        "pan commit must send exactly one command"
    );
    assert_eq!(diag.commit_mix_command_count, 1);
}

/// Multiple mix commits accumulate commit_mix_command_count correctly.
#[test]
fn commit_mix_command_count_accumulates_across_multiple_commits() {
    let mut session = session_with_song_dir("commit-count-accum-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    for i in 1..=5 {
        session
            .commit_track_mix_model_and_command(
                "track_1",
                Some(i as f64 / 10.0),
                None,
                None,
                None,
                None,
                &audio,
            )
            .expect("commit should succeed");
    }

    assert_eq!(
        audio
            .realtime_control_diagnostics()
            .commit_mix_command_count,
        5
    );
    assert_eq!(
        audio.realtime_control_diagnostics().session_rebuild_count,
        0
    );
}

/// commit_model_only_count and commit_mix_command_count are independent counters.
#[test]
fn mix_and_metadata_commit_counts_are_independent() {
    let mut session = session_with_song_dir("commit-independent-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    session
        .update_track_metadata("track_1", "Renamed", &audio)
        .expect("name update should succeed");
    session
        .commit_track_mix_model_and_command("track_1", Some(0.5), None, None, None, None, &audio)
        .expect("mix commit should succeed");
    session
        .update_track_metadata("track_1", "Renamed Again", &audio)
        .expect("name update should succeed");

    let diag = audio.realtime_control_diagnostics();
    assert_eq!(diag.commit_model_only_count, 2, "two name updates");
    assert_eq!(diag.commit_mix_command_count, 1, "one mix commit");
    assert_eq!(diag.session_rebuild_count, 0);
}

#[test]
fn place_bundled_audio_reuses_existing_original_and_copies_missing_one() {
    let dir = tempdir().expect("tempdir");
    let song_dir = dir.path();

    // An original source that still exists on disk: the clip must keep
    // pointing at it and NO copy should be written into audio/.
    let original = song_dir.join("present.wav");
    fs::write(&original, b"present-bytes").expect("write original");
    let original_path = original.to_string_lossy().to_string();

    let mut song = build_empty_song("song_pkg".into(), "Pkg".into());
    song.clips.push(Clip { owner_region_id: None,
        id: "clip_present".into(),
        track_id: "t".into(),
        file_path: original_path.clone(),
        timeline_start_seconds: 0.0,
        source_start_seconds: 0.0,
        duration_seconds: 1.0,
        gain: 1.0,
        fade_in_seconds: None,
        fade_out_seconds: None,
        fade_in_curve: None,
        fade_out_curve: None,
        color: None,
    });
    // A clip whose original is GONE: it must be copied into audio/ and
    // re-pointed there.
    song.clips.push(Clip { owner_region_id: None,
        id: "clip_missing".into(),
        track_id: "t".into(),
        file_path: song_dir.join("gone.wav").to_string_lossy().to_string(),
        timeline_start_seconds: 0.0,
        source_start_seconds: 0.0,
        duration_seconds: 1.0,
        gain: 1.0,
        fade_in_seconds: None,
        fade_out_seconds: None,
        fade_in_curve: None,
        fade_out_curve: None,
        color: None,
    });

    // Bundled audio arrives staged on disk (a full package can be gigabytes,
    // so it is never held in memory); the placing step moves it from there.
    let bundled = libretracks_project::StagedPackageAudio::from_bytes_for_tests(
        song_dir.join("cache").join("import-staging-test"),
        [
            ("present.wav".to_string(), b"present-bytes".to_vec()),
            ("gone.wav".to_string(), b"gone-bytes".to_vec()),
        ],
    )
    .expect("stage bundled audio");

    place_bundled_audio_and_repoint(song_dir, &mut song, &bundled).expect("place");

    // Present original: clip untouched, no copy created.
    assert_eq!(song.clips[0].file_path, original_path);
    assert!(
        !song_dir.join("audio").join("present.wav").exists(),
        "existing original must not be copied into audio/"
    );

    // Missing original: copied and re-pointed under audio/.
    assert_eq!(song.clips[1].file_path, "audio/gone.wav");
    assert_eq!(
        fs::read(song_dir.join("audio").join("gone.wav")).expect("copied"),
        b"gone-bytes"
    );
}

/// Mover una canción NO debe reconstruir la sesión del motor.
///
/// `move_song_region` traslada clips y marcas: no añade ni quita fuentes ni
/// pistas, que es lo que justifica una reconstrucción estructural. Estaba
/// clasificado como `StructureRebuild` y eso costaba, medido en el build de
/// medición con la sesión de referencia (29 pistas, 500 clips):
///
///     move_song_region    629 ms
///     update_song_region   19 ms   (mismo trabajo, TransportOnly)
///     move_clip           6,5 ms   (TimelineWindow)
///
/// Ver docs/plans/completed/ui-performance/00-DIAGNOSTICO.md, causa C8.
#[test]
fn moving_a_song_region_does_not_rebuild_the_engine_session() {
    let mut session = session_with_song_dir("region-move-impact", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let before = audio.realtime_control_diagnostics().session_rebuild_count;

    session
        .move_song_region("region_1", 4.0, &audio)
        .expect("song region should move");

    let after = audio.realtime_control_diagnostics().session_rebuild_count;
    assert_eq!(
        after, before,
        "mover una cancion reconstruyo la sesion del motor; deberia bastar con \
         la ventana de linea de tiempo"
    );
}

/// Y la traslación en sí: región, clips y marcas de dentro se mueven juntos.
/// Sin esto, el test de arriba se podría satisfacer no haciendo nada.
#[test]
fn moving_a_song_region_translates_its_clips_and_markers() {
    let mut session = session_with_song_dir("region-move-translate", demo_song());
    let audio = crate::audio::engine::AudioController::default();

    let before = session.engine.song().cloned().expect("song loaded");
    let region_before = before
        .regions
        .iter()
        .find(|region| region.id == "region_1")
        .cloned()
        .expect("region_1 exists");
    let clip_before = before
        .clips
        .iter()
        .find(|clip| clip.id == "clip_1")
        .cloned()
        .expect("clip_1 exists");
    let marker_before = before.section_markers.first().cloned();

    session
        .move_song_region("region_1", 4.0, &audio)
        .expect("song region should move");

    let after = session.engine.song().cloned().expect("song loaded");
    let region_after = after
        .regions
        .iter()
        .find(|region| region.id == "region_1")
        .expect("region_1 still exists");
    let clip_after = after
        .clips
        .iter()
        .find(|clip| clip.id == "clip_1")
        .expect("clip_1 still exists");

    assert!(
        (region_after.start_seconds - (region_before.start_seconds + 4.0)).abs() < 1e-6,
        "la region no se traslado"
    );
    assert!(
        (region_after.end_seconds - (region_before.end_seconds + 4.0)).abs() < 1e-6,
        "la region cambio de longitud al moverse"
    );
    assert!(
        (clip_after.timeline_start_seconds
            - (clip_before.timeline_start_seconds + 4.0))
            .abs()
            < 1e-6,
        "el clip no viajo con su cancion"
    );
    if let Some(marker_before) = marker_before {
        let marker_after = after
            .section_markers
            .iter()
            .find(|marker| marker.id == marker_before.id)
            .expect("marker still exists");
        assert!(
            (marker_after.start_seconds - (marker_before.start_seconds + 4.0)).abs() < 1e-6,
            "la marca no viajo con su cancion"
        );
    }
}

/// A progress summary must describe the WHOLE source even though only part of
/// it has been read: the renderer maps peaks onto a clip by ratio over the
/// array length, so a summary holding only the analysed buckets would be
/// stretched across the full clip and draw the wrong shape at every tick.
#[test]
fn progress_summary_spans_the_whole_source_with_a_silent_tail() {
    let sample_rate = 48_000u32;
    let total_frames = i64::from(sample_rate) * 10; // 10 s of audio
    let resolution_frames = 256usize;
    let analyzed_frames = i64::from(sample_rate) * 5; // half of it read so far
    let analyzed_buckets = (analyzed_frames as usize) / resolution_frames;

    let progress = lt_audio_engine_v2::SourcePeaksProgress {
        sample_rate,
        analyzed_frames,
        total_frames,
        resolution_frames,
        min_peaks: vec![-0.5; analyzed_buckets],
        max_peaks: vec![0.5; analyzed_buckets],
        min_peaks_right: Vec::new(),
        max_peaks_right: Vec::new(),
    };

    let (summary, analyzed_seconds) =
        super::progress_summary_from_peaks(&progress, Path::new("nonexistent.wav"))
            .expect("a half-read source should still produce a summary");

    assert!((analyzed_seconds - 5.0).abs() < 1e-6);
    // The duration is the FILE's, not the analysed part's.
    assert!((summary.duration_seconds - 10.0).abs() < 1e-6);

    let lod = summary.primary_lod().expect("a base lod");
    // The array covers all 10 s: half real peaks, half silent padding.
    let covered_seconds =
        (lod.max_peaks.len() * lod.resolution_frames) as f64 / f64::from(sample_rate);
    assert!(
        covered_seconds >= 10.0 - 0.05,
        "peaks cover {covered_seconds}s of a 10s source"
    );
    let midpoint = lod.max_peaks.len() / 2;
    assert!(
        lod.max_peaks[..midpoint].iter().all(|peak| *peak > 0.0),
        "the analysed half must carry real peaks"
    );
    assert!(
        lod.max_peaks[midpoint + 1..].iter().all(|peak| *peak == 0.0),
        "the unanalysed tail must be silent, not stretched data"
    );
}

/// Sources whose duration the decoder can't report yet have nothing to place
/// the peaks against, so no partial summary is emitted at all (the finished
/// `waveform:ready` still arrives later).
#[test]
fn progress_summary_is_skipped_without_a_known_duration() {
    let progress = lt_audio_engine_v2::SourcePeaksProgress {
        sample_rate: 48_000,
        analyzed_frames: 48_000,
        total_frames: 0,
        resolution_frames: 256,
        min_peaks: vec![-0.5; 187],
        max_peaks: vec![0.5; 187],
        min_peaks_right: Vec::new(),
        max_peaks_right: Vec::new(),
    };

    assert!(
        super::progress_summary_from_peaks(&progress, Path::new("nonexistent.wav")).is_none()
    );
}

/// A folder only counts as a session when it actually holds a `.ltsession`;
/// a stray folder of loose audio is not one.
#[test]
fn scan_sessions_in_lists_only_folders_holding_a_session_file() {
    let root = tempdir().unwrap();
    let songs = root.path().join("songs");
    fs::create_dir_all(songs.join("Concierto")).unwrap();
    fs::write(songs.join("Concierto").join("Concierto.ltsession"), "{}").unwrap();
    fs::create_dir_all(songs.join("SoloAudio")).unwrap();
    fs::write(songs.join("SoloAudio").join("pista.wav"), b"").unwrap();

    let names: Vec<String> = super::scan_sessions_in(&songs)
        .into_iter()
        .map(|session| session.name)
        .collect();
    assert_eq!(names, ["Concierto"]);
}

/// "Tus sesiones" en Android es este escaneo, no los recientes: la demo no
/// debe salir (tiene su propio boton encima de la lista).
#[test]
fn scan_sessions_in_leaves_out_the_demo() {
    let root = tempdir().unwrap();
    let songs = root.path().join("songs");
    fs::create_dir_all(songs.join("Concierto")).unwrap();
    fs::write(songs.join("Concierto").join("Concierto.ltsession"), "{}").unwrap();
    // Renombrada a proposito: el criterio es la marca, no el nombre.
    let demo = songs.join("Mi demo");
    fs::create_dir_all(&demo).unwrap();
    fs::write(demo.join("Mi demo.ltsession"), "{}").unwrap();
    fs::write(demo.join("demo.ltdemo"), "x").unwrap();

    let names: Vec<String> = super::scan_sessions_in(&songs)
        .into_iter()
        .map(|session| session.name)
        .collect();
    assert_eq!(names, ["Concierto"]);
}

/// The landing screen's delete button hands back the `.ltsession` path it was
/// listing; what gets removed is the folder around it.
#[test]
fn a_session_delete_resolves_to_the_folder_holding_the_project_file() {
    let root = tempdir().unwrap();
    let songs = root.path().join("songs");
    let session_dir = songs.join("Concierto");
    fs::create_dir_all(&session_dir).unwrap();
    let song_file = session_dir.join("Concierto.ltsession");
    fs::write(&song_file, "{}").unwrap();

    assert_eq!(
        super::resolve_session_dir_to_delete(&song_file, &[songs]).unwrap(),
        Some(session_dir)
    );
}

/// The recursive delete must never be steerable outside the app's own songs
/// folders on Android, whatever path the webview sends.
#[test]
fn a_session_outside_the_allowed_roots_is_refused() {
    let root = tempdir().unwrap();
    let songs = root.path().join("songs");
    fs::create_dir_all(&songs).unwrap();
    let elsewhere = root.path().join("Documentos").join("Concierto");
    fs::create_dir_all(&elsewhere).unwrap();
    let song_file = elsewhere.join("Concierto.ltsession");
    fs::write(&song_file, "{}").unwrap();

    assert!(super::resolve_session_dir_to_delete(&song_file, &[songs]).is_err());
    // With no allow-list (iOS/desktop, where sessions live wherever the user
    // put them) the same path is accepted.
    assert_eq!(
        super::resolve_session_dir_to_delete(&song_file, &[]).unwrap(),
        Some(elsewhere)
    );
}

/// A `.ltsession` sitting loose in the songs directory would make the folder to
/// delete the songs directory ITSELF — every session on the device.
#[test]
fn a_loose_session_file_never_deletes_the_songs_root() {
    let root = tempdir().unwrap();
    let songs = root.path().join("songs");
    fs::create_dir_all(&songs).unwrap();
    let song_file = songs.join("suelta.ltsession");
    fs::write(&song_file, "{}").unwrap();

    assert!(super::resolve_session_dir_to_delete(&song_file, &[songs.clone()]).is_err());
    assert!(songs.is_dir());
}

/// Un archivo que no es una sesion se rechaza antes de tocar el disco.
#[test]
fn only_a_session_file_can_be_deleted() {
    let root = tempdir().unwrap();
    let songs = root.path().join("songs");
    let session_dir = songs.join("Concierto");
    fs::create_dir_all(&session_dir).unwrap();
    let audio = session_dir.join("pista.wav");
    fs::write(&audio, b"").unwrap();

    assert!(super::resolve_session_dir_to_delete(&audio, &[songs]).is_err());
}

/// Una sesion que ya no esta no es un error: no hay nada que borrar. Es lo que
/// permite quitar de "recientes" una entrada muerta —en iOS el contenedor de la
/// app cambia de ruta al reinstalar y la lista se llena de ellas—.
#[test]
fn a_session_that_is_already_gone_deletes_cleanly() {
    let root = tempdir().unwrap();
    let songs = root.path().join("songs");
    let session_dir = songs.join("Concierto");
    fs::create_dir_all(&session_dir).unwrap();

    assert_eq!(
        super::resolve_session_dir_to_delete(&session_dir.join("Fantasma.ltsession"), &[songs])
            .unwrap(),
        None
    );
}

/// A legacy root the device never used is the normal case, not an error.
#[test]
fn scan_sessions_in_tolerates_a_missing_folder() {
    let root = tempdir().unwrap();
    assert!(super::scan_sessions_in(&root.path().join("nunca-existio")).is_empty());
}

/// Android lists the current songs folder plus the legacy internal one. A
/// session present in both — the user copied it across — must appear once, and
/// as the copy in the current root, which is the one that gets written to.
/// Names fold case because Android's storage is case-insensitive.
#[test]
fn dedupe_sessions_keeps_the_first_entry_for_a_repeated_name() {
    let summary = |name: &str, path: &str, modified: u64| super::SessionSummary {
        name: name.to_string(),
        song_file: path.to_string(),
        modified_ms: Some(modified),
    };
    let mut sessions = vec![
        summary("Concierto", "/actual/Concierto.ltsession", 1),
        summary("concierto", "/antiguo/concierto.ltsession", 2),
        summary("Ensayo", "/antiguo/Ensayo.ltsession", 3),
    ];

    super::dedupe_sessions_by_name(&mut sessions);

    let files: Vec<String> = sessions
        .into_iter()
        .map(|session| session.song_file)
        .collect();
    assert_eq!(
        files,
        ["/actual/Concierto.ltsession", "/antiguo/Ensayo.ltsession"]
    );
}

// ---------------------------------------------------------------------------
// plan_audio_settings_change
//
// El interruptor de multinúcleo se persistía pero no llegaba al motor hasta el
// siguiente arranque: `update_audio_settings` hacía `return` antes de llamar a
// `apply_settings` porque el ajuste no estaba en la lista de "algo cambió".
// ---------------------------------------------------------------------------

#[test]
fn toggling_multicore_render_reaches_the_engine_without_reopening_the_device() {
    let previous = crate::infra::settings::AppSettings::default();
    let mut next = previous.clone();
    next.audio_single_thread_render = !previous.audio_single_thread_render;

    let plan = plan_audio_settings_change(&previous, &next);

    assert!(
        plan.apply,
        "cambiar el pool de render tiene que llegar al motor, no sólo al disco"
    );
    assert!(
        !plan.rebuild_stream,
        "el pool cambia entre bloques: reabrir el dispositivo cortaría el audio"
    );
}

#[test]
fn toggling_pause_at_song_end_reaches_the_engine_without_reopening_the_device() {
    let previous = crate::infra::settings::AppSettings::default();
    assert!(
        !previous.pause_at_song_end,
        "pausar al terminar la canción viene desactivado por defecto"
    );
    let mut next = previous.clone();
    next.pause_at_song_end = true;

    let plan = plan_audio_settings_change(&previous, &next);

    assert!(plan.apply, "el interruptor tiene que llegar al mezclador");
    assert!(
        !plan.rebuild_stream,
        "es un flag del mezclador: reabrir el dispositivo cortaría el audio"
    );
}

#[test]
fn changing_the_bus_outputs_reaches_the_engine_without_reopening_the_device() {
    let previous = crate::infra::settings::AppSettings::default();
    let mut master = previous.clone();
    master.master_output = "ext:2-3".into();
    let mut monitor = previous.clone();
    monitor.monitor_output = "ext:4-5".into();

    for next in [master, monitor] {
        let plan = plan_audio_settings_change(&previous, &next);
        assert!(plan.apply, "la salida elegida tiene que llegar al mezclador");
        assert!(
            !plan.rebuild_stream,
            "el mezclador reordena sus canales: reabrir el dispositivo cortaría el audio"
        );
    }
}

#[test]
fn toggling_vamp_between_songs_reaches_the_engine_without_reopening_the_device() {
    let previous = crate::infra::settings::AppSettings::default();
    assert!(
        !previous.vamp_between_songs,
        "el vamp entre canciones viene desactivado por defecto"
    );
    let mut next = previous.clone();
    next.vamp_between_songs = true;

    let plan = plan_audio_settings_change(&previous, &next);

    assert!(plan.apply, "el interruptor tiene que llegar al mezclador");
    assert!(
        !plan.rebuild_stream,
        "es un flag del mezclador: reabrir el dispositivo cortaría el audio"
    );
}

#[test]
fn changing_the_track_meter_mode_reaches_the_engine_without_reopening_the_device() {
    let previous = crate::infra::settings::AppSettings::default();
    assert_eq!(
        previous.track_meter_mode,
        lt_audio_engine_v2::TrackMeterMode::PostFader,
        "el vúmetro de pista es post-fader por defecto, como en Ableton"
    );
    let mut next = previous.clone();
    next.track_meter_mode = lt_audio_engine_v2::TrackMeterMode::PreFader;

    let plan = plan_audio_settings_change(&previous, &next);

    assert!(plan.apply, "el punto de medida tiene que llegar al mezclador");
    assert!(
        !plan.rebuild_stream,
        "es un atómico del mezclador: reabrir el dispositivo cortaría el audio"
    );
}

#[test]
fn unchanged_audio_settings_do_not_touch_the_engine() {
    let settings = crate::infra::settings::AppSettings::default();

    let plan = plan_audio_settings_change(&settings, &settings);

    assert!(!plan.apply);
    assert!(!plan.rebuild_stream);
}

#[test]
fn settings_the_engine_ignores_still_reach_its_copy() {
    // Clearing the MIDI output and choosing it again: neither change touches
    // the audio engine, but the command diffs against the engine's copy, so a
    // stale copy made the second change look like "no change" and the port
    // never reopened.
    let audio = crate::audio::engine::AudioController::default();
    let mut session = DesktopSession::default();
    let mut settings = audio.current_settings().unwrap();

    settings.selected_midi_output_device = Some("LT Loopback".into());
    session.update_audio_settings(settings.clone(), &audio).unwrap();
    settings.selected_midi_output_device = None;
    session.update_audio_settings(settings.clone(), &audio).unwrap();
    assert_eq!(audio.current_settings().unwrap().selected_midi_output_device, None);

    settings.selected_midi_output_device = Some("LT Loopback".into());
    settings.midi_virtual_port = true;
    session.update_audio_settings(settings.clone(), &audio).unwrap();
    let copy = audio.current_settings().unwrap();
    assert_eq!(copy.selected_midi_output_device.as_deref(), Some("LT Loopback"));
    assert!(copy.midi_virtual_port);
}

#[test]
fn changing_the_output_device_reopens_the_stream() {
    let previous = crate::infra::settings::AppSettings::default();
    let mut next = previous.clone();
    next.selected_output_device_id = Some("otro-dispositivo".into());

    let plan = plan_audio_settings_change(&previous, &next);

    assert!(plan.apply);
    assert!(plan.rebuild_stream);
}

pub(crate) fn song_with_intro_chorus_bridge() -> Song {
    let mut song = demo_song();
    for (id, name, start_seconds, digit) in [
        ("intro", "Intro", 0.0, 1),
        ("chorus", "Coro", 4.0, 2),
        ("bridge", "Puente", 8.0, 3),
    ] {
        song.section_markers.push(Marker { owner_region_id: None,
            id: id.into(),
            name: name.into(),
            start_seconds,
            digit: Some(digit),
            kind: MarkerKind::Custom,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        });
    }
    song
}

fn mute_cue_at(at_seconds: f64) -> crate::audio::automation::AutomationCue {
    crate::audio::automation::AutomationCue {
        origin: None,
        lead: None,
        id: "mute_before_chorus".into(),
        name: "Mute".into(),
        at_seconds,
        enabled: true,
        max_runs: None,
        actions: vec![crate::audio::automation::AutomationAction::SetTrackMute {
            track_id: "track_1".into(),
            muted: true,
        }],
    }
}

/// Field report: a mute cue right before the chorus, vamp on the chorus, then
/// a jump back to the intro. The playhead crosses the cue again on its way to
/// the vamp, so the cue has to be armed even though the vamp is still on.
#[test]
fn jumping_back_with_a_vamp_on_rearms_the_cues_before_the_vamp() {
    let mut session = session_with_song_dir("vamp-automation", song_with_intro_chorus_bridge());
    session.automation.cues = vec![mute_cue_at(3.0)];
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play should succeed");
    session.seek(5.0, &audio).expect("seek should succeed");
    session
        .toggle_vamp(libretracks_audio::VampMode::Section, &audio)
        .expect("vamp should toggle on");
    assert!(session.engine.active_vamp().is_some());

    session
        .schedule_marker_jump(
            "intro",
            JumpTrigger::Immediate,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should succeed");

    assert!(session.engine.active_vamp().is_some());
    assert!(session.engine.position_seconds() < 3.0);
    let job = session
        .active_automation_job
        .as_ref()
        .expect("the cue before the vamp should be armed");
    assert_eq!(job.cue_id, "mute_before_chorus");
    // The vamp owns the native scheduler: nothing is armed as a jump.
    assert!(session.pending_automation_jump.is_none());
}

#[test]
fn a_vamp_does_not_arm_cues_past_its_end() {
    let mut session = session_with_song_dir("vamp-automation-end", song_with_intro_chorus_bridge());
    session.automation.cues = vec![mute_cue_at(9.0)];
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play should succeed");
    session.seek(5.0, &audio).expect("seek should succeed");
    session
        .toggle_vamp(libretracks_audio::VampMode::Section, &audio)
        .expect("vamp should toggle on");

    assert!(session.active_automation_job.is_none());

    session
        .toggle_vamp(libretracks_audio::VampMode::Section, &audio)
        .expect("vamp should toggle off");
    assert!(session.engine.active_vamp().is_none());
    assert_eq!(
        session
            .active_automation_job
            .as_ref()
            .map(|job| job.cue_id.as_str()),
        Some("mute_before_chorus"),
        "turning the vamp off re-arms the cue ahead"
    );
}

/// Field report: a cue placed ON the chorus marker never fired when a jump
/// landed on the chorus, because arming only looked strictly ahead of the
/// playhead. With and without a vamp running.
#[test]
fn a_jump_landing_on_a_cue_fires_it() {
    for with_vamp in [false, true] {
        let mut session = session_with_song_dir("landing-cue", song_with_intro_chorus_bridge());
        session.automation.cues = vec![mute_cue_at(4.0)];
        let audio = crate::audio::engine::AudioController::default();

        session.play(&audio).expect("play should succeed");
        session.seek(6.0, &audio).expect("seek should succeed");
        if with_vamp {
            session
                .toggle_vamp(libretracks_audio::VampMode::Section, &audio)
                .expect("vamp should toggle on");
        }
        session
            .schedule_marker_jump(
                "chorus",
                JumpTrigger::Immediate,
                TransitionType::Instant,
                &audio,
            )
            .expect("jump should succeed");

        assert_eq!(
            session
                .active_automation_job
                .as_ref()
                .map(|job| job.cue_id.as_str()),
            Some("mute_before_chorus"),
            "with_vamp={with_vamp}"
        );
    }
}

/// Same report for MIDI: a lyrics change placed on the chorus marker has to go
/// out when a jump lands there, so the cursor must sit just before the landing
/// point (the tick window is `(cursor, now]`), not on it — and not stay where
/// the jump started, which silenced MIDI until the playhead got back there.
#[test]
fn a_jump_puts_the_midi_cursor_just_before_the_landing_point() {
    let mut session = session_with_song_dir("landing-midi", song_with_intro_chorus_bridge());
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play should succeed");
    session.seek(6.0, &audio).expect("seek should succeed");
    session
        .schedule_marker_jump(
            "chorus",
            JumpTrigger::Immediate,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should succeed");

    assert!(session.midi_cursor_seconds < 4.0);
    assert!(session.midi_cursor_seconds > 3.99);
}

fn jump_cue(id: &str, at_seconds: f64, marker_id: &str) -> crate::audio::automation::AutomationCue {
    crate::audio::automation::AutomationCue {
        origin: None,
        lead: None,
        id: id.into(),
        name: id.into(),
        at_seconds,
        enabled: true,
        max_runs: None,
        actions: vec![crate::audio::automation::AutomationAction::Jump {
            target: crate::audio::automation::AutomationJumpTarget::Marker {
                marker_id: marker_id.into(),
            },
            transition: Default::default(),
            mix_scene_id: None,
        }],
    }
}

/// Field report: a cue before the intro jumps back to the chorus. After that
/// jump lands, the same cue has to be armed again for the next pass — it is
/// only kept off the landing point, not out of the song.
#[test]
fn a_cue_that_jumps_back_is_armed_again_for_the_next_pass() {
    let mut session = session_with_song_dir("loop-back", song_with_intro_chorus_bridge());
    session.automation.cues = vec![jump_cue("back_to_chorus", 7.5, "chorus")];
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play should succeed");
    session.seek(4.0, &audio).expect("seek should succeed");
    // What the native-jump completion does once the cue's jump has landed.
    session.record_automation_cue_run("back_to_chorus");
    session
        .arm_automation_from_landing(&audio, 4.0, Some("back_to_chorus"))
        .expect("arming should succeed");

    assert_eq!(
        session
            .pending_automation_jump
            .as_ref()
            .map(|pending| pending.cue_id.as_str()),
        Some("back_to_chorus")
    );
}

/// A jump cue placed right on the marker a jump lands on fires right after
/// the landing instead of being dropped.
#[test]
fn a_jump_cue_on_the_landing_point_fires_right_after_landing() {
    let mut session = session_with_song_dir("landing-jump", song_with_intro_chorus_bridge());
    session.automation.cues = vec![jump_cue("chorus_to_bridge", 4.0, "bridge")];
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play should succeed");
    session.seek(6.0, &audio).expect("seek should succeed");
    session
        .schedule_marker_jump(
            "chorus",
            JumpTrigger::Immediate,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should succeed");

    let pending = session
        .pending_automation_jump
        .as_ref()
        .expect("the cue on the landing point should be armed");
    assert_eq!(pending.cue_id, "chorus_to_bridge");
    assert!(pending.execute_at_seconds > session.engine.position_seconds());
    assert!(pending.execute_at_seconds < 4.1);
}

/// Field report: with a jump programmed for the next marker, a mute cue
/// halfway there never fired (MIDI did). While the programmed jump waits, the
/// cues before it are armed as timeline jobs; their own jump is left out so
/// the jump the user asked for wins.
#[test]
fn cues_before_a_programmed_jump_still_fire_while_it_waits() {
    let mut session = session_with_song_dir("programmed-jump", song_with_intro_chorus_bridge());
    session.automation.cues = vec![mute_cue_at(6.0)];
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play should succeed");
    session.seek(5.0, &audio).expect("seek should succeed");
    session
        .schedule_marker_jump(
            "intro",
            JumpTrigger::NextMarker,
            TransitionType::Instant,
            &audio,
        )
        .expect("jump should be programmed");

    assert!(session.engine.pending_marker_jump().is_some());
    assert_eq!(
        session
            .active_automation_job
            .as_ref()
            .map(|job| job.cue_id.as_str()),
        Some("mute_before_chorus")
    );
    assert!(session.pending_automation_jump.is_none());

    session
        .cancel_marker_jump(&audio)
        .expect("cancel should succeed");
    assert!(
        session.active_automation_job.is_some(),
        "cancelling the programmed jump keeps the cue armed"
    );
}

#[test]
fn setting_song_tempo_turns_warp_on_and_scales_every_marker_inside() {
    let mut song = demo_song();
    song.tempo_markers = vec![TempoMarker {
        id: "tempo_inside".into(),
        start_seconds: 6.0,
        bpm: 130.0,
        ramp: false,
        source_bpm: None,
    }];
    let mut session = session_with_song_dir("region-tempo-scales-markers", song);
    let audio = crate::audio::engine::AudioController::default();

    session
        .set_song_region_tempo("region_1", 132.0, &audio)
        .expect("song tempo should change");

    let song = session.engine.song().expect("song should be loaded");
    let region = &song.regions[0];
    assert!(region.warp_enabled, "changing the tempo turns warp on");
    assert_eq!(region.warp_source_bpm, Some(120.0));
    assert!((song.bpm - 132.0).abs() < 1e-9);
    // Same factor (×1,1) for the marker inside: the whole song speeds up.
    assert!((song.tempo_markers[0].bpm - 143.0).abs() < 1e-9);
    validate_song(song).expect("song should validate");
}

#[test]
fn changing_a_tempo_marker_of_a_slowed_song_at_its_view_position_edits_it() {
    // Field report: changing the bpm added a second marker a few seconds
    // before the real one. The UI sent the marker's source position, and this
    // command takes view seconds and converts them again.
    let mut song = demo_song();
    song.tempo_markers = vec![TempoMarker {
        id: "tempo_inside".into(),
        start_seconds: 6.0,
        bpm: 130.0,
        ramp: false,
        source_bpm: None,
    }];
    let mut session = session_with_song_dir("tempo-marker-edit-slowed-song", song);
    let audio = crate::audio::engine::AudioController::default();
    session
        .set_song_region_tempo("region_1", 108.0, &audio)
        .expect("song tempo should change");
    let view_start = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist")
        .tempo_markers[0]
        .start_seconds;
    assert!(view_start > 6.1, "a slowed song moves the marker later in view");

    session
        .upsert_song_tempo_marker(view_start, 100.0, &audio)
        .expect("tempo marker should update");

    let song = session.engine.song().expect("song should be loaded");
    assert_eq!(song.tempo_markers.len(), 1);
    assert_eq!(song.tempo_markers[0].id, "tempo_inside");
    assert!((song.tempo_markers[0].start_seconds - 6.0).abs() < 1e-6);
    assert_eq!(song.tempo_markers[0].bpm, 100.0);
}

#[test]
fn setting_one_song_tempo_leaves_the_neighbours_alone_and_original_undoes_it() {
    let mut session = session_with_song_dir(
        "region-tempo-neighbours",
        demo_song_with_region_changes_and_sections(),
    );
    let audio = crate::audio::engine::AudioController::default();

    session
        .set_song_region_tempo("region_2", 150.0, &audio)
        .expect("song tempo should change");
    {
        let song = session.engine.song().expect("song should be loaded");
        let bpm_at = |region_id: &str| {
            let region = song.regions.iter().find(|r| r.id == region_id).unwrap();
            libretracks_core::effective_bpm_at(song, region.start_seconds)
        };
        assert!((bpm_at("region_1") - 120.0).abs() < 1e-9);
        assert!((bpm_at("region_2") - 150.0).abs() < 1e-9);
        // The following song used to inherit 120 BPM: it keeps it.
        assert!((bpm_at("region_3") - 120.0).abs() < 1e-9);
        let regions = &song.regions;
        assert!(!regions[0].warp_enabled && !regions[2].warp_enabled);
        assert_eq!(regions[1].warp_source_bpm, Some(120.0));
        validate_song(song).expect("song should validate");
    }

    session
        .set_song_region_tempo("region_2", 120.0, &audio)
        .expect("original tempo should apply");
    let song = session.engine.song().expect("song should be loaded");
    let region = song.regions.iter().find(|r| r.id == "region_2").unwrap();
    assert!(
        (libretracks_core::warp::region_warp_ratio_in_song(region, song) - 1.0).abs() < 1e-9,
        "back to the original tempo the ratio is exactly 1"
    );
}

#[test]
fn setting_song_tempo_out_of_range_changes_nothing() {
    let mut song = demo_song();
    song.tempo_markers = vec![TempoMarker {
        id: "tempo_inside".into(),
        start_seconds: 6.0,
        bpm: 250.0,
        ramp: false,
        source_bpm: None,
    }];
    let mut session = session_with_song_dir("region-tempo-out-of-range", song);
    let audio = crate::audio::engine::AudioController::default();

    // ×2 would push the inner 250 BPM marker to 500.
    assert!(session.set_song_region_tempo("region_1", 240.0, &audio).is_err());
    let song = session.engine.song().expect("song should be loaded");
    assert!(!song.regions[0].warp_enabled);
    assert_eq!(song.bpm, 120.0);
}

// ── Cambios de nota ────────────────────────────────────────────────────────

fn key_change(start_seconds: f64, key: &str) -> super::KeyChangeInput {
    super::KeyChangeInput {
        id: None,
        start_seconds,
        key: key.into(),
    }
}

fn region_keys(session: &mut DesktopSession, region_id: &str) -> (Option<String>, Vec<(f64, String)>) {
    let view = session
        .song_view()
        .expect("song view should build")
        .expect("song summary should exist");
    let region = view
        .regions
        .iter()
        .find(|region| region.id == region_id)
        .expect("region");
    (
        region.key.clone(),
        region
            .key_changes
            .iter()
            .map(|change| (change.start_seconds, change.key.clone()))
            .collect(),
    )
}

#[test]
fn key_changes_are_stored_relative_to_the_song_and_shown_on_the_timeline() {
    let mut session = session_with_song_dir("key-changes", demo_song_with_region_changes_and_sections());
    let audio = crate::audio::engine::AudioController::default();
    session
        .update_song_region_key("region_2", Some("D".into()), &audio)
        .expect("key");
    session
        .set_song_region_key_changes(
            "region_2",
            vec![
                key_change(12.0, "F#"),
                key_change(10.0, "E"),
                // Fuera de la canción y repitiendo la nota: se descartan.
                key_change(15.0, "G"),
                key_change(11.0, "E"),
            ],
            &audio,
        )
        .expect("key changes");

    assert_eq!(
        region_keys(&mut session, "region_2"),
        (Some("D".into()), vec![(10.0, "E".into()), (12.0, "F#".into())])
    );
    let song = session.engine.song().expect("song");
    let region = song.regions.iter().find(|r| r.id == "region_2").unwrap();
    assert_eq!(region.key_changes[0].offset_seconds, 2.0);
    assert_eq!(region.key_at(13.0), Some("F#"));

    session.undo_action(&audio).expect("undo");
    assert_eq!(region_keys(&mut session, "region_2"), (Some("D".into()), vec![]));
}

#[test]
fn splitting_a_song_shares_out_its_key_changes() {
    let mut session = session_with_song_dir("key-split", demo_song_with_region_changes_and_sections());
    let audio = crate::audio::engine::AudioController::default();
    session
        .update_song_region_key("region_1", Some("D".into()), &audio)
        .expect("key");
    session
        .set_song_region_key_changes(
            "region_1",
            vec![key_change(2.0, "E"), key_change(6.0, "F")],
            &audio,
        )
        .expect("key changes");
    session
        .split_song_region("region_1", 4.0, &audio)
        .expect("split");

    assert_eq!(
        region_keys(&mut session, "region_1"),
        (Some("D".into()), vec![(2.0, "E".into())])
    );
    let view = session.song_view().unwrap().unwrap();
    let right = view
        .regions
        .iter()
        .find(|r| (r.start_seconds - 4.0).abs() < 1e-4)
        .expect("right half");
    assert_eq!(right.key.as_deref(), Some("E"));
    assert_eq!(right.key_changes.len(), 1);
    assert_eq!(right.key_changes[0].start_seconds, 6.0);
    assert_eq!(right.key_changes[0].key, "F");
}

#[test]
fn resizing_a_song_keeps_its_key_changes_where_they_sound() {
    let mut session = session_with_song_dir("key-resize", demo_song_with_region_changes_and_sections());
    let audio = crate::audio::engine::AudioController::default();
    session
        .update_song_region_key("region_3", Some("D".into()), &audio)
        .expect("key");
    session
        .set_song_region_key_changes("region_3", vec![key_change(16.0, "E")], &audio)
        .expect("key changes");
    session
        .update_song_region("region_3", "Outro", 15.0, 18.0, &audio)
        .expect("resize");

    assert_eq!(
        region_keys(&mut session, "region_3"),
        (Some("D".into()), vec![(16.0, "E".into())])
    );
    let song = session.engine.song().expect("song");
    let region = song.regions.iter().find(|r| r.id == "region_3").unwrap();
    assert_eq!(region.key_changes[0].offset_seconds, 1.0);
}

fn click_guide_cue(
    action: crate::audio::automation::AutomationAction,
) -> crate::audio::automation::AutomationCue {
    crate::audio::automation::AutomationCue {
        origin: None,
        lead: None,
        id: "cue_click".into(),
        name: "Click".into(),
        at_seconds: 1.0,
        enabled: true,
        max_runs: None,
        actions: vec![action],
    }
}

/// A click cue changes only what it names: switching the click on for the
/// chorus must not also reset the sounds the user picked by hand.
#[test]
fn automation_metronome_patches_only_the_named_settings() {
    use crate::audio::automation::AutomationAction;

    let mut session = session_with_song_dir("automation-metronome-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let mut before = audio.current_settings().expect("settings");
    before.metronome_enabled = false;
    before.metronome_accent_preset = 3;
    before.metronome_accent_pitch = 5.0;
    before.metronome_volume = 0.4;
    audio
        .replace_settings(before.clone())
        .expect("seed settings");

    session
        .apply_automation_action(
            &AutomationAction::SetMetronome {
                enabled: Some(true),
                accent_enabled: Some(false),
                accent_preset: None,
                beat_preset: Some(6),
                subdivision: Some(3),
                subdivision_preset: None,
                output: None,
            },
            &audio,
        )
        .expect("click cue should apply");

    let after = audio.current_settings().expect("settings");
    assert!(after.metronome_enabled);
    assert!(!after.metronome_accent_enabled);
    assert_eq!(after.metronome_beat_preset, 6);
    assert_eq!(after.metronome_subdivision, 3);
    assert_eq!(after.metronome_accent_preset, 3, "unset field stays");
    assert_eq!(
        after.metronome_accent_pitch, 5.0,
        "pitch is not automatable"
    );
    assert_eq!(after.metronome_volume, 0.4, "volume is not automatable");
    assert_eq!(after.metronome_output, before.metronome_output);
}

#[test]
fn automation_voice_guide_patches_only_the_named_settings() {
    use crate::audio::automation::AutomationAction;
    use libretracks_core::VoiceGuideCountStyle;

    let mut session = session_with_song_dir("automation-voice-guide-demo", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let mut before = audio.current_settings().expect("settings");
    before.voice_guide_volume = 0.7;
    before.voice_guide_lead_bars = 2;
    audio
        .replace_settings(before.clone())
        .expect("seed settings");

    session
        .apply_automation_action(
            &AutomationAction::SetVoiceGuide {
                enabled: Some(true),
                language: Some("en".into()),
                output: None,
                lead_bars: None,
                count_in_enabled: Some(true),
                count_style: Some(VoiceGuideCountStyle::HalfTime),
            },
            &audio,
        )
        .expect("voice guide cue should apply");

    let after = audio.current_settings().expect("settings");
    assert!(after.voice_guide_enabled);
    assert_eq!(after.voice_guide_language, "en");
    assert!(after.voice_guide_count_in_enabled);
    assert_eq!(
        after.voice_guide_count_style,
        VoiceGuideCountStyle::HalfTime
    );
    assert_eq!(after.voice_guide_lead_bars, 2, "unset field stays");
    assert_eq!(after.voice_guide_volume, 0.7, "volume is not automatable");
    assert_eq!(after.voice_guide_output, before.voice_guide_output);
}

#[test]
fn automation_click_and_guide_cues_are_validated() {
    use crate::audio::automation::AutomationAction;

    let song = demo_song();
    let automation = AutomationDocument::default();
    let validate = |action: AutomationAction| {
        super::validate_automation_cue(&song, &automation, &click_guide_cue(action))
    };
    let metronome =
        |accent_preset: Option<i32>, subdivision: Option<i32>| AutomationAction::SetMetronome {
            enabled: None,
            accent_enabled: None,
            accent_preset,
            beat_preset: None,
            subdivision,
            subdivision_preset: None,
            output: None,
        };
    let voice = |language: Option<&str>, lead_bars: Option<i32>| AutomationAction::SetVoiceGuide {
        enabled: Some(true),
        language: language.map(str::to_string),
        output: None,
        lead_bars,
        count_in_enabled: None,
        count_style: None,
    };

    assert!(
        validate(metronome(None, None)).is_err(),
        "a cue that changes nothing"
    );
    assert!(validate(metronome(Some(7), Some(4))).is_ok());
    assert!(validate(metronome(Some(8), None)).is_err(), "unknown sound");
    assert!(
        validate(metronome(None, Some(5))).is_err(),
        "unknown subdivision"
    );

    assert!(validate(voice(Some("es"), Some(1))).is_ok());
    assert!(validate(voice(Some("pt"), None)).is_ok(), "bundled Portuguese");
    // Downloaded on another device: kept, and spoken in English meanwhile.
    assert!(validate(voice(Some("uk"), None)).is_ok());
    assert!(validate(voice(Some("../es"), None)).is_err(), "not a language code");
    assert!(
        validate(voice(None, Some(3))).is_err(),
        "lead-in is 1 or 2 bars"
    );
    assert!(validate(AutomationAction::SetVoiceGuide {
        enabled: None,
        language: None,
        output: None,
        lead_bars: None,
        count_in_enabled: None,
        count_style: None,
    })
    .is_err());
}

#[test]
fn clip_fades_are_clamped_to_the_clip_and_undo_in_one_step() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "clip-fades-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &demo_song()).expect("song should save");

    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session
        .engine
        .load_song(demo_song())
        .expect("song should load into engine");
    let audio = crate::audio::engine::AudioController::default();
    let fades_of = |session: &mut DesktopSession| {
        let clip = session
            .song_view()
            .expect("song view should build")
            .expect("song summary should exist")
            .clips
            .into_iter()
            .find(|clip| clip.id == "clip_1")
            .expect("clip should exist");
        (clip.fade_in_seconds, clip.fade_out_seconds)
    };

    // clip_1 lasts 4 s: a 3 s fade out after a 1.5 s fade in only gets 2.5 s.
    session
        .update_clip_fades(&["clip_1".to_string()], Some(1.5), Some(3.0), Default::default(), &audio)
        .expect("fades should update");
    assert_eq!(fades_of(&mut session), (Some(1.5), Some(2.5)));

    // `None` leaves the other fade alone; a longer fade in pushes it back.
    session
        .update_clip_fades(&["clip_1".to_string()], Some(3.0), None, Default::default(), &audio)
        .expect("fade in should update");
    assert_eq!(fades_of(&mut session), (Some(3.0), Some(1.0)));

    // 0 removes it.
    session
        .update_clip_fades(&["clip_1".to_string()], Some(0.0), Some(0.0), Default::default(), &audio)
        .expect("fades should clear");
    assert_eq!(fades_of(&mut session), (None, None));

    session.undo_action(&audio).expect("undo should work");
    assert_eq!(fades_of(&mut session), (Some(3.0), Some(1.0)));

    assert!(session
        .update_clip_fades(&["missing".to_string()], Some(1.0), None, Default::default(), &audio)
        .is_err());
}

#[test]
fn clip_fade_curves_are_clamped_and_kept_when_not_given() {
    let root = tempdir().expect("temp dir should exist");
    let song_dir =
        create_song_folder(root.path(), "clip-curves-demo").expect("song dir should exist");
    fs::create_dir_all(song_dir.join("audio")).expect("audio dir should exist");
    save_song(&song_dir, &demo_song()).expect("song should save");
    let mut session = DesktopSession::default();
    session.song_dir = Some(song_dir.clone());
    session.engine.load_song(demo_song()).expect("song should load into engine");
    let audio = crate::audio::engine::AudioController::default();
    let curves_of = |session: &mut DesktopSession| {
        let clip = session
            .song_view()
            .expect("song view should build")
            .expect("song summary should exist")
            .clips
            .into_iter()
            .find(|clip| clip.id == "clip_1")
            .expect("clip should exist");
        (clip.fade_in_curve, clip.fade_out_curve)
    };
    let ids = ["clip_1".to_string()];
    let curves = |fade_in_curve, fade_out_curve| crate::state::arrangement::ClipFadeCurveUpdate {
        fade_in_curve,
        fade_out_curve,
    };

    use libretracks_core::FadeCurve;
    let point = |x, y| FadeCurve { x, y };

    // Out of the unit square is pulled back into it.
    session
        .update_clip_fades(
            &ids,
            Some(1.0),
            Some(1.0),
            curves(Some(point(0.2, 0.9)), Some(point(-1.0, 3.0))),
            &audio,
        )
        .expect("curves should update");
    assert_eq!(
        curves_of(&mut session),
        (Some(point(0.2, 0.9)), Some(point(0.0, 1.0)))
    );

    // Changing only a length keeps both curves.
    session
        .update_clip_fades(&ids, Some(2.0), None, Default::default(), &audio)
        .expect("fade should update");
    assert_eq!(
        curves_of(&mut session),
        (Some(point(0.2, 0.9)), Some(point(0.0, 1.0)))
    );

    // A straight control point is stored as no curve.
    session
        .update_clip_fades(&ids, None, None, curves(Some(FadeCurve::LINEAR), None), &audio)
        .expect("curve should reset");
    assert_eq!(curves_of(&mut session).0, None);
}

// ---- Lead time on automation cues (plan lead-time) -------------------------

fn lead_cue(
    id: &str,
    at_seconds: f64,
    lead_seconds: f64,
    action: crate::audio::automation::AutomationAction,
) -> crate::audio::automation::AutomationCue {
    crate::audio::automation::AutomationCue {
        origin: None,
        lead: Some(libretracks_core::lead_time::LeadTime::Seconds {
            seconds: lead_seconds,
        }),
        id: id.into(),
        name: id.into(),
        at_seconds,
        enabled: true,
        max_runs: None,
        actions: vec![action],
    }
}

fn mute_track_1() -> crate::audio::automation::AutomationAction {
    crate::audio::automation::AutomationAction::SetTrackMute {
        track_id: "track_1".into(),
        muted: true,
    }
}

fn solo_track_1() -> crate::audio::automation::AutomationAction {
    crate::audio::automation::AutomationAction::SetTrackSolo {
        track_id: "track_1".into(),
        solo: true,
    }
}

fn track_1_state(session: &DesktopSession) -> (bool, bool) {
    let track = session
        .engine
        .song()
        .and_then(|song| song.tracks.iter().find(|track| track.id == "track_1"))
        .expect("track_1");
    (track.muted, track.solo)
}

/// Move the playhead as playback would (no landing), then run the lead walk.
fn play_lead_walk_to(session: &mut DesktopSession, seconds: f64, audio: &crate::audio::engine::AudioController) {
    session
        .engine
        .sync_position_preserving_transport_state(seconds)
        .expect("position");
    session
        .advance_automation_lead_cues(audio)
        .expect("lead walk");
}

#[test]
fn a_cue_with_lead_fires_its_actions_ahead_and_is_not_armed_in_the_slot() {
    let mut session = session_with_song_dir("lead-linear", song_with_intro_chorus_bridge());
    session.automation.cues = vec![lead_cue("chorus_lyric", 4.0, 1.0, mute_track_1())];
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play");
    session.seek(2.0, &audio).expect("seek");
    // The lead walk owns it: the single armed-cue slot leaves it alone.
    assert!(session.active_automation_job.is_none());
    assert!(session.pending_automation_jump.is_none());

    play_lead_walk_to(&mut session, 2.9, &audio);
    assert_eq!(track_1_state(&session), (false, false));
    play_lead_walk_to(&mut session, 3.1, &audio);
    assert_eq!(track_1_state(&session), (true, false), "fires at 3.0, a second early");
}

#[test]
fn a_jump_landing_inside_a_lead_window_fires_the_cue_on_landing() {
    let mut session = session_with_song_dir("lead-landing", song_with_intro_chorus_bridge());
    session.automation.cues = vec![lead_cue("chorus_lyric", 4.0, 1.0, mute_track_1())];
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play");
    session.seek(6.0, &audio).expect("seek");
    session
        .schedule_marker_jump("chorus", JumpTrigger::Immediate, TransitionType::Instant, &audio)
        .expect("jump");
    session
        .advance_automation_lead_cues(&audio)
        .expect("lead walk");
    assert_eq!(track_1_state(&session), (true, false));
}

/// The issue's case: in the intro, a jump armed for the next marker (the
/// chorus, at 4 s) goes to the bridge instead. The bridge's cue goes out a
/// second before the jump; the chorus' cue, which would also go out at 3 s, is
/// held back.
#[test]
fn a_pending_jump_fires_the_target_cue_ahead_and_holds_back_the_skipped_one() {
    let mut session = session_with_song_dir("lead-jump", song_with_intro_chorus_bridge());
    session.automation.cues = vec![
        lead_cue("chorus_lyric", 4.0, 1.0, solo_track_1()),
        lead_cue("bridge_lyric", 8.0, 1.0, mute_track_1()),
    ];
    let audio = crate::audio::engine::AudioController::default();

    session.play(&audio).expect("play");
    session.seek(1.0, &audio).expect("seek");
    session
        .schedule_marker_jump("bridge", JumpTrigger::NextMarker, TransitionType::Instant, &audio)
        .expect("jump");
    assert!(
        session.engine.pending_marker_jump().is_some(),
        "the jump waits for the chorus marker"
    );

    // Steps under a second, like real ticks (a longer one is a stall).
    for step in [1.5, 2.0, 2.5, 2.9] {
        play_lead_walk_to(&mut session, step, &audio);
    }
    assert_eq!(track_1_state(&session), (false, false));
    play_lead_walk_to(&mut session, 3.5, &audio);
    assert_eq!(
        track_1_state(&session),
        (true, false),
        "bridge cue (mute) fired, chorus cue (solo) held back"
    );
}

/// Alt/Option+drag onto another lane: the copy lands on that track; a folder
/// is refused like it is for a move.
#[test]
fn duplicating_clips_onto_another_track() {
    let mut song = demo_song();
    let mut second = song.tracks[0].clone();
    second.id = "track_2".into();
    second.name = "Second".into();
    let mut folder = song.tracks[0].clone();
    folder.id = "folder_1".into();
    folder.kind = libretracks_core::TrackKind::Folder;
    song.tracks.push(second);
    song.tracks.push(folder);
    let mut session = session_with_song_dir("duplicate-to-track", song);
    let audio = crate::audio::engine::AudioController::default();

    session
        .duplicate_clips_to_tracks(&[("clip_1".into(), 6.0, Some("track_2".into()))], &audio)
        .expect("copy onto another track");
    let song = session.engine.song().expect("song");
    let copy = song.clips.iter().find(|clip| clip.id != "clip_1").expect("copy");
    assert_eq!(copy.track_id, "track_2");
    assert_eq!(
        song.clips.iter().find(|clip| clip.id == "clip_1").map(|clip| clip.track_id.as_str()),
        Some("track_1"),
        "the original stays where it was"
    );

    assert!(session
        .duplicate_clips_to_tracks(&[("clip_1".into(), 8.0, Some("folder_1".into()))], &audio)
        .is_err());
}

#[test]
fn color_tracks_by_group_paints_known_names_in_one_undo_step() {
    let mut song = demo_song();
    let base = song.tracks[0].clone();
    let with = |id: &str, name: &str, kind: TrackKind, color: Option<&str>| Track {
        id: id.into(),
        name: name.into(),
        kind,
        color: color.map(str::to_string),
        ..base.clone()
    };
    song.tracks = vec![
        with("track_1", "EG 1", TrackKind::Audio, Some("#E35D5B")),
        with("t_ag", "AG", TrackKind::Audio, None),
        with("t_odd", "Coalo 01", TrackKind::Audio, Some("#123456")),
        with("t_dir", "Guitarras", TrackKind::Folder, Some("#654321")),
        with("t_click", "Click", TrackKind::Audio, None),
    ];
    let mut session = session_with_song_dir("color-by-group", song);
    let audio = crate::audio::engine::AudioController::default();
    let colour = |session: &DesktopSession, id: &str| {
        session.engine.song().unwrap().tracks.iter().find(|t| t.id == id).unwrap().color.clone()
    };

    // Solo la selección: el click no se toca.
    let undo_depth = session.undo_stack.len();
    let revision = session.project_revision;
    session
        .color_tracks_by_group(&["track_1".into(), "t_ag".into(), "t_odd".into(), "t_dir".into()], &audio)
        .expect("color by group");
    assert_eq!(colour(&session, "track_1").as_deref(), Some("#EE8A3C"));
    assert_eq!(colour(&session, "t_ag").as_deref(), Some("#E0A83A"));
    // Lo que no se reconoce y las carpetas se quedan como estaban.
    assert_eq!(colour(&session, "t_odd").as_deref(), Some("#123456"));
    assert_eq!(colour(&session, "t_dir").as_deref(), Some("#654321"));
    assert_eq!(colour(&session, "t_click"), None);
    assert_eq!(session.undo_stack.len(), undo_depth + 1, "una sola entrada de deshacer");
    assert_eq!(session.project_revision, revision + 1);

    // Repetirlo no cambia nada: ni historial ni revisión.
    session
        .color_tracks_by_group(&["track_1".into(), "t_ag".into()], &audio)
        .expect("no-op");
    assert_eq!(session.undo_stack.len(), undo_depth + 1);
    assert_eq!(session.project_revision, revision + 1);

    // Lista vacía = todas: ahora le toca al click.
    session.color_tracks_by_group(&[], &audio).expect("all tracks");
    assert_eq!(colour(&session, "t_click").as_deref(), Some("#E35D5B"));

    // Deshacer devuelve los colores de antes.
    session.undo_action(&audio).expect("undo all");
    session.undo_action(&audio).expect("undo selection");
    assert_eq!(colour(&session, "track_1").as_deref(), Some("#E35D5B"));
    assert_eq!(colour(&session, "t_ag"), None);
}

#[test]
fn sort_tracks_by_group_reorders_in_one_undo_step_and_is_a_no_op_when_sorted() {
    let mut song = demo_song();
    let base = song.tracks[0].clone();
    let with = |id: &str, name: &str| Track { id: id.into(), name: name.into(), ..base.clone() };
    song.tracks = vec![with("track_1", "EG 1"), with("t_odd", "Coalo"), with("t_click", "Click")];
    let mut session = session_with_song_dir("sort-by-group", song);
    let audio = crate::audio::engine::AudioController::default();
    let order = |session: &DesktopSession| -> Vec<String> {
        session.engine.song().unwrap().tracks.iter().map(|t| t.id.clone()).collect()
    };

    let undo_depth = session.undo_stack.len();
    session.sort_tracks_by_group(&audio).expect("sort");
    assert_eq!(order(&session), ["t_click", "track_1", "t_odd"]);
    assert_eq!(session.undo_stack.len(), undo_depth + 1);

    let revision = session.project_revision;
    session.sort_tracks_by_group(&audio).expect("already sorted");
    assert_eq!(session.undo_stack.len(), undo_depth + 1);
    assert_eq!(session.project_revision, revision);

    session.undo_action(&audio).expect("undo");
    assert_eq!(order(&session), ["track_1", "t_odd", "t_click"]);
}

#[test]
fn a_dropped_multitrack_lands_sorted_by_group() {
    let mut session = session_with_song_dir("drop-sorted-by-group", demo_song());
    let audio = crate::audio::engine::AudioController::default();
    let song_dir = session.song_dir.clone().expect("song dir should exist");
    let requests: Vec<CreateAudioTrackWithClipRequest> = ["Bass", "Click", "EG 1", "Guide"]
        .iter()
        .map(|name| {
            let file = format!("{name}.wav");
            write_silent_test_wav(&song_dir.join("audio").join(&file), 1);
            CreateAudioTrackWithClipRequest {
                track_name: name.to_string(),
                file_path: format!("audio/{file}"),
                timeline_start_seconds: 0.0,
            }
        })
        .collect();
    session.create_audio_tracks_with_clips(&requests, &audio).expect("drop");
    let names: Vec<String> = session
        .engine
        .song()
        .unwrap()
        .tracks
        .iter()
        .skip(1) // la pista de la demo, que ya estaba
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(names, ["Click", "Guide", "Bass", "EG 1"]);
}

#[test]
fn clip_volume_applies_to_every_clip_and_undoes_in_one_step() {
    let mut song = demo_song();
    let mut second = song.clips[0].clone();
    second.id = "clip_2".into();
    second.timeline_start_seconds = 6.0;
    song.clips.push(second);
    let mut session = session_with_song_dir("clip-volume-demo", song);
    let audio = crate::audio::engine::AudioController::default();
    let gains = |session: &DesktopSession| -> Vec<f64> {
        session.engine.song().unwrap().clips.iter().map(|clip| clip.gain).collect()
    };
    let ids = ["clip_1".to_string(), "clip_2".to_string()];

    session.update_clip_gain(&ids, 1.6, &audio).expect("volume should update");
    assert_eq!(gains(&session), vec![1.6, 1.6]);
    session.undo_action(&audio).expect("undo should work");
    assert_eq!(gains(&session), vec![1.0, 1.0]);

    for bad in [f64::NAN, -0.1, 10.5] {
        assert!(session.update_clip_gain(&ids, bad, &audio).is_err(), "{bad}");
    }
    assert!(session.update_clip_gain(&["missing".to_string()], 1.0, &audio).is_err());
    assert_eq!(gains(&session), vec![1.0, 1.0], "a refused change leaves nothing behind");
}
