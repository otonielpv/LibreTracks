//! Paso 02 del plan crossfade: formas de fichero y de trabajo.

use super::*;
use crate::medley::{clip_owner, clip_owner_checked, crossfade_window};
use crate::model::Song;
use crate::validation::{validate_song, validate_working_song, DomainError};
use serde_json::json;

fn region(id: &str, start: f64, end: f64, crossfade: Option<f64>) -> serde_json::Value {
    let mut value = json!({
        "id": id, "name": id, "startSeconds": start, "endSeconds": end, "medley": "M",
    });
    if let Some(seconds) = crossfade {
        value["crossfadeSeconds"] = json!(seconds);
    }
    value
}

fn clip(id: &str, start: f64) -> serde_json::Value {
    json!({
        "id": id, "trackId": "t", "filePath": "x.wav", "timelineStartSeconds": start,
        "sourceStartSeconds": 0.0, "durationSeconds": 2.0, "gain": 1.0,
        "fadeInSeconds": null, "fadeOutSeconds": null,
    })
}

fn build(regions: Vec<serde_json::Value>, clips: Vec<serde_json::Value>) -> Song {
    serde_json::from_value(json!({
        "id": "s", "title": "S", "artist": null, "key": null, "bpm": 120.0,
        "timeSignature": "4/4", "durationSeconds": 200.0,
        "tempoMarkers": [{"id": "tm_b", "startSeconds": 40.0, "bpm": 100.0}],
        "timeSignatureMarkers": [{"id": "ts_b", "startSeconds": 40.0, "signature": "3/4"}],
        "regions": regions,
        "tracks": [{"id": "t", "name": "T", "kind": "audio", "parentTrackId": null,
            "volume": 1.0, "pan": 0.0, "muted": false, "solo": false}],
        "clips": clips,
        "sectionMarkers": [
            {"id": "m_a", "name": "A", "startSeconds": 0.0, "digit": null},
            {"id": "m_b", "name": "B", "startSeconds": 40.0, "digit": null},
            {"id": "m_c", "name": "C", "startSeconds": 80.0, "digit": null},
        ],
    }))
    .expect("song json")
}

/// Fichero: A 0–40, B 40–80 (crossfade 4), C 80–120 (crossfade 4).
fn file_song() -> Song {
    build(
        vec![
            region("A", 0.0, 40.0, None),
            region("B", 40.0, 80.0, Some(4.0)),
            region("C", 80.0, 120.0, Some(4.0)),
        ],
        vec![clip("a1", 5.0), clip("a2", 37.0), clip("b1", 41.0), clip("b2", 60.0), clip("c1", 85.0)],
    )
}

fn plain_song() -> Song {
    build(
        vec![region("A", 0.0, 40.0, None), region("B", 40.0, 80.0, None)],
        vec![clip("a1", 5.0), clip("b1", 41.0)],
    )
}

fn frames(seconds: f64) -> i64 {
    seconds_to_grid_frames(seconds)
}

fn start_of(song: &Song, id: &str) -> f64 {
    song.regions.iter().find(|r| r.id == id).unwrap().start_seconds
}

fn clip_start(song: &Song, id: &str) -> f64 {
    song.clips.iter().find(|c| c.id == id).unwrap().timeline_start_seconds
}

#[test]
fn c1_a_session_without_the_new_fields_is_untouched() {
    let song = plain_song();
    let before = serde_json::to_string(&song).unwrap();
    assert!(!before.contains("crossfadeSeconds"));
    assert!(!before.contains("ownerRegionId"));
    let mut expanded = song.clone();
    expand_crossfades(&mut expanded);
    assert_eq!(serde_json::to_string(&expanded).unwrap(), before);
    assert_eq!(serde_json::to_string(&collapse_crossfades(&song)).unwrap(), before);
}

/// La versión vieja: una `SongRegion` sin el campo nuevo.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct OldRegion {
    id: String,
    start_seconds: f64,
    end_seconds: f64,
}

