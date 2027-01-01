use crate::commands::*;

// Helper: serialize → deserialize → must equal original tag.
fn round_trip_type(cmd: &EngineCommand) -> String {
    let json = serde_json::to_string(cmd).expect("serialize");
    let v: serde_json::Value = serde_json::from_str(&json).expect("parse");
    v["type"].as_str().unwrap_or("").to_owned()
}

fn round_trip(cmd: &EngineCommand) -> EngineCommand {
    let json = serde_json::to_string(cmd).expect("serialize");
    serde_json::from_str(&json).expect("deserialize")
}

// ── Transport ───────────────────────────────────────────────────────────────

#[test]
fn play_round_trip() {
    assert_eq!(round_trip_type(&EngineCommand::Play), "Play");
}

#[test]
fn pause_round_trip() {
    assert_eq!(round_trip_type(&EngineCommand::Pause), "Pause");
}

#[test]
fn stop_round_trip() {
    assert_eq!(round_trip_type(&EngineCommand::Stop), "Stop");
}

#[test]
fn seek_absolute_round_trip() {
    let cmd = EngineCommand::SeekAbsolute { frame: 192000 };
    let rt = round_trip(&cmd);
    assert!(matches!(rt, EngineCommand::SeekAbsolute { frame: 192000 }));
}

#[test]
fn seek_relative_negative_round_trip() {
    let cmd = EngineCommand::SeekRelative {
        delta_frames: -48000,
    };
    let rt = round_trip(&cmd);
    assert!(matches!(
        rt,
        EngineCommand::SeekRelative {
            delta_frames: -48000
        }
    ));
}

// ── Incremental structural upsert ─────────────────────────────────────────────

#[test]
fn upsert_song_tracks_round_trip_type() {
    let cmd = EngineCommand::UpsertSongTracks {
        song_id: "song-1".into(),
        tracks: vec![],
        sources: vec![],
        regions: vec![],
        markers: vec![],
        bpm: 120.0,
        beats_per_bar: 4,
        beat_unit: 4,
        tempo_markers: vec![],
        time_signature_markers: vec![],
    };
    assert_eq!(round_trip_type(&cmd), "UpsertSongTracks");
}

#[test]
fn upsert_song_tracks_json_shape_matches_cpp_parser() {
    // The C++ parser (core/commands.cpp "UpsertSongTracks") reads:
    //   song_id, tracks[].{id,name,gain,...,clips[].{id,source_id,...}}, sources[].{id,file_path}
    let cmd = EngineCommand::UpsertSongTracks {
        song_id: "song-1".into(),
        tracks: vec![TrackUpsert {
            id: "trk-1".into(),
            name: "Bass".into(),
            gain: 0.8,
            pan: -0.2,
            audio_to: "master".into(),
            channel_mode: String::new(),
            mute: false,
            solo: false,
            transpose_behavior: "never_transpose".into(),
            role: String::new(),
            kind: "audio".into(),
            parent_track_id: String::new(),
            eq: None,
            clips: vec![TrackClipUpdate {
                id: "clip-1".into(),
                source_id: "bass.mp3".into(),
                timeline_start_frame: 0,
                source_start_frame: 0,
                length_frames: 480_000,
                gain: 1.0,
                fade_in_frames: 0,
                fade_out_frames: 0,
                fade_in_curve_x: 0.5,
                fade_in_curve_y: 0.5,
                fade_out_curve_x: 0.5,
                fade_out_curve_y: 0.5,
                semitones: 0,
                prerendered: false,
                owner_region_id: None,
            }],
        }],
        sources: vec![SourceRef {
            id: "bass.mp3".into(),
            file_path: "bass.mp3".into(),
        }],
        regions: vec![],
        markers: vec![],
        bpm: 128.0,
        beats_per_bar: 4,
        beat_unit: 4,
        tempo_markers: vec![],
        time_signature_markers: vec![],
    };
    let json = serde_json::to_string(&cmd).expect("serialize");
    let v: serde_json::Value = serde_json::from_str(&json).expect("parse");
    assert_eq!(v["type"], "UpsertSongTracks");
    assert_eq!(v["song_id"], "song-1");
    assert_eq!(v["tracks"][0]["id"], "trk-1");
    assert_eq!(v["tracks"][0]["kind"], "audio");
    assert_eq!(v["tracks"][0]["clips"][0]["source_id"], "bass.mp3");
    assert_eq!(v["sources"][0]["id"], "bass.mp3");
    assert_eq!(v["sources"][0]["file_path"], "bass.mp3");
    // And it must deserialize back cleanly.
    let _rt = round_trip(&cmd);
}

// ── Jumps ───────────────────────────────────────────────────────────────────

#[test]
fn jump_to_marker_round_trip() {
    let cmd = EngineCommand::JumpToMarker {
        marker_id: "m1".into(),
    };
    let rt = round_trip(&cmd);
    assert!(matches!(rt, EngineCommand::JumpToMarker { marker_id } if marker_id == "m1"));
}

#[test]
fn jump_to_next_song_round_trip() {
    assert_eq!(
        round_trip_type(&EngineCommand::JumpToNextSong),
        "JumpToNextSong"
    );
}

