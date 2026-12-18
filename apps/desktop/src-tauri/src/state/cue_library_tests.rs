//! Biblioteca de cues, paso 02: sacar de la sesión abierta los clips MIDI y los
//! cues de automatización como elementos portables, sin ids de la sesión.

use libretracks_core::cue_library::{CueBody, PortableAction};
use libretracks_core::{
    AutomationAction, AutomationCue, MidiClip, MidiEvent, MidiEventKind, Song, SongMaster,
    SongRegion, Track, TrackKind,
};

use super::DesktopSession;

fn track(id: &str, name: &str, kind: TrackKind) -> Track {
    Track {
        eq: None,
        id: id.into(),
        name: name.into(),
        kind,
        parent_track_id: None,
        volume: 1.0,
        pan: 0.0,
        muted: false,
        solo: false,
        transpose_enabled: true,
        audio_to: "master".into(),
        channel_mode: Default::default(),
        color: None,
        auto_created: false,
        midi_port: Some("Puerto 1".into()),
        midi_channel: 4,
        midi_enabled: true,
        collapsed: false,
        height_offset: None,
        match_aliases: Vec::new(),
        guide: None,
        song_region_id: None,
    }
}

fn session() -> DesktopSession {
    let song = Song {
        id: "cue_capture".into(),
        title: "Cues".into(),
        artist: None,
        key: None,
        bpm: 120.0,
        time_signature: "4/4".into(),
        duration_seconds: 30.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: None,
            key_changes: Vec::new(),
            id: "region-1".into(),
            name: "Cues".into(),
            start_seconds: 0.0,
            end_seconds: 30.0,
            transpose_semitones: 0,
            key: None,
            warp_enabled: false,
            warp_source_bpm: None,
            master: SongMaster::default(),
            compact_column_width_rem: None,
            chart: None,
            cover_image: None,
            voice_guide_count_style: None,
            structure: None,
            pitch_changes: Vec::new(),
            medley: None,
        }],
        tracks: vec![
            track("track-luces", "Luces", TrackKind::Midi),
            track("track-bajo", "Bajo", TrackKind::Audio),
        ],
        clips: vec![],
        midi_clips: vec![MidiClip {
            id: "clip-1".into(),
            track_id: "track-luces".into(),
            timeline_start_seconds: 4.0,
            name: "Siguiente".into(),
            events: vec![MidiEvent {
                id: "event-1".into(),
                at_seconds: 0.0,
                channel: None,
                kind: MidiEventKind::ProgramChange { program: 7 },
            }],
            color: None,
            lead: None,
            origin: None,
        }],
        video_clips: vec![],
        section_markers: vec![],
    };
    let mut session = super::tests::session_with_song_dir("cue_capture", song);
    session.automation.cues.push(AutomationCue {
        id: "cue-1".into(),
        name: "Sin bajo".into(),
        at_seconds: 8.0,
        enabled: true,
        max_runs: None,
        actions: vec![AutomationAction::SetTrackMute {
            track_id: "track-bajo".into(),
            muted: true,
        }],
        lead: None,
        origin: None,
    });
    session
}

#[test]
fn capture_returns_the_clip_and_the_cue_without_session_ids() {
    let session = session();
    let items = session
        .capture_cue_items(&["clip-1".to_string()], &["cue-1".to_string()])
        .expect("capture");
    assert_eq!(items.len(), 2);

    let CueBody::Midi { events, .. } = &items[0].body else {
        panic!("first item is the clip");
    };
    assert_eq!(events.len(), 1);
    assert_eq!(items[0].name, "Siguiente");
    let destination = items[0].destination.as_ref().expect("destination");
    assert_eq!(destination.track_name, "Luces");
    assert_eq!(destination.port.as_deref(), Some("Puerto 1"));
    assert_eq!(destination.channel, Some(4));

    let CueBody::Automation { actions, .. } = &items[1].body else {
        panic!("second item is the cue");
    };
    let PortableAction::SetTrackMute { track, muted } = &actions[0] else {
        panic!("mute action");
    };
    assert_eq!(track.name, "Bajo");
    assert_eq!(track.kind, TrackKind::Audio);
    assert!(*muted);

    // Ni un id de la sesión en el JSON, y los ids de la biblioteca son nuevos.
    let json = serde_json::to_string(&items).unwrap();
    for id in ["track-luces", "track-bajo", "clip-1", "cue-1", "event-1", "region-1"] {
        assert!(!json.contains(id), "{id} salió en {json}");
    }
    assert_ne!(items[0].id, items[1].id);
}

#[test]
fn capture_fails_on_an_unknown_id_instead_of_returning_half() {
    let session = session();
    assert!(session
        .capture_cue_items(&["clip-1".to_string(), "nope".to_string()], &[])
        .is_err());
    assert!(session.capture_cue_items(&[], &["nope".to_string()]).is_err());
    assert!(session.capture_cue_items(&[], &[]).expect("empty").is_empty());
}
