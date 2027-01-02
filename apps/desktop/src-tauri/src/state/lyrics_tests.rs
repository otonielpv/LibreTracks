//! Plan lyrics-sync: el vínculo de letra de una canción en la sesión.

use libretracks_core::{
    LyricsLink, LyricsSoftware, Marker, MarkerKind, RegionLyrics, Song, SongMaster, SongRegion,
};
use libretracks_project::{create_song_folder, save_song, SONG_FILE_NAME};
use tempfile::tempdir;

use crate::audio::engine::AudioController;

use super::DesktopSession;

fn session() -> DesktopSession {
    let song = Song {
        id: "lyrics".into(),
        title: "Charts".into(),
        artist: None,
        key: None,
        bpm: 120.0,
        time_signature: "4/4".into(),
        duration_seconds: 20.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![SongRegion { crossfade_seconds: None, crossfade_shape: None,
            drum_loop: None,
            lyrics: Some(RegionLyrics {
                links: vec![LyricsLink {
                    software: LyricsSoftware::FreeShow,
                    presentation_id: Some("show-1".into()),
                    presentation_name: "Song".into(),
                    overrides: vec![],
                    slides: vec![],
                    start: None,
                }],
                ..RegionLyrics::default()
            }),
            key_changes: Vec::new(),
            id: "r1".into(),
            name: "Song".into(),
            start_seconds: 0.0,
            end_seconds: 20.0,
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
        tracks: vec![],
        clips: vec![],
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![Marker { owner_region_id: None,
            id: "chorus".into(),
            name: "Chorus".into(),
            start_seconds: 4.0,
            digit: None,
            kind: MarkerKind::Chorus,
            variant: None,
            color: None,
            category_override: None,
            cue_name: None,
        }],
    };
    let root = tempdir().expect("temp dir").keep();
    let song_dir = create_song_folder(&root, "lyrics").expect("song dir");
    save_song(&song_dir, &song).expect("save song");
    let mut session = DesktopSession::default();
    session.song_file_path = Some(song_dir.join(SONG_FILE_NAME));
    session.song_dir = Some(song_dir);
    session.engine.load_song(song).expect("load song");
    session
}

#[test]
fn splitting_a_song_copies_its_lyrics_link_to_both_halves() {
    let mut session = session();
    let audio = AudioController::default();
    session.split_song_region("r1", 10.0, &audio).expect("split");
    let song = session.engine.song().expect("song");
    assert_eq!(song.regions.len(), 2);
    for region in &song.regions {
        let lyrics = region.lyrics.as_ref().expect("lyrics copied");
        assert_eq!(lyrics.links[0].presentation_name, "Song");
    }
}

fn link_named(name: &str) -> LyricsLink {
    LyricsLink {
        software: LyricsSoftware::Holyrics,
        presentation_id: Some("812".into()),
        presentation_name: name.into(),
        overrides: vec![],
        slides: vec![],
        start: None,
    }
}

#[test]
fn linking_a_song_is_one_undo_step() {
    let mut session = session();
    let audio = AudioController::default();
    let lyrics = RegionLyrics {
        links: vec![link_named("Way Maker")],
        ..RegionLyrics::default()
    };
    session
        .set_region_lyrics("r1", Some(lyrics.clone()), &audio)
        .expect("set");
    assert_eq!(session.engine.song().unwrap().regions[0].lyrics, Some(lyrics));
    session.undo_action(&audio).expect("undo");
    let restored = session.engine.song().unwrap().regions[0].lyrics.clone();
    assert_eq!(restored.unwrap().links[0].software, LyricsSoftware::FreeShow);
}

#[test]
fn a_link_found_by_name_is_stored_without_an_undo_step_and_keeps_the_rest() {
    let mut session = session();
    let audio = AudioController::default();
    session
        .store_lyrics_link_silently("r1", link_named("Way Maker"), &audio)
        .expect("store");
    let lyrics = session.engine.song().unwrap().regions[0]
        .lyrics
        .clone()
        .expect("lyrics");
    // The FreeShow link stays; the Holyrics one is added.
    assert_eq!(lyrics.links.len(), 2);
    assert!(session.undo_action(&audio).is_err() || {
        let after = session.engine.song().unwrap().regions[0].lyrics.clone().unwrap();
        after.links.len() == 2
    });
}

#[test]
fn edits_reach_the_lyrics_worker_only_while_lyrics_are_on() {
    let mut session = session();
    let audio = AudioController::default();
    let (sender, mut inbox) = tokio::sync::mpsc::unbounded_channel();
    session
        .set_region_lyrics("r1", None, &audio)
        .expect("edit while off");
    assert!(inbox.try_recv().is_err(), "no worker yet");
    session.lyrics.sender = Some(sender);
    session
        .set_region_lyrics("r1", Some(RegionLyrics::default()), &audio)
        .expect("edit while on");
    assert!(matches!(
        inbox.try_recv(),
        Ok(libretracks_lyrics::worker::WorkerInput::Song(_))
    ));
}

/// From a user's video: paused, Play on the remote, and the projected lyrics
/// stayed on the first slide. Only the desktop's Play command woke the thread
/// that sends the slide changes; `session.play` is what every other way in
/// (remote, MIDI controller, link, redundancy) calls.
#[test]
fn play_from_outside_the_desktop_wakes_the_parked_lyrics_thread() {
    use libretracks_core::lyrics_schedule::LyricsEvent;
    use libretracks_lyrics::worker::WorkerInput;
    use std::time::{Duration, Instant};

    let state = super::DesktopState::default();
    let (sender, mut inbox) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut guard = state.session.lock().unwrap();
        let loaded = session();
        guard.song_dir = loaded.song_dir.clone();
        guard.song_file_path = loaded.song_file_path.clone();
        guard
            .engine
            .load_song(loaded.engine.song().unwrap().clone())
            .expect("load song");
        // The chorus is at 4 s with a one-beat lead (0.5 s): due at 3.5 s.
        guard.engine.seek(3.2).expect("seek");
        guard.lyrics.sender = Some(sender);
    }
    state.start_midi_runtime();
    // Nothing plays: let the thread park.
    std::thread::sleep(Duration::from_millis(100));

    state.session.lock().unwrap().play(&state.audio).expect("play");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut section = false;
    while !section && Instant::now() < deadline {
        match inbox.try_recv() {
            Ok(WorkerInput::Event(LyricsEvent::Section { marker_id, .. })) => {
                section = marker_id == "chorus";
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    assert!(section, "the chorus was never sent: the thread stayed parked");
}

/// Lyrics turned on (or their settings saved) in the middle of a section: the
/// worker starts from nothing and drops the slide changes of a section it
/// never showed, so nothing moved until the next one.
#[test]
fn turning_lyrics_on_mid_section_lands_on_the_current_slide() {
    use libretracks_core::lyrics_schedule::LyricsEvent;
    use libretracks_lyrics::worker::WorkerInput;

    let mut session = session();
    let audio = AudioController::default();
    // The chorus runs from 4 s to 20 s; with 4 slides, 13 s is not the first.
    session.engine.seek(13.0).expect("seek");
    session.play(&audio).expect("play");
    let (sender, mut inbox) = tokio::sync::mpsc::unbounded_channel();
    session.lyrics.sender = Some(sender);
    session.lyrics_configured();
    assert!(matches!(inbox.try_recv(), Ok(WorkerInput::Resolve(region)) if region == "r1"));

    session.advance_lyrics();
    assert!(inbox.try_recv().is_err(), "the slide is not known yet");

    session
        .lyrics
        .slide_counts
        .lock()
        .unwrap()
        .insert("chorus".into(), 4);
    session.advance_lyrics();
    match inbox.try_recv() {
        Ok(WorkerInput::Event(LyricsEvent::Land { marker_id, k_passed, .. })) => {
            assert_eq!(marker_id.as_deref(), Some("chorus"));
            assert!(k_passed > 0, "landed on the first slide, not the current one");
        }
        other => panic!("expected a landing, got {other:?}"),
    }
    session.advance_lyrics();
    assert!(inbox.try_recv().is_err(), "it lands once");
}