#[test]
fn schedule_jump_immediate_round_trip() {
    let cmd = EngineCommand::ScheduleJump {
        jump_id: "j1".into(),
        target: JumpTarget {
            kind: JumpTargetKind::Marker,
            id: Some("m1".into()),
            frame: None,
        },
        trigger: JumpTrigger::Immediate,
        trigger_frame: None,
        suppress_seek_fade: false,
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"jump_id\":\"j1\""));
    assert!(json.contains("\"Immediate\""));
    assert!(!json.contains("trigger_frame"));
}

#[test]
fn schedule_jump_at_frame_round_trip() {
    let cmd = EngineCommand::ScheduleJump {
        jump_id: "j-at-frame".into(),
        target: JumpTarget {
            kind: JumpTargetKind::Region,
            id: Some("r1".into()),
            frame: None,
        },
        trigger: JumpTrigger::AtFrame,
        trigger_frame: Some(288000),
        suppress_seek_fade: true,
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"trigger_frame\":288000"));
    assert!(json.contains("\"suppress_seek_fade\":true"));
    let rt: EngineCommand = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        rt,
        EngineCommand::ScheduleJump {
            trigger: JumpTrigger::AtFrame,
            trigger_frame: Some(288000),
            suppress_seek_fade: true,
            ..
        }
    ));
}

#[test]
fn cancel_scheduled_jump_round_trip() {
    let cmd = EngineCommand::CancelScheduledJump {
        jump_id: "j42".into(),
    };
    let rt = round_trip(&cmd);
    assert!(matches!(rt, EngineCommand::CancelScheduledJump { jump_id } if jump_id == "j42"));
}

#[test]
fn cancel_all_jumps_round_trip() {
    assert_eq!(
        round_trip_type(&EngineCommand::CancelAllScheduledJumps),
        "CancelAllScheduledJumps"
    );
}

#[test]
fn replace_jump_round_trip() {
    let cmd = EngineCommand::ReplaceScheduledJump {
        jump_id: "j1".into(),
        new_target: JumpTarget {
            kind: JumpTargetKind::Song,
            id: Some("song2".into()),
            frame: None,
        },
        new_trigger: JumpTrigger::AtSongEnd,
    };
    let json = serde_json::to_string(&cmd).unwrap();
    let rt: EngineCommand = serde_json::from_str(&json).unwrap();
    assert!(matches!(rt, EngineCommand::ReplaceScheduledJump { .. }));
}

#[test]
fn set_song_markers_round_trip() {
    let cmd = EngineCommand::SetSongMarkers {
        song_id: "song1".into(),
        markers: vec![MarkerUpdate { owner_region_id: None,
            id: "section_a".into(),
            name: "Verse".into(),
            frame: 2025472,
            kind: "verse".into(),
            variant: 0,
            category_override: None,
            custom_cue: None,
        }],
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"type\":\"SetSongMarkers\""));
    let rt: EngineCommand = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        rt,
        EngineCommand::SetSongMarkers { song_id, markers }
            if song_id == "song1"
                && markers.len() == 1
                && markers[0].id == "section_a"
                && markers[0].frame == 2025472
    ));
}

// ── Track / mix ─────────────────────────────────────────────────────────────

#[test]
fn set_song_clips_round_trip() {
    let cmd = EngineCommand::SetSongClips {
        song_id: "song1".into(),
        clips: vec![ClipUpdate {
            id: "clip_a".into(),
            track_id: "track_a".into(),
            source_id: "D:/audio/song.wav".into(),
            timeline_start_frame: 1024,
            source_start_frame: 256,
            length_frames: 48000,
            gain: 0.75,
            fade_in_frames: 128,
            fade_out_frames: 256,
            fade_in_curve_x: 0.5,
            fade_in_curve_y: 0.5,
            fade_out_curve_x: 0.5,
            fade_out_curve_y: 0.5,
            semitones: 0,
            prerendered: false,
            owner_region_id: None,
        }],
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"type\":\"SetSongClips\""));
    let rt: EngineCommand = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        rt,
        EngineCommand::SetSongClips { song_id, clips }
            if song_id == "song1"
                && clips.len() == 1
                && clips[0].id == "clip_a"
                && clips[0].timeline_start_frame == 1024
                && clips[0].length_frames == 48000
    ));
}

#[test]
fn set_song_timing_round_trip() {
    let cmd = EngineCommand::SetSongTiming {
        song_id: "song1".into(),
        bpm: 132.5,
        beats_per_bar: 7,
        beat_unit: 8,
        tempo_markers: vec![TempoMarkerUpdate {
            id: "tempo_a".into(),
            frame: 96000,
            bpm: 99.0,
            ramp: false,
        }],
        time_signature_markers: vec![TimeSignatureMarkerUpdate {
            id: "sig_a".into(),
            frame: 144000,
            beats_per_bar: 3,
            beat_unit: 4,
        }],
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"type\":\"SetSongTiming\""));
    let rt: EngineCommand = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        rt,
        EngineCommand::SetSongTiming {
            song_id,
            bpm,
            beats_per_bar: 7,
            beat_unit: 8,
            tempo_markers,
            time_signature_markers,
        } if song_id == "song1"
            && (bpm - 132.5).abs() < 1e-9
            && tempo_markers.len() == 1
            && tempo_markers[0].id == "tempo_a"
            && (tempo_markers[0].bpm - 99.0).abs() < 1e-9
            && time_signature_markers.len() == 1
            && time_signature_markers[0].beats_per_bar == 3
    ));
}

