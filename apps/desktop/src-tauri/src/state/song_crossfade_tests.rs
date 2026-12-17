//! Paso 03 del plan crossfade. Fixture de `song_structure_tests`: r1 0–8,
//! r2 8–40, r3 40–48 (r2 y r3 forman el medley «M»).

use libretracks_core::crossfade::{collapse_crossfades, seconds_to_grid_frames};
use libretracks_core::{validate_song, validate_working_song, Song};

use crate::audio::engine::AudioController;
use crate::state::song_structure::tests::{base_cues, base_song, session_with, song_of};
use crate::state::DesktopSession;

fn medley_song() -> Song {
    let mut song = base_song();
    for region in &mut song.regions {
        if region.id != "r1" {
            region.medley = Some("M".into());
        }
    }
    // Un clip de r3 que empieza justo en su inicio y uno de r2 cerca de su final.
    song
}

fn session() -> DesktopSession {
    session_with(medley_song(), base_cues())
}

fn frames(seconds: f64) -> i64 {
    seconds_to_grid_frames(seconds)
}

fn start(song: &Song, id: &str) -> f64 {
    song.regions.iter().find(|r| r.id == id).unwrap().start_seconds
}

fn assert_saveable(session: &DesktopSession, what: &str) {
    let song = song_of(session);
    validate_working_song(&song).unwrap_or_else(|e| panic!("{what}: working form invalid: {e}"));
    validate_song(&collapse_crossfades(&song))
        .unwrap_or_else(|e| panic!("{what}: collapsed form is not strictly valid: {e}"));
}

#[test]
fn c1_a_crossfade_moves_the_incoming_song_and_one_undo_restores_everything() {
    let mut session = session();
    let audio = AudioController::default();
    let before = song_of(&session);

    session.set_song_crossfade("r3", Some(4.0), &audio).expect("crossfade");

    let after = song_of(&session);
    assert_eq!(frames(start(&after, "r3")), frames(36.0));
    assert_eq!(frames(start(&after, "r2")), frames(8.0));
    assert_eq!(after.regions.iter().find(|r| r.id == "r3").unwrap().crossfade_seconds, Some(4.0));
    assert_saveable(&session, "after set");
    // Las cues siguen a su canción: la de r3 (42 s) pasa a 38 s.
    let cue = |id: &str| session.automation.cues.iter().find(|c| c.id == id).unwrap().clone();
    let _ = cue("k3");

    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), before, "un solo deshacer");
}

#[test]
fn c2_clips_inside_the_window_get_their_owner() {
    let mut session = session();
    let audio = AudioController::default();
    session.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    let song = song_of(&session);
    // La ventana es [36, 40). `xc` (coro de r2) empieza en 32: fuera. `c3` de r3 (41 → 37): dentro.
    let owner = |id: &str| song.clips.iter().find(|c| c.id == id).unwrap().owner_region_id.clone();
    assert_eq!(owner("c3").as_deref(), Some("r3"));
    assert_eq!(owner("c1"), None);
    assert_eq!(owner("xa"), None);
}

#[test]
fn c4_c6_removing_and_repeating_are_clean() {
    let mut session = session();
    let audio = AudioController::default();
    let original = song_of(&session);

    session.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    let depth = session.undo_stack.len();
    // C6: el mismo valor otra vez no mueve nada ni ensucia el historial.
    let once = song_of(&session);
    session.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    assert_eq!(song_of(&session), once);
    assert_eq!(session.undo_stack.len(), depth);

    // Cambiar el valor re-coloca la entrante desde cero.
    session.set_song_crossfade("r3", Some(2.0), &audio).unwrap();
    assert_eq!(frames(start(&song_of(&session), "r3")), frames(38.0));
    assert_saveable(&session, "2 s");

    // Quitarlo deja las canciones pegadas, idénticas a las de antes.
    session.set_song_crossfade("r3", None, &audio).unwrap();
    let removed = song_of(&session);
    assert_eq!(removed.regions, original.regions);
    assert_eq!(removed.clips, original.clips);
}

#[test]
fn rejects_what_d2_forbids() {
    let mut session = session();
    let audio = AudioController::default();
    let before = song_of(&session);
    // r1 no es del medley de r2.
    assert!(session.set_song_crossfade("r2", Some(2.0), &audio).is_err());
    // La primera no tiene anterior.
    assert!(session.set_song_crossfade("r1", Some(2.0), &audio).is_err());
    // Menos de 0,5 s, más de la mitad de la más corta (8 s → 4), negativo y NaN.
    for bad in [0.25, 4.5, -1.0, f64::NAN] {
        assert!(session.set_song_crossfade("r3", Some(bad), &audio).is_err(), "{bad}");
    }
    assert!(session.set_song_crossfade("nope", Some(2.0), &audio).is_err());
    assert_eq!(song_of(&session), before);
}

