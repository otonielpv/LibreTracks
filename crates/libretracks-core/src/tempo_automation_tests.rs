use super::*;
use crate::model::{Song, SongMaster, SongRegion, TempoMarker};
use crate::warp::{source_seconds_at_view, warp_timeline_seconds_at};
use crate::warp_map::{region_has_tempo_automation, WarpMap};

fn song(bpm: f64, tempo_markers: Vec<TempoMarker>, regions: Vec<SongRegion>) -> Song {
    Song {
        id: "s".into(),
        title: "S".into(),
        artist: None,
        key: None,
        bpm,
        time_signature: "4/4".into(),
        duration_seconds: 600.0,
        tempo_markers,
        time_signature_markers: vec![],
        regions,
        tracks: vec![],
        clips: vec![],
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![],
    }
}

fn region(id: &str, start: f64, end: f64, warp_source_bpm: Option<f64>) -> SongRegion {
    SongRegion { crossfade_seconds: None, crossfade_shape: None,
        drum_loop: None,
        lyrics: None,
        key_changes: Vec::new(),
        id: id.into(),
        name: id.into(),
        start_seconds: start,
        end_seconds: end,
        transpose_semitones: 0,
        warp_enabled: warp_source_bpm.is_some(),
        warp_source_bpm,
        key: None,
        master: SongMaster::default(),
        compact_column_width_rem: None,
        chart: None,
        cover_image: None,
        voice_guide_count_style: None,
        structure: None,
        pitch_changes: Vec::new(),
        medley: None,
    }
}

fn tempo(at: f64, bpm: f64) -> TempoMarker {
    TempoMarker {
        id: format!("t{at}"),
        start_seconds: at,
        bpm,
        ramp: false,
        source_bpm: None,
    }
}

fn ids(kind: &str) -> String {
    format!("tempo_{kind}")
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn marker<'a>(song: &'a Song, at: f64) -> &'a TempoMarker {
    song.tempo_markers
        .iter()
        .find(|marker| (marker.start_seconds - at).abs() < 1e-6)
        .expect("marca")
}

#[test]
fn inserting_a_speed_marker_changes_nothing_you_hear() {
    // Canción sin warp: al crear el punto se activa, con ritmo 1.
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    let id = insert_speed_marker(&mut song, 30.0, &ids).unwrap().unwrap();
    assert!(song.regions[0].warp_enabled);
    assert_eq!(song.regions[0].warp_source_bpm, Some(120.0));
    let marker = marker(&song, 30.0);
    assert_eq!(marker.id, id);
    assert_eq!(marker.bpm, 120.0);
    assert_eq!(marker.source_bpm, Some(120.0));
    assert!(close(warp_timeline_seconds_at(&song, 45.0), 45.0));
    assert!(!region_has_tempo_automation(&song, &song.regions[0]));
}

#[test]
fn outside_a_song_there_is_nothing_to_stretch() {
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    assert_eq!(insert_speed_marker(&mut song, 70.0, &ids), Err(SpeedEditError::OutsideSong));
}

#[test]
fn lowering_a_point_slows_the_audio_from_there() {
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    insert_speed_marker(&mut song, 30.0, &ids).unwrap();
    set_speed_bpm(&mut song, 30.0, 60.0, &ids).unwrap();
    assert!(close(warp_timeline_seconds_at(&song, 40.0), 50.0));
    assert!(close(source_seconds_at_view(&song, 50.0), 40.0));
    assert!(region_has_tempo_automation(&song, &song.regions[0]));
}