#[test]
fn set_song_timeline_window_round_trip() {
    let cmd = EngineCommand::SetSongTimelineWindow {
        song_id: "song1".into(),
        clips: vec![ClipUpdate {
            id: "clip_a".into(),
            track_id: "track_a".into(),
            source_id: "D:/audio/song.wav".into(),
            timeline_start_frame: 1024,
            source_start_frame: 256,
            length_frames: 48000,
            gain: 0.75,
            fade_in_frames: 128,
            fade_out_frames: 256,
            fade_in_curve_x: 0.5,
            fade_in_curve_y: 0.5,
            fade_out_curve_x: 0.5,
            fade_out_curve_y: 0.5,
            semitones: 0,
            prerendered: false,
            owner_region_id: None,
        }],
        regions: vec![RegionUpdate {
            id: "region_a".into(),
            name: "Verse".into(),
            start_frame: 1024,
            end_frame: 49024,
            transpose_semitones: -2,
            warp_enabled: true,
            warp_source_bpm: 100.0,
            warp_segments: Vec::new(),
            pitch_changes: Vec::new(),
            master_gain: 1.0,
            fade_in_frames: 0,
            fade_out_frames: 0,
            voice_guide_count_style: -1,
            flows_into_next: false,
            crossfade_in_frames: 0,
            crossfade_curve: 0,
            crossfade_crossing: 0.5,
        }],
        markers: vec![MarkerUpdate { owner_region_id: None,
            id: "section_a".into(),
            name: "Verse".into(),
            frame: 1024,
            kind: "verse".into(),
            variant: 0,
            category_override: None,
            custom_cue: None,
        }],
        bpm: 111.0,
        beats_per_bar: 4,
        beat_unit: 4,
        tempo_markers: vec![TempoMarkerUpdate {
            id: "tempo_a".into(),
            frame: 1024,
            bpm: 111.0,
            ramp: false,
        }],
        time_signature_markers: vec![TimeSignatureMarkerUpdate {
            id: "sig_a".into(),
            frame: 2048,
            beats_per_bar: 6,
            beat_unit: 8,
        }],
        live: false,
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"type\":\"SetSongTimelineWindow\""));
    let rt: EngineCommand = serde_json::from_str(&json).unwrap();
    assert!(matches!(
        rt,
        EngineCommand::SetSongTimelineWindow {
            song_id,
            clips,
            regions,
            markers,
            bpm,
            beats_per_bar: 4,
            beat_unit: 4,
            tempo_markers,
            time_signature_markers,
            live: false,
        } if song_id == "song1"
            && clips.len() == 1
            && clips[0].length_frames == 48000
            && regions.len() == 1
            && regions[0].warp_enabled
            && (regions[0].warp_source_bpm - 100.0).abs() < 1e-9
            && markers.len() == 1
            && (bpm - 111.0).abs() < 1e-9
            && tempo_markers.len() == 1
            && time_signature_markers.len() == 1
            && time_signature_markers[0].beats_per_bar == 6
    ));
}

#[test]
fn set_track_gain_round_trip() {
    let cmd = EngineCommand::SetTrackGain {
        track_id: "t1".into(),
        gain: 0.75,
    };
    let rt = round_trip(&cmd);
    assert!(matches!(rt, EngineCommand::SetTrackGain { gain, .. } if (gain - 0.75).abs() < 1e-6));
}

#[test]
fn set_track_pan_round_trip() {
    let cmd = EngineCommand::SetTrackPan {
        track_id: "t1".into(),
        pan: -0.5,
    };
    let rt = round_trip(&cmd);
    assert!(matches!(rt, EngineCommand::SetTrackPan { pan, .. } if (pan + 0.5).abs() < 1e-6));
}

#[test]
fn set_track_mute_true_round_trip() {
    let cmd = EngineCommand::SetTrackMute {
        track_id: "t1".into(),
        mute: true,
    };
    let rt = round_trip(&cmd);
    assert!(matches!(rt, EngineCommand::SetTrackMute { mute: true, .. }));
}

#[test]
fn set_track_audio_route_round_trip() {
    let cmd = EngineCommand::SetTrackAudioRoute {
        track_id: "t1".into(),
        audio_to: "ext:2-3".into(),
    };
    let rt = round_trip(&cmd);
    assert!(
        matches!(rt, EngineCommand::SetTrackAudioRoute { audio_to, .. } if audio_to == "ext:2-3")
    );
}