#[test]
fn c2_the_file_form_validates_strictly_and_an_old_reader_ignores_the_field() {
    let song = file_song();
    validate_song(&song).expect("strict validation of the file form");
    let json = serde_json::to_value(&song).unwrap();
    assert_eq!(json["regions"][1]["crossfadeSeconds"], json!(4.0));
    let old: Vec<OldRegion> = serde_json::from_value(json["regions"].clone()).expect("old reader");
    assert_eq!(old.len(), 3);
    // El dueño nunca viaja.
    assert!(!serde_json::to_string(&song).unwrap().contains("ownerRegionId"));
}

#[test]
fn c3_the_working_form_allows_overlap_only_as_d2_says() {
    let mut song = file_song();
    expand_crossfades(&mut song);
    validate_working_song(&song).expect("valid working form");
    // El validador estricto rechaza cualquier solape.
    assert!(matches!(validate_song(&song), Err(DomainError::RegionsOutOfOrder { .. })));

    // Solape sin crossfade.
    let mut bad = song.clone();
    bad.regions[1].crossfade_seconds = None;
    assert!(validate_working_song(&bad).is_err());
    // Valor que no coincide con el solape.
    let mut bad = song.clone();
    bad.regions[1].crossfade_seconds = Some(3.0);
    assert!(matches!(validate_working_song(&bad), Err(DomainError::InvalidCrossfade { .. })));
    // Fuera de medley.
    let mut bad = song.clone();
    bad.regions[1].medley = None;
    assert!(validate_working_song(&bad).is_err());
    // Crossfade sin solape.
    let mut bad = plain_song();
    bad.regions[1].crossfade_seconds = Some(4.0);
    assert!(matches!(validate_working_song(&bad), Err(DomainError::InvalidCrossfade { .. })));
    // Más de la mitad de la más corta.
    let mut short = build(
        vec![region("A", 0.0, 10.0, None), region("B", 4.0, 14.0, Some(6.0))],
        vec![],
    );
    assert!(validate_working_song(&short).is_err(), "6 s > la mitad de 10 s");
    short.regions[1].start_seconds = 6.0;
    short.regions[1].end_seconds = 16.0;
    short.regions[1].crossfade_seconds = Some(4.0);
    validate_working_song(&short).expect("4 s dentro del límite");
    // Menos del mínimo de 0,5 s.
    let tiny = build(
        vec![region("A", 0.0, 40.0, None), region("B", 39.75, 80.0, Some(0.25))],
        vec![],
    );
    assert!(validate_working_song(&tiny).is_err());
    // Dos ventanas que se invaden: B muy corta con las dos uniones.
    let crossing = build(
        vec![
            region("A", 0.0, 40.0, None),
            region("B", 36.0, 44.0, Some(4.0)),
            region("C", 40.0, 80.0, Some(4.0)),
        ],
        vec![],
    );
    assert!(validate_working_song(&crossing).is_err());
}

#[test]
fn c4_expand_moves_the_incoming_song_and_everything_after_by_n_frames() {
    let mut song = file_song();
    expand_crossfades(&mut song);
    // B se adelanta 4 s; C, que iba tras B, 8 s (sus dos uniones).
    assert_eq!(frames(start_of(&song, "A")), frames(0.0));
    assert_eq!(frames(start_of(&song, "B")), frames(36.0));
    assert_eq!(frames(start_of(&song, "C")), frames(72.0));
    assert_eq!(frames(song.regions[1].end_seconds), frames(76.0));
    assert_eq!(frames(clip_start(&song, "a1")), frames(5.0));
    assert_eq!(frames(clip_start(&song, "a2")), frames(37.0));
    assert_eq!(frames(clip_start(&song, "b1")), frames(37.0));
    assert_eq!(frames(clip_start(&song, "b2")), frames(56.0));
    assert_eq!(frames(clip_start(&song, "c1")), frames(77.0));
    // Tempo, compás y secciones de la entrante se mueven con ella.
    assert_eq!(frames(song.tempo_markers[0].start_seconds), frames(36.0));
    assert_eq!(frames(song.time_signature_markers[0].start_seconds), frames(36.0));
    let marker = |id: &str| song.section_markers.iter().find(|m| m.id == id).unwrap().start_seconds;
    assert_eq!((frames(marker("m_a")), frames(marker("m_b")), frames(marker("m_c"))), (0, frames(36.0), frames(72.0)));

    // Dueño de los clips que caen en la ventana [36, 40): a2 (saliente) y b1 (entrante).
    let owner = |id: &str| song.clips.iter().find(|c| c.id == id).unwrap().owner_region_id.clone();
    assert_eq!(owner("a2").as_deref(), Some("A"));
    assert_eq!(owner("b1").as_deref(), Some("B"));
    for id in ["a1", "b2", "c1"] {
        assert_eq!(owner(id), None, "{id} no está en una ventana");
    }
}