#[test]
fn a_recorded_tempo_change_stays_on_its_beat_when_the_speed_changes() {
    // La grabación pasa a 100 BPM en el segundo 40 (marca que la describe).
    // Al bajar la velocidad desde el 30 al 50 %, esa marca sigue diciendo
    // «100 grabados»: ahora suena a 50.
    let mut song = song(120.0, vec![tempo(40.0, 100.0)], vec![region("a", 0.0, 60.0, Some(120.0))]);
    insert_speed_marker(&mut song, 30.0, &ids).unwrap();
    set_speed_bpm(&mut song, 30.0, 60.0, &ids).unwrap();
    assert!(close(marker(&song, 40.0).bpm, 50.0));
    assert!(marker(&song, 40.0).source_bpm.is_none());
    let map = WarpMap::build(&song);
    let (_, recorded) = map.tempos_at_source(&song, 45.0);
    assert!(close(recorded, 100.0));
    assert!(close(map.ratio_at_view(map.view_at_source(45.0)), 0.5));
}

#[test]
fn the_start_of_the_song_is_a_point_too() {
    // Subir el arranque a 150 acelera hasta el primer punto de velocidad; el
    // punto del 30 conserva lo suyo.
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    insert_speed_marker(&mut song, 30.0, &ids).unwrap();
    set_speed_bpm(&mut song, 0.0, 150.0, &ids).unwrap();
    assert_eq!(song.bpm, 150.0);
    let map = WarpMap::build(&song);
    assert!(close(map.ratio_at_view(1.0), 1.25));
    assert!(close(map.view_at_source(30.0), 24.0));
    assert!(close(map.ratio_at_view(30.0), 1.0));
}

#[test]
fn the_next_song_keeps_its_tempo() {
    let mut song = song(
        120.0,
        vec![],
        vec![region("a", 0.0, 60.0, None), region("b", 60.0, 120.0, None)],
    );
    insert_speed_marker(&mut song, 30.0, &ids).unwrap();
    set_speed_bpm(&mut song, 30.0, 90.0, &ids).unwrap();
    assert!(close(crate::warp::effective_bpm_at(&song, 70.0), 120.0));
    // Y empieza donde acaba la primera, ya estirada.
    assert!(close(warp_timeline_seconds_at(&song, 60.0), 30.0 + 30.0 * 120.0 / 90.0));
}

#[test]
fn clearing_a_point_gives_back_the_previous_speed() {
    let mut song = song(120.0, vec![tempo(40.0, 100.0)], vec![region("a", 0.0, 60.0, Some(120.0))]);
    let id = insert_speed_marker(&mut song, 30.0, &ids).unwrap().unwrap();
    set_speed_bpm(&mut song, 30.0, 60.0, &ids).unwrap();
    clear_speed_marker(&mut song, &id).unwrap();
    // Todo vuelve a sonar como se grabó: la marca del 30 dice 120 y la del 40, 100.
    assert!(close(marker(&song, 30.0).bpm, 120.0));
    assert!(close(marker(&song, 40.0).bpm, 100.0));
    assert!(close(warp_timeline_seconds_at(&song, 50.0), 50.0));
}

#[test]
fn deleting_a_point_gives_back_the_previous_speed() {
    let mut song = song(120.0, vec![tempo(40.0, 100.0)], vec![region("a", 0.0, 60.0, Some(120.0))]);
    let id = insert_speed_marker(&mut song, 30.0, &ids).unwrap().unwrap();
    set_speed_bpm(&mut song, 30.0, 60.0, &ids).unwrap();
    delete_speed_marker(&mut song, &id).unwrap();
    assert!(song.tempo_markers.iter().all(|marker| marker.id != id));
    assert!(close(marker(&song, 40.0).bpm, 100.0));
    assert!(close(warp_timeline_seconds_at(&song, 50.0), 50.0));
}

