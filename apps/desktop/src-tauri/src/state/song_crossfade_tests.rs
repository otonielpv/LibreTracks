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
    // r2 8–40 y r3 36–44: el inicio 37 s cae en las dos regiones. Un clip de
    // r3 (hasta 43 s) cabe en r3; antes se medía contra r2 y se rechazaba.
    crate::state::song_edit::ensure_region_covers_clip(&mut song, 37.0, 43.0, None)
        .expect("the incoming region contains the whole clip");
    assert_eq!(song.regions.iter().find(|r| r.id == "r3").unwrap().end_seconds, 44.0);
    assert_eq!(song.regions.iter().find(|r| r.id == "r2").unwrap().end_seconds, 40.0);
}

// --- Arrastrar canciones con crossfade (el delta llega en la forma de TRABAJO) ---

fn crossfade_of(song: &Song, id: &str) -> Option<f64> {
    song.regions.iter().find(|r| r.id == id).unwrap().crossfade_seconds
}

#[test]
fn dragging_the_incoming_song_past_the_window_lands_where_it_was_dropped() {
    let audio = AudioController::default();
    let mut s = session();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    // Se ve en 36; se suelta en 42 (2 s de hueco tras r2, que acaba en 40).
    s.move_song_region("r3", 6.0, &audio).expect("move");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(42.0));
    assert_eq!(crossfade_of(&song, "r3"), None);
    assert_saveable(&s, "drag past window");
}

#[test]
fn dragging_the_incoming_song_inside_the_window_changes_the_crossfade() {
    let audio = AudioController::default();
    let mut s = session();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    let depth = s.undo_stack.len();
    let before = song_of(&s);
    // 36 → 38: solapa 2 s con r2.
    s.move_song_region("r3", 2.0, &audio).expect("shrink");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(38.0));
    assert_eq!(crossfade_of(&song, "r3"), Some(2.0));
    assert_eq!(s.undo_stack.len(), depth + 1, "un solo deshacer");
    // 38 → 37: solapa 3 s.
    s.move_song_region("r3", -1.0, &audio).expect("grow");
    assert_eq!(crossfade_of(&song_of(&s), "r3"), Some(3.0));
    assert_saveable(&s, "drag inside window");
    s.undo_action(&audio).unwrap();
    s.undo_action(&audio).unwrap();
    assert_eq!(song_of(&s), before);
}

#[test]
fn dragging_a_medley_song_over_the_previous_one_creates_a_crossfade() {
    let audio = AudioController::default();
    let mut s = session();
    // r3 pegada a r2 (40), sin crossfade; se suelta 3 s encima de r2.
    s.move_song_region("r3", -3.0, &audio).expect("overlap");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(37.0));
    assert_eq!(crossfade_of(&song, "r3"), Some(3.0));
    // Más allá del tope (½ · 8 s = 4 s): se queda en el tope.
    s.move_song_region("r3", -5.0, &audio).expect("clamp");
    let song = song_of(&s);
    assert_eq!(crossfade_of(&song, "r3"), Some(4.0));
    assert_eq!(frames(start(&song, "r3")), frames(36.0));
    assert_saveable(&s, "drag over");
}

#[test]
fn dragging_back_to_the_edge_or_under_the_minimum_glues_the_songs() {
    let audio = AudioController::default();
    let mut s = session();
    s.set_song_crossfade("r3", Some(2.0), &audio).unwrap();
    // 38 → 39,8: solaparía 0,2 s, menos del mínimo: quedan pegadas.
    s.move_song_region("r3", 1.8, &audio).expect("tiny");
    let song = song_of(&s);
    assert_eq!(crossfade_of(&song, "r3"), None);
    assert_eq!(frames(start(&song, "r3")), frames(40.0));
    // Y exactamente al borde, igual.
    let mut s = session();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    s.move_song_region("r3", 4.0, &audio).expect("edge");
    let song = song_of(&s);
    assert_eq!(crossfade_of(&song, "r3"), None);
    assert_eq!(frames(start(&song, "r3")), frames(40.0));
}