fn frames_view(song: &Song) -> String {
    // Todo en fotogramas: lo que importa es la posición, no el decimal.
    let mut s = String::new();
    for r in &song.regions {
        s += &format!("R {} {} {}\n", r.id, frames(r.start_seconds), frames(r.end_seconds));
    }
    for c in &song.clips {
        s += &format!("C {} {}\n", c.id, frames(c.timeline_start_seconds));
    }
    for m in &song.tempo_markers {
        s += &format!("T {} {}\n", m.id, frames(m.start_seconds));
    }
    for m in &song.section_markers {
        s += &format!("S {} {}\n", m.id, frames(m.start_seconds));
    }
    s
}

#[test]
fn c5_collapse_of_expand_is_the_identity_and_saving_twice_is_stable() {
    for seconds in [4.0, 0.1 + 0.2, 3.333] {
        let mut file = file_song();
        file.regions[1].crossfade_seconds = Some(seconds);
        file.regions[2].crossfade_seconds = Some(seconds);
        let mut working = file.clone();
        expand_crossfades(&mut working);
        let back = collapse_crossfades(&working);
        assert_eq!(frames_view(&back), frames_view(&file), "N = {seconds}");
        assert_eq!(serde_json::to_string(&back).unwrap(), serde_json::to_string(&collapse_crossfades(&working)).unwrap());
        // Un segundo ciclo (cargar lo guardado y volver a guardar) no cambia nada.
        let mut again = back.clone();
        expand_crossfades(&mut again);
        assert_eq!(
            serde_json::to_string(&collapse_crossfades(&again)).unwrap(),
            serde_json::to_string(&back).unwrap(),
            "N = {seconds}"
        );
        validate_song(&back).expect("the saved form is strictly valid");
    }
}

#[test]
fn c6_the_owner_decides_which_clips_move_on_collapse() {
    let mut working = file_song();
    expand_crossfades(&mut working);
    // a2 (de A) y b1 (de B) empiezan los dos en 37 s: solo el dueño los distingue.
    assert_eq!(frames(clip_start(&working, "a2")), frames(clip_start(&working, "b1")));
    let back = collapse_crossfades(&working);
    assert_eq!(frames(clip_start(&back, "a2")), frames(37.0), "el de la saliente no se mueve");
    assert_eq!(frames(clip_start(&back, "b1")), frames(41.0), "el de la entrante sí");

    // Sin dueño, ambos se tratarían como de la entrante: la prueba de que hace falta.
    let mut no_owner = working.clone();
    for clip in &mut no_owner.clips {
        clip.owner_region_id = None;
    }
    let wrong = collapse_crossfades(&no_owner);
    assert_eq!(frames(clip_start(&wrong, "a2")), frames(41.0));
}

#[test]
fn c7_clip_owner_resolves_the_four_cases() {
    let mut song = file_song();
    expand_crossfades(&mut song);
    let by_id = |id: &str| song.clips.iter().find(|c| c.id == id).unwrap().clone();
    // 1. Posicional fuera de la ventana.
    assert_eq!(clip_owner(&song, &by_id("a1")).unwrap().id, "A");
    assert_eq!(clip_owner(&song, &by_id("c1")).unwrap().id, "C");
    // 2. Explícito dentro de la ventana (mismo inicio, dueños distintos).
    assert_eq!(clip_owner(&song, &by_id("a2")).unwrap().id, "A");
    assert_eq!(clip_owner(&song, &by_id("b1")).unwrap().id, "B");
    // 3. Id inexistente: posicional (la entrante, dentro de la ventana) y aviso.
    let mut stale = by_id("a2");
    stale.owner_region_id = Some("gone".into());
    let (owner, warned) = clip_owner_checked(&song, &stale);
    assert_eq!(owner.unwrap().id, "B");
    assert!(warned);
    // 4. Sin dueño dentro de la ventana: posicional por inicio (la entrante), sin aviso.
    let mut none = by_id("a2");
    none.owner_region_id = None;
    let (owner, warned) = clip_owner_checked(&song, &none);
    assert_eq!(owner.unwrap().id, "B");
    assert!(!warned);
    // La ventana misma.
    let a = &song.regions[0];
    let b = &song.regions[1];
    let (start, end) = crossfade_window(a, b).unwrap();
    assert_eq!((frames(start), frames(end)), (frames(36.0), frames(40.0)));
}