#[test]
fn set_track_transpose_enabled_false_round_trip() {
    let cmd = EngineCommand::SetTrackTransposeEnabled {
        track_id: "t1".into(),
        enabled: false,
    };
    let rt = round_trip(&cmd);
    assert!(matches!(
        rt,
        EngineCommand::SetTrackTransposeEnabled { enabled: false, .. }
    ));
}

#[test]
fn start_master_fade_round_trip() {
    let cmd = EngineCommand::StartMasterFade {
        target_gain: 0.0,
        duration_seconds: 0.35,
        from_gain: None,
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"StartMasterFade\""));
    // Left out when unset: an older engine reads the same JSON as before.
    assert!(!json.contains("from_gain"));
    let rt = round_trip(&cmd);
    assert!(matches!(
        rt,
        EngineCommand::StartMasterFade {
            target_gain,
            duration_seconds,
            from_gain: None,
        } if (target_gain - 0.0).abs() < 1e-6 && (duration_seconds - 0.35).abs() < 1e-9
    ));
}

#[test]
fn start_master_fade_from_gain_round_trip() {
    let cmd = EngineCommand::StartMasterFade {
        target_gain: 1.0,
        duration_seconds: 2.0,
        from_gain: Some(0.0),
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("\"from_gain\":0.0"));
    assert!(matches!(
        round_trip(&cmd),
        EngineCommand::StartMasterFade { from_gain: Some(gain), .. } if gain.abs() < 1e-6
    ));
}

#[test]
fn set_metronome_config_round_trip() {
    let cmd = EngineCommand::SetMetronomeConfig {
        enabled: true,
        volume: 0.5,
        route: "monitor".into(),
        accent_enabled: true,
        accent_preset: 2,
        beat_preset: 1,
        accent_pitch: 3.0,
        beat_pitch: -2.0,
        subdivision: 2,
        subdivision_preset: 3,
        subdivision_pitch: 1.0,
        subdivision_gain: 0.4,
        compound_accents: true,
    };
    let rt = round_trip(&cmd);
    assert!(matches!(rt, EngineCommand::SetMetronomeConfig {
            enabled: true, volume, route, accent_preset: 2, beat_preset: 1, subdivision: 2,
            compound_accents: true, ..
        } if (volume - 0.5).abs() < 1e-6 && route == "monitor"));
}

// ── Pitch ───────────────────────────────────────────────────────────────────

#[test]
fn set_song_transpose_round_trip() {
    let cmd = EngineCommand::SetSongTranspose {
        song_id: "s1".into(),
        semitones: -3,
    };
    let rt = round_trip(&cmd);
    assert!(matches!(
        rt,
        EngineCommand::SetSongTranspose { semitones: -3, .. }
    ));
}

#[test]
fn set_region_transpose_max_round_trip() {
    let cmd = EngineCommand::SetRegionTranspose {
        region_id: "r1".into(),
        semitones: 12,
    };
    let rt = round_trip(&cmd);
    assert!(matches!(
        rt,
        EngineCommand::SetRegionTranspose { semitones: 12, .. }
    ));
}

// ── Device ──────────────────────────────────────────────────────────────────

#[test]
fn set_output_device_round_trip() {
    let cmd = EngineCommand::SetOutputDevice {
        device_id: "Speakers (Realtek)".into(),
        active_channels: vec![0, 1, 2, 3],
    };
    let rt = round_trip(&cmd);
    assert!(matches!(
        rt,
        EngineCommand::SetOutputDevice { ref device_id, ref active_channels }
            if device_id.contains("Realtek") && active_channels == &vec![0, 1, 2, 3]
    ));
}

#[test]
fn set_output_suspended_speaks_the_engines_json() {
    // The C++ parser reads {"type":"SetOutputSuspended","suspended":<bool>};
    // a renamed field would make every suspend request fail on the phone.
    let json = serde_json::to_value(EngineCommand::SetOutputSuspended { suspended: true })
        .expect("serialize");
    assert_eq!(json["type"], "SetOutputSuspended");
    assert_eq!(json["suspended"], true);
}

#[test]
fn reopen_output_device_speaks_the_engines_json() {
    let json = serde_json::to_value(EngineCommand::ReopenOutputDevice).expect("serialize");
    assert_eq!(json["type"], "ReopenOutputDevice");
}

#[test]
fn release_output_device_speaks_the_engines_json() {
    let json = serde_json::to_value(EngineCommand::ReleaseOutputDevice).expect("serialize");
    assert_eq!(json["type"], "ReleaseOutputDevice");
}

#[test]
fn set_pause_at_song_end_speaks_the_engines_json() {
    // The C++ parser reads {"type":"SetPauseAtSongEnd","enabled":<bool>}.
    let json = serde_json::to_value(EngineCommand::SetPauseAtSongEnd { enabled: true })
        .expect("serialize");
    assert_eq!(json["type"], "SetPauseAtSongEnd");
    assert_eq!(json["enabled"], true);
}