#[test]
fn dragging_the_outgoing_song_carries_the_incoming_one_with_its_crossfade() {
    let audio = AudioController::default();
    let mut s = session();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    // r2 8 → 10: r3 (36) se va a 38 y conserva el crossfade.
    s.move_song_region("r2", 2.0, &audio).expect("move outgoing");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r2")), frames(10.0));
    assert_eq!(frames(start(&song, "r3")), frames(38.0));
    assert_eq!(crossfade_of(&song, "r3"), Some(4.0));
    assert_saveable(&s, "carry");
}

fn medley_of(song: &Song, id: &str) -> Option<String> {
    song.regions.iter().find(|r| r.id == id).unwrap().medley.clone()
}

#[test]
fn dragging_a_loose_song_over_the_previous_one_makes_a_medley_with_a_crossfade() {
    let audio = AudioController::default();
    // Sin medleys: r1 0–8, r2 8–40, r3 40–48.
    let mut s = session_with(base_song(), base_cues());
    let before = song_of(&s);
    s.move_song_region("r2", -3.0, &audio).expect("join");
    let song = song_of(&s);
    assert_eq!(medley_of(&song, "r1").as_deref(), Some("Medley"));
    assert_eq!(medley_of(&song, "r2").as_deref(), Some("Medley"));
    assert_eq!(medley_of(&song, "r3"), None);
    assert_eq!(crossfade_of(&song, "r2"), Some(3.0));
    assert_eq!(frames(start(&song, "r2")), frames(5.0));
    assert_saveable(&s, "join");
    s.undo_action(&audio).unwrap();
    assert_eq!(song_of(&s), before, "un solo deshacer");
}

#[test]
fn a_loose_song_dropped_over_a_medley_joins_it_and_a_tiny_overlap_only_glues() {
    let audio = AudioController::default();
    // r2+r3 son «M»; r1 suelta. Se suelta r2 encima de r1.
    let mut s = session();
    s.move_song_region("r2", -2.0, &audio).expect("join");
    let song = song_of(&s);
    // r2 ya era de «M»: r1 se une a «M» y r3 sigue en él.
    for id in ["r1", "r2", "r3"] {
        assert_eq!(medley_of(&song, id).as_deref(), Some("M"), "{id}");
    }
    assert_eq!(crossfade_of(&song, "r2"), Some(2.0));
    assert_saveable(&s, "join existing");

    // Montarla menos del mínimo solo la pega, sin medley.
    let mut s = session_with(base_song(), base_cues());
    s.move_song_region("r3", 4.0, &audio).unwrap(); // r3 a 44, hueco de 4 s
    s.move_song_region("r3", -4.2, &audio).expect("glue");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(40.0));
    assert_eq!(medley_of(&song, "r3"), None);
    assert_eq!(crossfade_of(&song, "r3"), None);
}

#[test]
fn splitting_a_medley_at_a_junction_is_one_undo_and_drops_its_crossfade() {
    let audio = AudioController::default();
    let mut s = session();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    let before = song_of(&s);
    s.set_song_junction("r3", "stop", None, &audio).expect("split");
    let song = song_of(&s);
    // r2 y r3 quedan solas: ninguna lleva medley; r3 vuelve a 40.
    assert_eq!(medley_of(&song, "r2"), None);
    assert_eq!(medley_of(&song, "r3"), None);
    assert_eq!(crossfade_of(&song, "r3"), None);
    assert_eq!(frames(start(&song, "r3")), frames(40.0));
    assert_saveable(&s, "split");
    s.undo_action(&audio).unwrap();
    assert_eq!(song_of(&s), before);
    // La primera del medley o una suelta: nada que partir.
    let depth = s.undo_stack.len();
    s.set_song_junction("r2", "stop", None, &audio).unwrap();
    assert_eq!(s.undo_stack.len(), depth);
}

// --- Con hueco entre las dos canciones (lo normal en el Setlist) ---