#[test]
fn only_medley_songs_expand() {
    let mut song = file_song();
    song.regions[1].medley = None;
    let before = frames_view(&song);
    expand_crossfades(&mut song);
    // B no es del medley de A: ese crossfade no se aplica; el de C tampoco (B ya no sigue a A... C sí sigue
    // a B?) B y C comparten medley "M"? B ya no lo tiene, así que C tampoco.
    assert_eq!(frames_view(&song), before);
}

#[test]
fn outgoing_markers_in_the_window_are_listed_and_empty_without_crossfade() {
    // A 0-40, B 40-80 (crossfade 4): ventana [36, 40). Una marca de A en 37.
    let mut song = file_song();
    song.section_markers.push(crate::model::Marker { owner_region_id: None,
        id: "m_late".into(),
        name: "Coda".into(),
        start_seconds: 37.0,
        ..song.section_markers[0].clone()
    });
    let found = outgoing_markers_in_windows(&song);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].marker_id, "m_late");
    assert_eq!(found[0].incoming_region_id, "B");
    // La marca de B en su propio inicio (40) y la de A en 0 no cuentan.
    assert!(found.iter().all(|m| m.marker_id != "m_b" && m.marker_id != "m_a"));

    // Sin crossfade, la misma marca no avisa de nada.
    let mut plain = plain_song();
    plain.section_markers.push(song.section_markers.last().unwrap().clone());
    assert!(outgoing_markers_in_windows(&plain).is_empty());
}

/// Caso real (TestLetras2): regiones y clips con extremos fuera de la
/// cuadrícula, un clip que ocupa su canción entera. Mover redondea el inicio
/// del clip y el final de la región por separado: el clip no puede acabar
/// pasado el final de su canción ni en la forma de trabajo ni al colapsar.
#[test]
fn a_clip_filling_an_off_grid_song_still_validates_after_expand_and_collapse() {
    let mut full = clip("full", 1591.3302059130874);
    full["durationSeconds"] = json!(322.2857142857143);
    let file = build(
        vec![
            region("a", 957.3325446120472, 1333.5741772651054, None),
            region("b", 1333.5741772651054, 1589.4840590440836, Some(4.0)),
            region("c", 1591.3302059130874, 1913.615920198812, None),
        ],
        vec![clip("a1", 960.0), clip("b1", 1334.0), full],
    );
    let mut file = file;
    file.regions[2].medley = None;
    file.tempo_markers.clear();
    file.time_signature_markers.clear();
    file.section_markers.clear();
    file.duration_seconds = 2000.0;
    crate::validate_song(&file).expect("la forma de fichero valida");
    let mut working = file.clone();
    expand_crossfades(&mut working);
    validate_working_song(&working).expect("la de trabajo valida");
    crate::validate_song(&collapse_crossfades(&working)).expect("al colapsar vuelve a validar");
}

/// Caso real 2 (TestLetras2): pegar las canciones (hueco cerrado a la
/// cuadrícula) deja la entrante unos microsegundos antes del final de la
/// saliente, y su clip de fondo la acompaña. Con el crossfade, el clip no puede
/// caer en la cola de la saliente.
#[test]
fn a_clip_at_the_start_of_a_song_glued_off_grid_validates_after_expand_and_collapse() {
    let mut full = clip("full", 1332.7904166666667);
    full["durationSeconds"] = json!(252.92308333333327);
    let mut file = build(
        vec![
            region("a", 956.5487865605181, 1332.7904192135766, None),
            region("b", 1332.7904166666667, 1585.7135, Some(4.0)),
        ],
        vec![clip("a1", 960.0), full],
    );
    file.tempo_markers.clear();
    file.time_signature_markers.clear();
    file.section_markers.clear();
    file.duration_seconds = 2000.0;
    let mut working = file.clone();
    expand_crossfades(&mut working);
    validate_working_song(&working).expect("la de trabajo valida");
    crate::validate_song(&collapse_crossfades(&working)).expect("al colapsar vuelve a validar");
}