#[test]
fn song_gap_vamp_commands_speak_the_engines_json() {
    // The C++ parser reads {"type":"SetSongGapVamp","enabled":<bool>} and
    // {"type":"EndSongGapVamp"}.
    let json = serde_json::to_value(EngineCommand::SetSongGapVamp { enabled: true })
        .expect("serialize");
    assert_eq!(json["type"], "SetSongGapVamp");
    assert_eq!(json["enabled"], true);

    let json = serde_json::to_value(EngineCommand::EndSongGapVamp).expect("serialize");
    assert_eq!(json["type"], "EndSongGapVamp");
}

#[test]
fn set_bus_outputs_speaks_the_engines_json() {
    // The C++ parser reads {"type":"SetBusOutputs","master":..,"monitor":..}.
    let json = serde_json::to_value(EngineCommand::SetBusOutputs {
        master: "ext:4-5".into(),
        monitor: "auto".into(),
    })
    .expect("serialize");
    assert_eq!(json["type"], "SetBusOutputs");
    assert_eq!(json["master"], "ext:4-5");
    assert_eq!(json["monitor"], "auto");
}

#[test]
fn set_track_meter_mode_speaks_the_engines_json() {
    // The C++ parser reads {"type":"SetTrackMeterMode","mode":"postFader"|
    // "postPan"|"preFader"}: camelCase strings, not the Rust variant names.
    for (mode, wire) in [
        (TrackMeterMode::PostFader, "postFader"),
        (TrackMeterMode::PostPan, "postPan"),
        (TrackMeterMode::PreFader, "preFader"),
    ] {
        let json =
            serde_json::to_value(EngineCommand::SetTrackMeterMode { mode }).expect("serialize");
        assert_eq!(json["type"], "SetTrackMeterMode");
        assert_eq!(json["mode"], wire);
        assert!(matches!(
            round_trip(&EngineCommand::SetTrackMeterMode { mode }),
            EngineCommand::SetTrackMeterMode { mode: back } if back == mode
        ));
    }
    assert_eq!(TrackMeterMode::default(), TrackMeterMode::PostFader);
}

#[test]
fn set_sample_rate_round_trip() {
    let cmd = EngineCommand::SetSampleRate { sample_rate: 44100 };
    let rt = round_trip(&cmd);
    assert!(matches!(
        rt,
        EngineCommand::SetSampleRate { sample_rate: 44100 }
    ));
}

#[test]
fn set_buffer_size_round_trip() {
    let cmd = EngineCommand::SetBufferSize { buffer_size: 256 };
    let rt = round_trip(&cmd);
    assert!(matches!(
        rt,
        EngineCommand::SetBufferSize { buffer_size: 256 }
    ));
}

// ── Session ─────────────────────────────────────────────────────────────────

#[test]
fn load_session_round_trip() {
    let cmd = EngineCommand::LoadSession {
        project_json: r#"{"id":"s1"}"#.into(),
    };
    let json = serde_json::to_string(&cmd).unwrap();
    assert!(json.contains("LoadSession"));
    assert!(json.contains("project_json"));
}

// ── JSON schema contract ─────────────────────────────────────────────────────
// Verify the "type" field is always present (C++ parser requirement).

#[test]
fn all_commands_have_type_field() {
    let commands: &[EngineCommand] = &[
        EngineCommand::Play,
        EngineCommand::Pause,
        EngineCommand::Stop,
        EngineCommand::SeekAbsolute { frame: 0 },
        EngineCommand::SeekRelative { delta_frames: 0 },
        EngineCommand::JumpToNextSong,
        EngineCommand::JumpToPreviousSong,
        EngineCommand::CancelAllScheduledJumps,
        EngineCommand::SetTrackPan {
            track_id: "t1".into(),
            pan: 0.0,
        },
        EngineCommand::SetTrackAudioRoute {
            track_id: "t1".into(),
            audio_to: "master".into(),
        },
        EngineCommand::SetMetronomeEnabled { enabled: true },
        EngineCommand::SetSongTiming {
            song_id: "song1".into(),
            bpm: 120.0,
            beats_per_bar: 4,
            beat_unit: 4,
            tempo_markers: vec![],
            time_signature_markers: vec![],
        },
        EngineCommand::SetSongTimelineWindow {
            song_id: "song1".into(),
            clips: vec![],
            regions: vec![],
            markers: vec![],
            bpm: 120.0,
            beats_per_bar: 4,
            beat_unit: 4,
            tempo_markers: vec![],
            time_signature_markers: vec![],
            live: false,
        },
        EngineCommand::SetSampleRate { sample_rate: 48000 },
        EngineCommand::SetBufferSize { buffer_size: 512 },
    ];
    for cmd in commands {
        let json = serde_json::to_string(cmd).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v.get("type").is_some(), "missing 'type' field in: {json}");
    }
}

// ── Mixer / region / metronome commands (previously uncovered) ───────────────

#[test]
fn set_track_solo_round_trips_fields() {
    let cmd = EngineCommand::SetTrackSolo {
        track_id: "t1".into(),
        solo: true,
    };
    assert_eq!(round_trip_type(&cmd), "SetTrackSolo");
    match round_trip(&cmd) {
        EngineCommand::SetTrackSolo { track_id, solo } => {
            assert_eq!(track_id, "t1");
            assert!(solo);
        }
        other => panic!("expected SetTrackSolo, got {other:?}"),
    }
}

