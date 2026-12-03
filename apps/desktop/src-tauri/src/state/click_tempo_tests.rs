//! «Ajustar el clic al tempo de la pista» nunca cambia la velocidad del audio.
//! Fixture de `song_structure_tests`: 120 BPM, r2 de 8 a 40 con su marca t2 en
//! el 8.

use libretracks_core::warp_timeline_seconds_at;

use crate::audio::engine::AudioController;
use crate::state::song_structure::tests::{base_song, close, session_with, song_of};

/// Dónde suena cada segundo grabado: si no cambia, la velocidad tampoco.
fn view_map(song: &libretracks_core::Song) -> Vec<f64> {
    [0.0, 8.0, 12.0, 20.0, 30.0, 40.0, 48.0]
        .iter()
        .map(|&source| warp_timeline_seconds_at(song, source))
        .collect()
}

fn assert_same_speed(before: &libretracks_core::Song, after: &libretracks_core::Song) {
    for (a, b) in view_map(before).iter().zip(view_map(after)) {
        close(*a, b, "la pista suena igual");
    }
}

#[test]
fn in_the_middle_of_a_song_only_the_grid_moves() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    let before = song_of(&session);
    session.set_song_click_tempo_at(20.0, 90.0, &audio).expect("click");
    let after = song_of(&session);
    let marker = after
        .tempo_markers
        .iter()
        .find(|m| (m.start_seconds - 20.0).abs() < 1e-6)
        .expect("marca");
    close(marker.bpm, 90.0, "el clic va a 90 desde ahí");
    assert!(marker.source_bpm.is_none(), "solo describe");
    assert_same_speed(&before, &after);
}

#[test]
fn at_the_start_of_a_warped_song_the_audio_keeps_its_speed() {
    let mut song = base_song();
    let region = song.regions.iter_mut().find(|r| r.id == "r2").unwrap();
    region.warp_enabled = true;
    region.warp_source_bpm = Some(120.0);
    // El tempo de arranque a 150: con warp, la canción suena más rápida.
    song.tempo_markers.iter_mut().find(|m| m.id == "t2").unwrap().bpm = 150.0;
    let mut session = session_with(song, vec![]);
    let audio = AudioController::default();
    let before = song_of(&session);

    session.set_song_click_tempo_at(warp_timeline_seconds_at(&before, 8.0), 100.0, &audio).expect("click");

    let after = song_of(&session);
    let t2 = after.tempo_markers.iter().find(|m| m.id == "t2").unwrap();
    close(t2.bpm, 100.0, "el clic arranca a 100");
    let r2 = after.regions.iter().find(|r| r.id == "r2").unwrap();
    close(r2.warp_source_bpm.unwrap(), 80.0, "el grabado, en la misma proporción");
    assert_same_speed(&before, &after);
}

#[test]
fn on_a_speed_point_the_audio_keeps_its_speed() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    session.insert_song_speed_point(24.0, Some(60.0), &audio).expect("speed point");
    let before = song_of(&session);
    let view = warp_timeline_seconds_at(&before, 24.0);

    session.set_song_click_tempo_at(view, 75.0, &audio).expect("click");

    let after = song_of(&session);
    let point = after
        .tempo_markers
        .iter()
        .find(|m| m.source_bpm.is_some())
        .expect("sigue siendo de velocidad");
    close(point.bpm, 75.0, "el clic va a 75");
    assert_same_speed(&before, &after);
}
