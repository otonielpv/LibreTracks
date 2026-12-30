//! Añadir audio a una canción empuja las siguientes en vez de rechazarse.

use super::super::cue_follow::tests::{
    assert_close, cue_at, mute_cue, region_start, session_with, three_songs,
};
use super::make_room_for_spans;
use crate::audio::engine::AudioController;
use crate::state::CreateClipWithAutoTrackRequest;
use crate::state::tests::write_silent_test_wav;
use crate::state::DesktopSession;

fn starts(song: &libretracks_core::Song) -> Vec<f64> {
    song.regions.iter().map(|region| region.start_seconds).collect()
}

fn add(session: &mut DesktopSession, seconds: u32, at: &[f64]) -> Result<(), String> {
    let path = session.song_dir.clone().unwrap().join("audio").join("long.wav");
    write_silent_test_wav(&path, seconds);
    let requests: Vec<_> = at
        .iter()
        .map(|&timeline_start_seconds| CreateClipWithAutoTrackRequest {
            file_path: "audio/long.wav".into(),
            timeline_start_seconds,
        })
        .collect();
    session
        .create_clips_with_auto_tracks(&requests, &AudioController::default())
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[test]
fn longer_audio_pushes_the_following_songs_with_their_content_in_one_undo() {
    let audio = AudioController::default();
    let mut session = session_with(three_songs(), vec![mute_cue("q2", 10.0), mute_cue("q1", 2.0)]);

    // 13 s en la primera canción, de 8: la segunda se va al compás libre (14 s).
    add(&mut session, 13, &[0.0]).expect("it must make room");

    assert_close(region_start(&session, "r2"), 14.0, "r2");
    assert_close(region_start(&session, "r3"), 22.0, "r3");
    let song = session.engine.song().unwrap();
    assert_close(song.regions[0].end_seconds, 13.0, "r1 end");
    let clip = |id: &str| song.clips.iter().find(|clip| clip.id == id).unwrap();
    assert_close(clip("c1").timeline_start_seconds, 1.0, "c1");
    assert_close(clip("c2").timeline_start_seconds, 15.0, "c2");
    assert_close(clip("c3").timeline_start_seconds, 23.0, "c3");
    assert_close(cue_at(&session, "q1"), 2.0, "q1");
    assert_close(cue_at(&session, "q2"), 16.0, "q2");

    session.undo_action(&audio).expect("undo");
    assert_close(region_start(&session, "r2"), 8.0, "r2 undone");
    assert_close(region_start(&session, "r3"), 16.0, "r3 undone");
    assert_close(cue_at(&session, "q2"), 10.0, "q2 undone");
    assert_eq!(session.engine.song().unwrap().clips.len(), 3);
}

#[test]
fn audio_that_fits_or_goes_in_the_last_song_moves_nothing() {
    let mut song = three_songs();
    make_room_for_spans(&mut song, &[(0.0, 8.0)]);
    make_room_for_spans(&mut song, &[(16.0, 90.0)]);
    assert_eq!(starts(&song), vec![0.0, 8.0, 16.0]);
}

#[test]
fn the_gap_between_songs_survives_when_it_was_not_on_the_grid() {
    let mut song = three_songs();
    for region in &mut song.regions[1..] {
        region.start_seconds += 0.7;
        region.end_seconds += 0.7;
    }
    make_room_for_spans(&mut song, &[(0.0, 11.0), (0.0, 10.0)]);
    assert_close(song.regions[1].start_seconds, 11.7, "r2");
    assert_close(song.regions[2].start_seconds, 19.7, "r3");
}

#[test]
fn a_drop_in_a_gap_or_across_songs_is_left_to_the_usual_rules() {
    let mut song = three_songs();
    song.regions.remove(1);
    make_room_for_spans(&mut song, &[(9.0, 30.0)]);
    assert_eq!(starts(&song), vec![0.0, 16.0]);

    let mut song = three_songs();
    make_room_for_spans(&mut song, &[(0.0, 30.0), (9.0, 12.0)]);
    assert_eq!(starts(&song), vec![0.0, 8.0, 16.0]);
}

#[test]
fn a_crossfade_with_the_next_song_is_not_torn_apart() {
    let mut song = three_songs();
    song.regions[0].end_seconds = 10.0;
    make_room_for_spans(&mut song, &[(0.0, 30.0)]);
    assert_eq!(starts(&song), vec![0.0, 8.0, 16.0]);
}