#[test]
fn set_metronome_volume_round_trips() {
    let cmd = EngineCommand::SetMetronomeVolume { volume: 0.42 };
    assert_eq!(round_trip_type(&cmd), "SetMetronomeVolume");
    match round_trip(&cmd) {
        EngineCommand::SetMetronomeVolume { volume } => {
            assert!((volume - 0.42).abs() < 1e-6)
        }
        other => panic!("expected SetMetronomeVolume, got {other:?}"),
    }
}

#[test]
fn set_metronome_output_route_round_trips() {
    let cmd = EngineCommand::SetMetronomeOutputRoute {
        route: "ext:2-3".into(),
    };
    assert_eq!(round_trip_type(&cmd), "SetMetronomeOutputRoute");
    match round_trip(&cmd) {
        EngineCommand::SetMetronomeOutputRoute { route } => {
            assert_eq!(route, "ext:2-3")
        }
        other => panic!("expected SetMetronomeOutputRoute, got {other:?}"),
    }
}

#[test]
fn set_region_warp_round_trips_fields() {
    let cmd = EngineCommand::SetRegionWarp {
        region_id: "r1".into(),
        warp_enabled: true,
        warp_source_bpm: 128.0,
    };
    assert_eq!(round_trip_type(&cmd), "SetRegionWarp");
    match round_trip(&cmd) {
        EngineCommand::SetRegionWarp {
            region_id,
            warp_enabled,
            warp_source_bpm,
        } => {
            assert_eq!(region_id, "r1");
            assert!(warp_enabled);
            assert!((warp_source_bpm - 128.0).abs() < 1e-9);
        }
        other => panic!("expected SetRegionWarp, got {other:?}"),
    }
}

#[test]
fn set_region_master_gain_round_trips_fields() {
    let cmd = EngineCommand::SetRegionMasterGain {
        region_id: "r1".into(),
        master_gain: 0.5,
        ramp_seconds: 1.5,
    };
    assert_eq!(round_trip_type(&cmd), "SetRegionMasterGain");
    match round_trip(&cmd) {
        EngineCommand::SetRegionMasterGain {
            region_id,
            master_gain,
            ramp_seconds,
        } => {
            assert_eq!(ramp_seconds, 1.5);
            assert_eq!(region_id, "r1");
            assert!((master_gain - 0.5).abs() < 1e-6);
        }
        other => panic!("expected SetRegionMasterGain, got {other:?}"),
    }
}

#[test]
fn set_clips_gain_round_trips_fields() {
    let cmd = EngineCommand::SetClipsGain {
        clip_ids: vec!["a".into(), "b".into()],
        gain: 2.0,
    };
    assert_eq!(round_trip_type(&cmd), "SetClipsGain");
    match round_trip(&cmd) {
        EngineCommand::SetClipsGain { clip_ids, gain } => {
            assert_eq!(clip_ids, ["a", "b"]);
            assert_eq!(gain, 2.0);
        }
        other => panic!("expected SetClipsGain, got {other:?}"),
    }
}

#[test]
fn set_song_regions_round_trips_region_updates() {
    let cmd = EngineCommand::SetSongRegions {
        song_id: "song1".into(),
        regions: vec![RegionUpdate {
            id: "r1".into(),
            name: "Intro".into(),
            start_frame: 0,
            end_frame: 96_000,
            transpose_semitones: 3,
            warp_enabled: false,
            warp_source_bpm: 0.0,
            warp_segments: Vec::new(),
            pitch_changes: Vec::new(),
            master_gain: 1.0,
            fade_in_frames: 4_800,
            fade_out_frames: 9_600,
            voice_guide_count_style: 1,
            flows_into_next: false,
            crossfade_in_frames: 0,
            crossfade_curve: 0,
            crossfade_crossing: 0.5,
        }],
    };
    assert_eq!(round_trip_type(&cmd), "SetSongRegions");
    match round_trip(&cmd) {
        EngineCommand::SetSongRegions { song_id, regions } => {
            assert_eq!(song_id, "song1");
            assert_eq!(regions.len(), 1);
            assert_eq!(regions[0].id, "r1");
            assert_eq!(regions[0].transpose_semitones, 3);
            assert_eq!(regions[0].fade_in_frames, 4_800);
            assert_eq!(regions[0].fade_out_frames, 9_600);
            assert_eq!(regions[0].voice_guide_count_style, 1);
        }
        other => panic!("expected SetSongRegions, got {other:?}"),
    }
}

// The C++ parsers read `voice_guide_count_style` with -1 ("follow the global
// setting") as the default; the Rust side must agree, or a region sent without
// the field would force the plain count on every song.
#[test]
fn region_update_voice_guide_count_style_defaults_to_follow_global() {
    let json = r#"{"id":"r1","name":"A","start_frame":0,"end_frame":10,"transpose_semitones":0}"#;
    let region: RegionUpdate = serde_json::from_str(json).expect("deserialize");
    assert_eq!(region.voice_guide_count_style, -1);
}