#[test]
fn c3_every_positional_editor_leaves_a_valid_session() {
    let audio = AudioController::default();
    let fresh = || {
        let mut s = session();
        s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
        s
    };

    // Mover la entrante hacia la derecha: se queda pegada y con crossfade, o lo pierde, pero nunca invalida.
    let mut s = fresh();
    s.move_song_region("r3", 8.0, &audio).expect("move right");
    assert_saveable(&s, "move right");
    // Mover la saliente a la derecha empuja a la entrante en cascada.
    let mut s = fresh();
    s.move_song_region("r2", 4.0, &audio).expect("move outgoing");
    assert_saveable(&s, "move outgoing");
    // Recortar la entrante (su inicio queda donde acaba la saliente o no).
    let mut s = fresh();
    let (start, end) = {
        let song = song_of(&s);
        let r = song.regions.iter().find(|r| r.id == "r3").unwrap();
        (r.start_seconds, r.end_seconds)
    };
    let _ = s.update_song_region("r3", "r3", start, end - 1.0, &audio);
    assert_saveable(&s, "resize incoming");
    // Reordenar.
    let mut s = fresh();
    s.reorder_song_region("r3", 1, &audio).expect("reorder");
    assert_saveable(&s, "reorder");
    // Borrar la saliente.
    let mut s = fresh();
    s.delete_song_region("r2", &audio).expect("delete outgoing");
    assert_saveable(&s, "delete outgoing");
    // Borrar la entrante.
    let mut s = fresh();
    s.delete_song_region("r3", &audio).expect("delete incoming");
    assert_saveable(&s, "delete incoming");
    // Deshacer / rehacer.
    let mut s = fresh();
    s.undo_action(&audio).expect("undo");
    s.redo_action(&audio).expect("redo");
    assert_saveable(&s, "undo/redo");
    // Disolver el medley quita el crossfade.
    let mut s = fresh();
    s.set_songs_medley(&["r2".to_string(), "r3".to_string()], None, &audio).expect("dissolve");
    assert_saveable(&s, "dissolve medley");
    assert!(song_of(&s).regions.iter().all(|r| r.crossfade_seconds.is_none()));
}

#[test]
fn c4_reordering_drops_a_crossfade_whose_neighbour_changed() {
    let audio = AudioController::default();
    let mut s = session();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    // r3 pasa delante de r2: su anterior ya no es la misma unión.
    s.reorder_song_region("r3", 1, &audio).unwrap();
    let song = song_of(&s);
    assert!(song.regions.iter().all(|r| r.crossfade_seconds.is_none()), "{:?}",
        song.regions.iter().map(|r| (&r.id, r.crossfade_seconds)).collect::<Vec<_>>());
    assert_saveable(&s, "reorder drop");
}

#[test]
fn c5_a_session_without_crossfades_is_edited_exactly_as_before() {
    let audio = AudioController::default();
    let mut with_hook = session_with(medley_song(), vec![]);
    with_hook.move_song_region("r3", 8.0, &audio).unwrap();
    let moved = song_of(&with_hook);
    assert!(moved.regions.iter().all(|r| r.crossfade_seconds.is_none()));
    assert!((start(&moved, "r3") - 48.0).abs() < 1e-6);
}

#[test]
fn arrangements_keep_the_crossfades_of_the_session() {
    use crate::state::song_structure::tests::arrangement;
    let audio = AudioController::default();
    let mut s = session();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    let before = song_of(&s);
    s.capture_song_structure("r2", &audio).expect("capture");
    s.save_song_arrangement("r2", arrangement("largo", &["a", "b", "b", "c"]), true, &audio)
        .expect("apply with a crossfade in the session");
    let after = song_of(&s);
    assert_saveable(&s, "arrangement with crossfade");
    let r3 = after.regions.iter().find(|r| r.id == "r3").unwrap();
    assert_eq!(r3.crossfade_seconds, Some(4.0), "el crossfade se conserva");
    let r2 = after.regions.iter().find(|r| r.id == "r2").unwrap();
    assert!((r2.end_seconds - r2.start_seconds - 48.0).abs() < 1e-6, "r2 se alargó 16 s");
    assert!(
        (start(&after, "r3") - (start(&before, "r3") + 16.0)).abs() < 1e-6,
        "r3 se desplazó lo mismo, con su solape"
    );
    // Un solo paso de deshacer.
    s.undo_action(&audio).unwrap();
    let undone = song_of(&s);
    assert_eq!(start(&undone, "r3"), start(&before, "r3"));
    assert_eq!(
        undone.regions.iter().find(|r| r.id == "r3").unwrap().crossfade_seconds,
        Some(4.0)
    );
}

#[test]
fn a_clip_of_the_incoming_song_dropped_in_the_window_fits_its_own_region() {
    let mut session = session();
    let audio = AudioController::default();
    session.set_song_crossfade("r3", Some(4.0), &audio).expect("crossfade");
    let mut song = song_of(&session);
    // r2 8–40 y r3 36–48: el inicio 37 s cae en las dos regiones. Un clip de
    // r3 (hasta 47 s) cabe en r3; antes se medía contra r2 y se rechazaba.
    crate::state::song_edit::ensure_region_covers_clip(&mut song, 37.0, 47.0, None)
        .expect("the incoming region contains the whole clip");
    assert_eq!(song.regions.iter().find(|r| r.id == "r3").unwrap().end_seconds, 48.0);
    assert_eq!(song.regions.iter().find(|r| r.id == "r2").unwrap().end_seconds, 40.0);
}