#[test]
fn moving_a_point_keeps_its_tempo_and_reads_the_recording_there() {
    // Grabada a 120 hasta el 40 y a 100 desde ahí. El punto que pone 60 BPM
    // en el 30 se mueve al 45: sigue sonando a 60, sobre 100 grabados.
    let mut song = song(120.0, vec![tempo(40.0, 100.0)], vec![region("a", 0.0, 60.0, Some(120.0))]);
    let id = insert_speed_marker(&mut song, 30.0, &ids).unwrap().unwrap();
    set_speed_bpm(&mut song, 30.0, 60.0, &ids).unwrap();
    move_speed_marker(&mut song, &id, 45.0).unwrap();
    let moved = marker(&song, 45.0);
    assert_eq!(moved.id, id);
    assert!(close(moved.bpm, 60.0));
    assert_eq!(moved.source_bpm, Some(100.0));
    // Antes del 45 todo suena como se grabó.
    assert!(close(marker(&song, 40.0).bpm, 100.0));
    assert!(close(warp_timeline_seconds_at(&song, 45.0), 45.0));
    let map = WarpMap::build(&song);
    assert!(close(map.ratio_at_view(map.view_at_source(50.0)), 0.6));
}

#[test]
fn moving_a_point_onto_another_marker_replaces_it() {
    // Grabada a 120 hasta el 40 y a 100 desde ahí; el punto de 60 BPM del 30
    // se suelta justo en la marca del 40: queda una sola, la movida.
    let mut song = song(120.0, vec![tempo(40.0, 100.0)], vec![region("a", 0.0, 60.0, Some(120.0))]);
    let id = insert_speed_marker(&mut song, 30.0, &ids).unwrap().unwrap();
    set_speed_bpm(&mut song, 30.0, 60.0, &ids).unwrap();
    move_speed_marker(&mut song, &id, 40.0).unwrap();
    let at_40: Vec<&TempoMarker> = song
        .tempo_markers
        .iter()
        .filter(|marker| (marker.start_seconds - 40.0).abs() < 1e-6)
        .collect();
    assert_eq!(at_40.len(), 1, "una sola marca en el 40: {:?}", song.tempo_markers);
    assert_eq!(at_40[0].id, id);
    assert!(close(at_40[0].bpm, 60.0));
    assert_eq!(at_40[0].source_bpm, Some(100.0));
}

#[test]
fn a_tempo_out_of_range_is_refused() {
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    insert_speed_marker(&mut song, 30.0, &ids).unwrap();
    assert_eq!(set_speed_bpm(&mut song, 30.0, 10.0, &ids), Err(SpeedEditError::BpmOutOfRange));
    assert_eq!(
        set_speed_bpm(&mut song, 20.0, 90.0, &ids),
        Err(SpeedEditError::MarkerNotFound),
        "sin punto en el 20 no hay nada que mover"
    );
}

#[test]
fn a_pitch_change_transposes_from_there_without_touching_the_speed() {
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    let id = set_pitch_change(&mut song, 30.0, 2, &ids).unwrap().unwrap();
    let region = &song.regions[0];
    assert!(region.warp_enabled, "el tono sin cambiar la velocidad necesita warp");
    assert_eq!(region.transpose_at(10.0), 0);
    assert_eq!(region.transpose_at(30.0), 2);
    assert_eq!(region.transpose_at(50.0), 2);
    // El audio dura lo mismo.
    assert!(close(warp_timeline_seconds_at(&song, 50.0), 50.0));
    // Otro en el mismo sitio lo cambia; en el arranque, la canción entera.
    set_pitch_change(&mut song, 30.0, -3, &ids).unwrap();
    assert_eq!(song.regions[0].pitch_changes.len(), 1);
    assert_eq!(song.regions[0].transpose_at(40.0), -3);
    assert_eq!(set_pitch_change(&mut song, 0.0, 1, &ids), Ok(None));
    assert_eq!(song.regions[0].transpose_at(10.0), 1);
    delete_pitch_change(&mut song, &id).unwrap();
    assert_eq!(song.regions[0].transpose_at(40.0), 1);
    assert_eq!(set_pitch_change(&mut song, 30.0, 40, &ids), Err(SpeedEditError::SemitonesOutOfRange));
    assert_eq!(set_pitch_change(&mut song, 90.0, 1, &ids), Err(SpeedEditError::OutsideSong));
}