#[test]
fn dropping_a_loose_song_over_the_previous_one_across_a_gap_glues_and_crossfades() {
    let audio = AudioController::default();
    let mut s = session_with(base_song(), base_cues());
    s.move_song_region("r3", 4.0, &audio).unwrap(); // r3 a 44
    s.move_song_region("r3", -7.0, &audio).expect("drop over");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(37.0));
    assert_eq!(crossfade_of(&song, "r3"), Some(3.0));
    assert_eq!(medley_of(&song, "r2").as_deref(), Some("Medley"));
    assert_eq!(medley_of(&song, "r3").as_deref(), Some("Medley"));
    assert_saveable(&s, "gap join");
}

#[test]
fn dropping_a_medley_song_over_or_at_the_edge_across_a_gap() {
    let audio = AudioController::default();
    let mut s = session();
    s.move_song_region("r3", 4.0, &audio).unwrap(); // r3 a 44, hueco
    s.move_song_region("r3", -7.0, &audio).expect("drop over");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(37.0));
    assert_eq!(crossfade_of(&song, "r3"), Some(3.0));

    let mut s = session();
    s.move_song_region("r3", 4.0, &audio).unwrap();
    s.move_song_region("r3", -4.0, &audio).expect("edge");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(40.0));
    assert_eq!(crossfade_of(&song, "r3"), None);
}

#[test]
fn a_junction_set_from_the_setlist_closes_the_gap_in_one_undo() {
    let audio = AudioController::default();
    let mut s = session_with(base_song(), base_cues());
    s.move_song_region("r3", 4.0, &audio).unwrap(); // r3 a 44
    let before = song_of(&s);
    let depth = s.undo_stack.len();
    s.set_song_junction("r3", "medley", None, &audio).expect("medley");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(40.0));
    assert_eq!(medley_of(&song, "r3").as_deref(), Some("Medley"));
    assert_eq!(s.undo_stack.len(), depth + 1);
    s.set_song_junction("r3", "crossfade", Some(4.0), &audio).expect("crossfade");
    let song = song_of(&s);
    assert_eq!(frames(start(&song, "r3")), frames(36.0));
    assert_eq!(crossfade_of(&song, "r3"), Some(4.0));
    // Fuera de rango se acota; un modo desconocido es un error.
    s.set_song_junction("r3", "crossfade", Some(99.0), &audio).unwrap();
    assert_eq!(crossfade_of(&song_of(&s), "r3"), Some(4.0));
    assert!(s.set_song_junction("r3", "nope", None, &audio).is_err());
    assert_saveable(&s, "junction");
    s.undo_action(&audio).unwrap();
    s.undo_action(&audio).unwrap();
    assert_eq!(song_of(&s), before);
}

// --- Forma del crossfade (plan crossfade-shape, pasos 01 y 04) ---

fn shape_of(song: &Song, id: &str) -> Option<libretracks_core::crossfade_shape::CrossfadeShape> {
    song.regions.iter().find(|r| r.id == id).unwrap().crossfade_shape
}

fn shaped(curve: &str, crossing: f64) -> Option<libretracks_core::crossfade_shape::CrossfadeShape> {
    libretracks_core::crossfade_shape::CrossfadeShape::normalized(
        libretracks_core::crossfade_shape::CrossfadeCurve::from_name(curve).unwrap(),
        crossing,
    )
}

fn with_shape() -> (DesktopSession, AudioController) {
    let mut s = session();
    let audio = AudioController::default();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    s.set_song_crossfade_shape("r3", "linear", 0.35, &audio).unwrap();
    (s, audio)
}

#[test]
fn a_shape_is_one_undo_and_redo_restores_it() {
    let mut s = session();
    let audio = AudioController::default();
    s.set_song_crossfade("r3", Some(4.0), &audio).unwrap();
    let before = song_of(&s);
    let depth = s.undo_stack.len();
    s.set_song_crossfade_shape("r3", "linear", 0.35, &audio).unwrap();
    assert_eq!(shape_of(&song_of(&s), "r3"), shaped("linear", 0.35));
    assert_eq!(s.undo_stack.len(), depth + 1);
    assert_saveable(&s, "shape");
    s.undo_action(&audio).unwrap();
    assert_eq!(song_of(&s), before);
    assert_eq!(shape_of(&song_of(&s), "r3"), None);
    s.redo_action(&audio).unwrap();
    assert_eq!(shape_of(&song_of(&s), "r3"), shaped("linear", 0.35));
}

