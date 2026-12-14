//! Fundido entre canciones de un medley (reserva del plan crossfade).
//! Fixture de `song_structure_tests`: r1 0–8, r2 8–40, r3 40–48.

use crate::audio::engine::AudioController;
use crate::state::song_structure::tests::{base_song, session_with, song_of};

fn medley_session() -> crate::state::DesktopSession {
    let mut song = base_song();
    for region in &mut song.regions {
        if region.id == "r2" || region.id == "r3" {
            region.medley = Some("Fiesta".into());
        }
    }
    session_with(song, vec![])
}

fn fades(session: &crate::state::DesktopSession, id: &str) -> (f64, f64) {
    let song = song_of(session);
    let master = &song.regions.iter().find(|r| r.id == id).unwrap().master;
    (master.fade_in_seconds, master.fade_out_seconds)
}

#[test]
fn sets_both_fades_with_one_undo_and_does_not_move_songs() {
    let mut session = medley_session();
    let audio = AudioController::default();
    let before = song_of(&session);

    session.set_song_transition_fade("r2", "r3", 4.0, &audio).expect("fade");

    assert_eq!(fades(&session, "r2").1, 4.0, "la saliente baja");
    assert_eq!(fades(&session, "r3").0, 4.0, "la entrante sube");
    let after = song_of(&session);
    for (a, b) in before.regions.iter().zip(after.regions.iter()) {
        assert_eq!((a.start_seconds, a.end_seconds), (b.start_seconds, b.end_seconds));
    }

    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), before);
}

#[test]
fn zero_removes_the_fades() {
    let mut session = medley_session();
    let audio = AudioController::default();
    session.set_song_transition_fade("r2", "r3", 4.0, &audio).unwrap();
    session.set_song_transition_fade("r2", "r3", 0.0, &audio).unwrap();
    assert_eq!(fades(&session, "r2").1, 0.0);
    assert_eq!(fades(&session, "r3").0, 0.0);
}

#[test]
fn rejects_songs_outside_the_same_medley() {
    let mut session = medley_session();
    let audio = AudioController::default();
    let before = song_of(&session);
    // r1 no es del medley.
    assert!(session.set_song_transition_fade("r1", "r2", 4.0, &audio).is_err());
    // No consecutivas / orden invertido.
    assert!(session.set_song_transition_fade("r3", "r2", 4.0, &audio).is_err());
    // Duración no válida.
    assert!(session.set_song_transition_fade("r2", "r3", -1.0, &audio).is_err());
    assert!(session.set_song_transition_fade("r2", "r3", f64::NAN, &audio).is_err());
    assert!(session.set_song_transition_fade("r2", "r3", 31.0, &audio).is_err());
    assert!(session.set_song_transition_fade("r2", "nope", 4.0, &audio).is_err());
    assert_eq!(song_of(&session), before);
}

#[test]
fn leaving_no_fades_is_a_no_op_that_adds_no_undo_entry() {
    let mut session = medley_session();
    let audio = AudioController::default();
    let before = song_of(&session);
    session.set_song_transition_fade("r2", "r3", 0.0, &audio).unwrap();
    assert_eq!(song_of(&session), before);
    assert!(session.undo_stack.is_empty());
}