#[test]
fn splitting_the_pitch_map_keeps_what_sounds() {
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    set_pitch_change(&mut song, 20.0, 2, &ids).unwrap();
    set_pitch_change(&mut song, 40.0, 5, &ids).unwrap();
    let (initial, changes) = song.regions[0].pitch_between(30.0, 60.0);
    assert_eq!(initial, 2);
    assert_eq!(changes.len(), 1);
    assert!(close(changes[0].offset_seconds, 10.0));
    // Mover el inicio a 30 deja la canción arrancando en +2.
    let mut moved = song.regions[0].clone();
    moved.start_seconds = 30.0;
    moved.rebase_pitch_changes(0.0);
    assert_eq!(moved.transpose_semitones, 2);
    assert_eq!(moved.transpose_at(15.0), 5);
}

#[test]
fn a_pitch_change_can_be_retuned_and_moved_within_its_song() {
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    let id = set_pitch_change(&mut song, 30.0, 2, &ids).unwrap().unwrap();
    update_pitch_change(&mut song, &id, Some(4), Some(40.0)).unwrap();
    let region = &song.regions[0];
    assert_eq!(region.transpose_at(35.0), 0);
    assert_eq!(region.transpose_at(45.0), 4);
    assert_eq!(update_pitch_change(&mut song, &id, None, Some(70.0)), Err(SpeedEditError::OutsideSong));
    assert_eq!(update_pitch_change(&mut song, &id, Some(20), None), Err(SpeedEditError::SemitonesOutOfRange));
    assert_eq!(update_pitch_change(&mut song, "nope", Some(1), None), Err(SpeedEditError::MarkerNotFound));
}

#[test]
fn a_ramp_from_the_song_start_glides_the_audio_to_the_next_point() {
    // Grabación constante a 120; punto a 60 en el segundo 30. Con rampa desde
    // el arranque, los 60 tiempos hasta el punto suenan de 120 a 60: duran
    // 120·60/(120+60) = 40 s, y el audio frena de 1× a 0,5×.
    let mut song = song(120.0, vec![], vec![region("a", 0.0, 60.0, None)]);
    insert_speed_marker(&mut song, 30.0, &ids).unwrap();
    set_speed_bpm(&mut song, 30.0, 60.0, &ids).unwrap();
    assert!(close(warp_timeline_seconds_at(&song, 30.0), 30.0));

    set_speed_ramp(&mut song, 0.0, true, &ids).unwrap();
    let start = marker(&song, 0.0);
    assert!(start.ramp, "el arranque gana una marca con rampa");
    assert!(close(start.bpm, 120.0));
    let map = WarpMap::build(&song);
    assert!(close(map.view_at_source(30.0), 40.0));
    assert!(close(map.ratio_at_view(0.0), 1.0));
    assert!((map.ratio_at_view(39.999) - 0.5).abs() < 1e-3);
    // Detrás del punto, lo de antes: 0,5×.
    assert!(close(map.ratio_at_view(45.0), 0.5));

    set_speed_ramp(&mut song, 0.0, false, &ids).unwrap();
    assert!(close(warp_timeline_seconds_at(&song, 30.0), 30.0));
}

#[test]
fn a_ramp_from_a_later_song_start_stays_inside_that_song() {
    let mut song = song(
        120.0,
        vec![],
        vec![region("a", 0.0, 60.0, None), region("b", 60.0, 120.0, None)],
    );
    insert_speed_marker(&mut song, 90.0, &ids).unwrap();
    set_speed_bpm(&mut song, 90.0, 60.0, &ids).unwrap();
    set_speed_ramp(&mut song, 60.0, true, &ids).unwrap();
    assert!(marker(&song, 60.0).ramp);
    let map = WarpMap::build(&song);
    assert!(close(map.view_at_source(60.0), 60.0), "la primera canción no se mueve");
    assert!(close(map.view_at_source(90.0), 100.0));
    // El último punto de la última canción no tiene a dónde ir.
    assert_eq!(set_speed_ramp(&mut song, 90.0, true, &ids), Err(SpeedEditError::NoNextPoint));
    assert_eq!(set_speed_ramp(&mut song, 130.0, true, &ids), Err(SpeedEditError::OutsideSong));
}