#[test]
fn the_default_shape_is_none_and_the_same_value_leaves_no_history() {
    let (mut s, audio) = with_shape();
    let depth = s.undo_stack.len();
    s.set_song_crossfade_shape("r3", "linear", 0.35, &audio).unwrap();
    assert_eq!(s.undo_stack.len(), depth, "mismo valor, sin historial");
    s.set_song_crossfade_shape("r3", "equalPower", 0.5, &audio).unwrap();
    assert_eq!(shape_of(&song_of(&s), "r3"), None);
    assert_eq!(s.undo_stack.len(), depth + 1);
    // Y poner la de por defecto otra vez no deja nada.
    s.set_song_crossfade_shape("r3", "equalPower", 0.5, &audio).unwrap();
    assert_eq!(s.undo_stack.len(), depth + 1);
}

#[test]
fn shape_errors_are_strict_and_a_wild_crossing_is_clamped() {
    let (mut s, audio) = with_shape();
    assert!(s.set_song_crossfade_shape("nope", "linear", 0.5, &audio).is_err());
    assert!(s.set_song_crossfade_shape("r2", "linear", 0.5, &audio).is_err(), "sin crossfade");
    assert!(s.set_song_crossfade_shape("r3", "bezier", 0.5, &audio).is_err());
    assert!(s.set_song_crossfade_shape("r3", "linear", f64::NAN, &audio).is_err());
    s.set_song_crossfade_shape("r3", "sCurve", 0.9, &audio).unwrap();
    assert_eq!(shape_of(&song_of(&s), "r3"), shaped("sCurve", 0.75));
    assert_saveable(&s, "clamped");
}

#[test]
fn seconds_edits_keep_the_shape_and_removing_the_crossfade_drops_it() {
    let (mut s, audio) = with_shape();
    let keep = shaped("linear", 0.35);
    s.set_song_crossfade("r3", Some(3.0), &audio).unwrap();
    assert_eq!(shape_of(&song_of(&s), "r3"), keep);
    s.set_song_junction("r3", "crossfade", Some(2.0), &audio).unwrap();
    assert_eq!(shape_of(&song_of(&s), "r3"), keep);
    s.move_song_region("r3", -1.0, &audio).unwrap(); // arrastrar la entrante dentro de la ventana
    assert_eq!(crossfade_of(&song_of(&s), "r3").is_some(), true);
    assert_eq!(shape_of(&song_of(&s), "r3"), keep);
    s.set_song_crossfade("r3", None, &audio).unwrap();
    assert_eq!(shape_of(&song_of(&s), "r3"), None);

    let (mut s, audio) = with_shape();
    s.set_song_junction("r3", "stop", None, &audio).unwrap();
    assert_eq!(shape_of(&song_of(&s), "r3"), None);
    let (mut s, audio) = with_shape();
    s.set_song_junction("r3", "medley", None, &audio).unwrap();
    assert_eq!(crossfade_of(&song_of(&s), "r3"), None);
    assert_eq!(shape_of(&song_of(&s), "r3"), None);
}

#[test]
fn renaming_the_incoming_song_keeps_its_shape() {
    let (mut s, audio) = with_shape();
    let keep = shaped("linear", 0.35);
    // El comando trabaja en la forma de fichero: r3 empieza en 40 s (en la de trabajo, en 36).
    s.update_song_region("r3", "Otro nombre", 40.0, 48.0, &audio)
        .unwrap();
    assert_eq!(crossfade_of(&song_of(&s), "r3"), Some(4.0), "el crossfade sigue");
    assert_eq!(shape_of(&song_of(&s), "r3"), keep);
}