#[test]
fn set_voice_guide_config_carries_the_count_style() {
    let cmd = EngineCommand::SetVoiceGuideConfig {
        enabled: true,
        volume: 1.0,
        route: "monitor".into(),
        lead_bars: 1,
        count_in_enabled: true,
        count_style: 2,
        jumps_only: true,
    };
    let json = serde_json::to_value(&cmd).expect("serialize");
    assert_eq!(json["count_style"], 2);
    assert_eq!(json["jumps_only"], true);
    match round_trip(&cmd) {
        EngineCommand::SetVoiceGuideConfig { count_style, .. } => assert_eq!(count_style, 2),
        other => panic!("expected SetVoiceGuideConfig, got {other:?}"),
    }
}

#[test]
fn region_update_master_gain_defaults_to_unity_when_absent() {
    // Engine snapshots predating the master fader omit master_gain; it must
    // deserialize to 1.0 so older sessions keep unity gain. (RegionUpdate uses
    // snake_case field names, unlike the camelCase command envelope.)
    let json = r#"{
        "id": "r1", "name": "R", "start_frame": 0, "end_frame": 100,
        "transpose_semitones": 0
    }"#;
    let region: RegionUpdate = serde_json::from_str(json).expect("region update");
    assert_eq!(region.master_gain, 1.0);
    assert!(!region.warp_enabled);
    assert_eq!(region.warp_source_bpm, 0.0);
}

// Plan drum-loops, paso 03: el JSON de los comandos de loops es el que lee
// commands.cpp (snake_case, `type` como etiqueta).
#[test]
fn loop_commands_serialize_as_the_engine_expects() {
    let pattern = LoopEnginePattern {
        steps_per_beat: 4,
        beats_per_bar: 4,
        beat_unit: 4,
        bars: 1,
        free_bpm: 92.0,
        swing: 0.25,
        rows: vec![LoopEngineRow { slot: 3, gain: 0.5, choke_group: 1, variations: vec![vec![2, 0, 3]] }],
    };
    let json = serde_json::to_value(EngineCommand::SetRegionLoops {
        regions: vec![RegionLoopEngine {
            region_id: "r2".into(),
            pattern: pattern.clone(),
            autostart: true,
            initial_rows: vec![LoopEngineRowState { enabled: false, variation: 2 }],
        }],
    })
    .unwrap();
    assert_eq!(json["type"], "SetRegionLoops");
    assert_eq!(json["regions"][0]["region_id"], "r2");
    assert_eq!(json["regions"][0]["pattern"]["steps_per_beat"], 4);
    assert_eq!(json["regions"][0]["pattern"]["rows"][0]["choke_group"], 1);
    assert_eq!(json["regions"][0]["pattern"]["rows"][0]["variations"][0][2], 3);
    assert_eq!(json["regions"][0]["initial_rows"][0]["variation"], 2);

    let row = serde_json::to_value(EngineCommand::SetLoopRow { row: 2, enabled: None, variation: Some(1) }).unwrap();
    assert_eq!(row, serde_json::json!({ "type": "SetLoopRow", "row": 2, "variation": 1 }));
    assert_eq!(round_trip_type(&EngineCommand::SetLoopTransport { playing: true }), "SetLoopTransport");
    assert_eq!(round_trip_type(&EngineCommand::SetLoopAllRows { variation: 3 }), "SetLoopAllRows");
    assert_eq!(round_trip_type(&EngineCommand::SetLoopPattern { pattern }), "SetLoopPattern");
    let config = serde_json::to_value(EngineCommand::SetLoopConfig {
        clock_mode: "free".into(),
        free_bpm: 101.0,
        quantize: "beat".into(),
        route: "ext:3-4".into(),
        gain: 0.8,
        follow_transport: true,
    })
    .unwrap();
    assert_eq!(config["clock_mode"], "free");
    assert_eq!(config["quantize"], "beat");
}

#[test]
fn snapshot_without_loops_block_defaults_to_no_step() {
    let snapshot: crate::LoopSnapshot = serde_json::from_str("{}").unwrap();
    assert_eq!(snapshot.current_step, -1);
    assert!(!snapshot.wants_audio);
}

// ── EQ por pista (plan track-eq) ─────────────────────────────────────────────

fn sample_eq() -> serde_json::Value {
    serde_json::json!({
        "enabled": true,
        "bands": [
            { "enabled": true, "kind": "peak", "frequencyHz": 1000.0, "gainDb": 6.0, "q": 1.0, "slope": 12 },
            { "enabled": true, "kind": "lowCut", "frequencyHz": 40.0, "gainDb": 0.0, "q": 0.71, "slope": 24 }
        ]
    })
}

#[test]
fn set_track_eq_json_shape_matches_cpp_parser() {
    // C++ (core/commands.cpp "SetTrackEq") lee track_id y eq (objeto camelCase).
    let cmd = EngineCommand::SetTrackEq {
        track_id: "trk-1".into(),
        eq: Some(sample_eq()),
        smoothing_ms: None,
    };
    let v = serde_json::to_value(&cmd).unwrap();
    assert_eq!(v["type"], "SetTrackEq");
    assert_eq!(v["track_id"], "trk-1");
    assert_eq!(v["eq"], sample_eq());
    assert!(matches!(round_trip(&cmd), EngineCommand::SetTrackEq { eq: Some(_), .. }));
}