#[test]
fn markers_in_the_window_remember_their_owner_and_survive_a_round_trip() {
    let mut file = file_song();
    let marker = |id: &str, at: f64| {
        let mut m = file.section_markers[0].clone();
        m.id = id.to_string();
        m.start_seconds = at;
        m
    };
    // A termina en 40 y B (crossfade 4) pasa a empezar en 36: ventana [36, 40).
    let out_marker = marker("m_out", 38.0); // de A, dentro de la ventana
    let in_marker = marker("m_in", 41.0); // de B, cae en 37 al solapar
    file.section_markers.push(out_marker);
    file.section_markers.push(in_marker);
    file.section_markers.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    let original = file.clone();

    let mut working = file.clone();
    expand_crossfades(&mut working);
    let owner = |id: &str| {
        working
            .section_markers
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| m.owner_region_id.clone())
    };
    assert_eq!(owner("m_out").as_deref(), Some("A"));
    assert_eq!(owner("m_in").as_deref(), Some("B"));
    // Fuera de la ventana no hay dueño: nada cambia.
    assert_eq!(owner("m_a"), None);
    assert_eq!(owner("m_c").as_deref(), Some("C")); // arranca en el inicio de su propia ventana
    let start = |id: &str| working.section_markers.iter().find(|m| m.id == id).unwrap().start_seconds;
    assert!((start("m_out") - 38.0).abs() < 1e-6);
    assert!((start("m_in") - 37.0).abs() < 1e-6);

    // La vuelta a fichero devuelve cada marca a su sitio y no escribe dueños.
    let collapsed = collapse_crossfades(&working);
    for m in &collapsed.section_markers {
        assert_eq!(m.owner_region_id, None);
        let before = original.section_markers.iter().find(|o| o.id == m.id).unwrap();
        assert!((m.start_seconds - before.start_seconds).abs() < 1e-6, "{}", m.id);
    }
}

mod shape_invariants {
    use super::*;
    use crate::crossfade_shape::{CrossfadeCurve, CrossfadeShape};

    #[test]
    fn clear_crossfade_removes_seconds_and_shape() {
        let mut song = file_song();
        let region = &mut song.regions[1];
        region.crossfade_seconds = Some(3.0);
        region.crossfade_shape = CrossfadeShape::normalized(CrossfadeCurve::Linear, 0.35);
        assert!(region.crossfade_shape.is_some());
        region.clear_crossfade();
        assert_eq!(region.crossfade_seconds, None);
        assert_eq!(region.crossfade_shape, None);
    }

    #[test]
    fn region_without_shape_serializes_without_the_key() {
        let song = file_song();
        let text = serde_json::to_string(&song).unwrap();
        assert!(!text.contains("crossfadeShape"));
    }

    #[test]
    fn region_shape_round_trips_and_tolerates_junk() {
        let mut song = file_song();
        song.regions[1].crossfade_shape = CrossfadeShape::normalized(CrossfadeCurve::Linear, 0.35);
        let text = serde_json::to_string(&song).unwrap();
        let back: Song = serde_json::from_str(&text).unwrap();
        assert_eq!(back.regions[1].crossfade_shape, song.regions[1].crossfade_shape);
        let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
        for junk in [serde_json::json!(null), serde_json::json!(3), serde_json::json!("x")] {
            value["regions"][1]["crossfadeShape"] = junk;
            let loaded: Song = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(loaded.regions[1].crossfade_shape, None);
        }
    }

    #[test]
    fn reconcile_drops_the_shape_with_the_seconds() {
        let mut song = file_song();
        expand_crossfades(&mut song);
        let current = song.clone();
        song.regions[1].crossfade_seconds = Some(500.0); // inválido
        song.regions[1].crossfade_shape = CrossfadeShape::normalized(CrossfadeCurve::SCurve, 0.6);
        reconcile_crossfades(&current, &mut song);
        assert_eq!(song.regions[1].crossfade_seconds, None);
        assert_eq!(song.regions[1].crossfade_shape, None);
    }
}