#[test]
fn a_ramp_turns_both_ends_into_speed_points_without_moving_anything_yet() {
    // Dos marcas que solo describen la grabación (constante a 120). Activar la
    // rampa las convierte en puntos de velocidad (si no, una rampa que acaba en
    // una marca descriptiva conserva el ritmo y el audio no desliza). Con los
    // dos al mismo tempo no cambia nada de lo que suena; luego se arrastra.
    let mut song = song(
        120.0,
        vec![tempo(20.0, 120.0), tempo(40.0, 120.0)],
        vec![region("a", 0.0, 60.0, Some(120.0))],
    );
    let before = WarpMap::build(&song).view_at_source(50.0);
    set_speed_ramp(&mut song, 20.0, true, &ids).unwrap();
    assert!(marker(&song, 20.0).ramp);
    assert!(marker(&song, 20.0).source_bpm.is_some());
    assert!(marker(&song, 40.0).source_bpm.is_some(), "el destino es punto de velocidad");
    assert!(close(WarpMap::build(&song).view_at_source(50.0), before));
    // Bajar el destino a 60 hace frenar el audio a lo largo de la rampa.
    set_speed_bpm(&mut song, 40.0, 60.0, &ids).unwrap();
    let map = WarpMap::build(&song);
    let from = map.view_at_source(20.0);
    assert!(close(map.ratio_at_view(from), 1.0));
    assert!((map.ratio_at_view(map.view_at_source(40.0) - 1e-3) - 0.5).abs() < 1e-3);
}

#[test]
fn the_last_point_of_a_song_ramps_its_audio_into_the_next_song_tempo() {
    // «a» se frena a 60 en el 40; la rampa desde ahí no tiene otro punto en
    // «a»: va hasta el tempo de «b» (120) y llega justo al final de «a». El
    // audio del final de «a» acelera de la mitad a su velocidad grabada.
    for (gap, b_start) in [("pegadas", 60.0), ("con hueco", 65.0)] {
        let mut song = song(
            120.0,
            vec![],
            vec![region("a", 0.0, 60.0, Some(120.0)), region("b", b_start, 120.0, Some(120.0))],
        );
        insert_speed_marker(&mut song, 40.0, &ids).unwrap();
        set_speed_bpm(&mut song, 40.0, 60.0, &ids).unwrap();
        let flat = WarpMap::build(&song).view_at_source(60.0);
        set_speed_ramp(&mut song, 40.0, true, &ids).unwrap();
        assert!(marker(&song, 40.0).ramp, "{gap}");
        assert!(close(marker(&song, 60.0).bpm, 120.0), "{gap}: la rampa acaba en el tempo de «b»");
        let map = WarpMap::build(&song);
        let from = map.view_at_source(40.0);
        let end = map.view_at_source(60.0);
        assert!(close(map.ratio_at_view(from), 0.5), "{gap}");
        assert!((map.ratio_at_view(end - 1e-3) - 1.0).abs() < 1e-3, "{gap}: el audio acelera hasta su velocidad");
        // 20 s de grabación a 60→120 BPM de media 90: 26,67 s en vez de 40.
        assert!((end - from - 80.0 / 3.0).abs() < 1e-6, "{gap}: {}", end - from);
        assert!(end < flat, "{gap}: el final de «a» llega antes");
        let b = song.regions.iter().find(|region| region.id == "b").unwrap();
        assert!(close(map.ratio_at_view(map.view_at_source(b.start_seconds + 1.0)), 1.0), "{gap}: «b» no cambia");
    }
}