#[test]
fn set_track_eq_without_eq_omits_the_key_and_accepts_null() {
    let cmd = EngineCommand::SetTrackEq { track_id: "t".into(), eq: None, smoothing_ms: None };
    let v = serde_json::to_value(&cmd).unwrap();
    assert!(v.get("eq").is_none(), "quitar el EQ = sin clave (el C++ lo lee igual que null)");
    assert!(v.get("smoothing_ms").is_none(), "sin rampa = sin clave");
    let ramped = EngineCommand::SetTrackEq { track_id: "t".into(), eq: None, smoothing_ms: Some(4000.0) };
    assert_eq!(serde_json::to_value(&ramped).unwrap()["smoothing_ms"], 4000.0);
    let from_null: EngineCommand =
        serde_json::from_str(r#"{"type":"SetTrackEq","track_id":"t","eq":null}"#).unwrap();
    assert!(matches!(from_null, EngineCommand::SetTrackEq { eq: None, .. }));
}

#[test]
fn track_upsert_carries_eq_only_when_present() {
    let base = TrackUpsert {
        id: "a".into(),
        name: String::new(),
        gain: 1.0,
        pan: 0.0,
        audio_to: "master".into(),
        channel_mode: String::new(),
        mute: false,
        solo: false,
        transpose_behavior: String::new(),
        role: String::new(),
        kind: "audio".into(),
        parent_track_id: String::new(),
        eq: None,
        clips: vec![],
    };
    let without = serde_json::to_value(&base).unwrap();
    assert!(without.get("eq").is_none());
    let with = serde_json::to_value(TrackUpsert { eq: Some(sample_eq()), ..base }).unwrap();
    assert_eq!(with["eq"], sample_eq());
}

#[test]
fn region_update_carries_warp_segments_only_when_present() {
    let mut region = RegionUpdate {
        id: "r".into(),
        name: "R".into(),
        start_frame: 0,
        end_frame: 480_000,
        transpose_semitones: 0,
        warp_enabled: true,
        warp_source_bpm: 120.0,
        warp_segments: Vec::new(),
        pitch_changes: Vec::new(),
        master_gain: 1.0,
        fade_in_frames: 0,
        fade_out_frames: 0,
        voice_guide_count_style: -1,
        flows_into_next: false,
        crossfade_in_frames: 0,
            crossfade_curve: 0,
            crossfade_crossing: 0.5,
    };
    // Sin automatización no se escribe: el motor sigue con su ritmo único.
    let json = serde_json::to_value(&region).unwrap();
    assert!(json.get("warp_segments").is_none());

    region.warp_segments.push(WarpSegmentUpdate {
        view_start: 1_440_000.0,
        view_end: 2_880_000.0,
        source_start: 1_440_000.0,
        source_end: 2_160_000.0,
        target_start_bpm: 60.0,
        target_end_bpm: 60.0,
        source_start_bpm: 120.0,
        source_end_bpm: 120.0,
    });
    let json = serde_json::to_value(&region).unwrap();
    let segment = &json["warp_segments"][0];
    assert_eq!(segment["view_start"], 1_440_000.0);
    assert_eq!(segment["target_start_bpm"], 60.0);
    assert_eq!(segment["source_end_bpm"], 120.0);
    let back: RegionUpdate = serde_json::from_value(json).unwrap();
    assert_eq!(back.warp_segments, region.warp_segments);
}

#[test]
fn crossfade_short_command_speaks_the_engines_json() {
    let json = serde_json::to_value(EngineCommand::SetCrossfadeShort { enabled: true })
        .expect("serialize");
    assert_eq!(json["type"], "SetCrossfadeShort");
    assert_eq!(json["enabled"], true);
}

#[test]
fn region_update_without_a_crossfade_shape_serializes_without_its_keys() {
    let update = RegionUpdate {
        id: "r".into(),
        name: "n".into(),
        start_frame: 0,
        end_frame: 10,
        transpose_semitones: 0,
        warp_enabled: false,
        warp_source_bpm: 0.0,
        warp_segments: Vec::new(),
        pitch_changes: Vec::new(),
        master_gain: 1.0,
        fade_in_frames: 0,
        fade_out_frames: 0,
        voice_guide_count_style: -1,
        flows_into_next: false,
        crossfade_in_frames: 0,
        crossfade_curve: 0,
        crossfade_crossing: 0.5,
    };
    let text = serde_json::to_string(&update).unwrap();
    assert!(!text.contains("crossfade_curve") && !text.contains("crossfade_crossing"));
    let shaped = RegionUpdate { crossfade_curve: 2, crossfade_crossing: 0.35, ..update };
    let text = serde_json::to_string(&shaped).unwrap();
    assert!(text.contains("\"crossfade_curve\":2") && text.contains("\"crossfade_crossing\":0.35"));
}
