use super::*;
use crate::model::{Song, SongMaster, SongRegion, TempoMarker};
use crate::tempo_ramp::TempoSpan;
use crate::warp::{source_seconds_at_view, warp_timeline_seconds_at};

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

/// Marca que describe la grabación (la de siempre).
fn tempo(at: f64, bpm: f64, ramp: bool) -> TempoMarker {
    TempoMarker {
        id: format!("t{at}"),
        start_seconds: at,
        bpm,
        ramp,
        source_bpm: None,
    }
}

/// Marca de velocidad: el audio grabado a `source_bpm` suena a `bpm`.
fn speed(at: f64, bpm: f64, source_bpm: f64, ramp: bool) -> TempoMarker {
    TempoMarker {
        source_bpm: Some(source_bpm),
        ..tempo(at, bpm, ramp)
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn without_speed_markers_the_whole_region_keeps_one_ratio() {
    // 120 BPM grabado, puesto a 132: ritmo 1,1 en toda la región, también
    // pasado una marca que describe la grabación (que escala con la canción).
    let song = song(
        132.0,
        vec![tempo(20.0, 99.0, false)],
        vec![region("r", 0.0, 60.0, Some(120.0))],
    );
    let map = WarpMap::build(&song);
    assert_eq!(map.segments.len(), 1);
    assert!(close(map.view_at_source(30.0), 30.0 / 1.1));
    assert!(close(map.view_at_source(70.0), 60.0 / 1.1 + 10.0));
    assert!(close(map.source_at_view(10.0), 11.0));
    assert!(!region_has_tempo_automation(&song, &song.regions[0]));
}

#[test]
fn a_region_without_warp_or_pitch_is_the_identity() {
    let song = song(120.0, vec![speed(10.0, 60.0, 120.0, false)], vec![region("r", 0.0, 60.0, None)]);
    let map = WarpMap::build(&song);
    assert!(map.segments.is_empty());
    assert_eq!(map.view_at_source(30.0), 30.0);
}

#[test]
fn a_speed_marker_slows_the_audio_from_there() {
    // Grabada a 120 y sin cambiar hasta el segundo 30; desde ahí suena a 60:
    // cada segundo de grabación dura dos.
    let song = song(
        120.0,
        vec![speed(30.0, 60.0, 120.0, false)],
        vec![region("r", 0.0, 60.0, Some(120.0))],
    );
    let map = WarpMap::build(&song);
    assert!(close(map.view_at_source(20.0), 20.0));
    assert!(close(map.view_at_source(40.0), 50.0));
    assert!(close(map.view_at_source(60.0), 90.0));
    // Lo que va después de la región se desplaza lo mismo.
    assert!(close(map.view_at_source(70.0), 100.0));
    assert!(close(map.source_at_view(50.0), 40.0));
    assert!(close(map.ratio_at_view(10.0), 1.0));
    assert!(close(map.ratio_at_view(50.0), 0.5));
    assert!(region_has_tempo_automation(&song, &song.regions[0]));

    // Las funciones de siempre siguen al mapa.
    assert!(close(warp_timeline_seconds_at(&song, 40.0), 50.0));
    assert!(close(source_seconds_at_view(&song, 50.0), 40.0));
}

#[test]
fn a_speed_ramp_keeps_the_recorded_beats_on_the_click() {
    // Grabada a 120 constante. Del segundo 10 al 20 el tempo que suena baja
    // en rampa de 120 a 60 (lineal en el tiempo que suena), y sigue a 60.
    let song = song(
        120.0,
        vec![speed(10.0, 120.0, 120.0, true), speed(20.0, 60.0, 120.0, false)],
        vec![region("r", 0.0, 60.0, Some(120.0))],
    );
    let map = WarpMap::build(&song);
    let ramp = map
        .segments
        .iter()
        .find(|segment| close(segment.source_start, 10.0))
        .expect("tramo de la rampa");
    // 20 pulsos grabados a una media de 90 BPM: 13,33 s.
    assert!(close(ramp.view_end - ramp.view_start, 20.0 * 60.0 / 90.0));
    assert!(ramp.target.is_ramp());
    assert!(!ramp.source.is_ramp());

    // En cualquier punto de la rampa, los pulsos que lleva el clic (tempo
    // que suena, en vista) son los que lleva la grabación (en fuente).
    for source in [10.0, 11.0, 13.7, 16.2, 19.99] {
        let view = map.view_at_source(source);
        let target_beats = ramp.target.quarters_between(ramp.view_start, view);
        let source_beats = (source - 10.0) * 2.0;
        assert!(close(target_beats, source_beats), "{source}");
        assert!(close(map.source_at_view(view), source));
    }
    // El ritmo pasa de 1 a 0,5 a lo largo de la rampa.
    assert!(close(map.ratio_at_view(ramp.view_start), 1.0));
    assert!((map.ratio_at_view(ramp.view_end - 1e-9) - 0.5).abs() < 1e-6);
    // Después de la rampa, a 60: el segundo 20 grabado y los siguientes al doble.
    let after = map.view_at_source(20.0);
    assert!(close(map.view_at_source(30.0), after + 20.0));
}

#[test]
fn a_describing_marker_after_a_speed_change_keeps_the_speed() {
    // A partir del 30 el audio va al 50 %. En el 40 la grabación cambia a 100
    // BPM (marca que la describe, ya escrita en el tempo que suena: 50): la
    // velocidad sigue siendo la mitad.
    let song = song(
        120.0,
        vec![speed(30.0, 60.0, 120.0, false), tempo(40.0, 50.0, false)],
        vec![region("r", 0.0, 60.0, Some(120.0))],
    );
    let map = WarpMap::build(&song);
    assert!(close(map.view_at_source(40.0), 50.0));
    assert!(close(map.view_at_source(50.0), 70.0));
    assert!(close(map.ratio_at_view(60.0), 0.5));
}

#[test]
fn the_next_song_moves_by_what_the_previous_one_stretched() {
    let song = song(
        120.0,
        vec![speed(30.0, 60.0, 120.0, false), tempo(60.0, 90.0, false)],
        vec![
            region("a", 0.0, 60.0, Some(120.0)),
            region("b", 60.0, 120.0, Some(90.0)),
        ],
    );
    let map = WarpMap::build(&song);
    // La primera dura 90 s en vez de 60; la segunda (sin cambios) empieza ahí.
    assert!(close(map.view_at_source(60.0), 90.0));
    assert!(close(map.view_at_source(80.0), 110.0));
    assert!(close(map.source_at_view(110.0), 80.0));
}

#[test]
fn speeding_the_whole_song_keeps_its_speed_changes_in_proportion() {
    // Al subir la canción entera (todas las marcas por 1,5, como hace
    // `scale_region_tempo`), la marca de velocidad conserva su tempo
    // original: los dos tramos van un 50 % más rápido.
    let song = song(
        180.0,
        vec![speed(30.0, 90.0, 120.0, false)],
        vec![region("r", 0.0, 60.0, Some(120.0))],
    );
    let map = WarpMap::build(&song);
    assert!(close(map.ratio_at_view(5.0), 1.5));
    assert!(close(map.ratio_at_view(25.0), 0.75));
    assert!(close(map.view_at_source(30.0), 20.0));
    assert!(close(map.view_at_source(60.0), 60.0));
}

#[test]
fn view_and_source_are_inverse_everywhere() {
    let song = song(
        120.0,
        vec![
            speed(5.0, 140.0, 120.0, true),
            speed(15.0, 90.0, 120.0, false),
            tempo(25.0, 100.0, true),
            speed(35.0, 70.0, 80.0, false),
            tempo(70.0, 110.0, false),
        ],
        vec![
            region("a", 0.0, 50.0, Some(120.0)),
            region("b", 60.0, 90.0, Some(100.0)),
        ],
    );
    let map = WarpMap::build(&song);
    let mut previous = -1.0;
    let mut source = 0.0;
    while source < 100.0 {
        let view = map.view_at_source(source);
        assert!(view > previous, "monótona en {source}");
        assert!((map.source_at_view(view) - source).abs() < 1e-7, "{source}");
        previous = view;
        source += 0.37;
    }
    // Los tramos son contiguos.
    for pair in map.segments.windows(2) {
        if close(pair[0].source_end, pair[1].source_start) {
            assert!(close(pair[0].view_end, pair[1].view_start));
        }
    }
}

#[test]
fn the_click_follows_the_map_at_every_marker() {
    // Los pulsos de vista entre dos marcas (con el tempo que suena, que es lo
    // que lee el metrónomo) son los pulsos grabados entre ellas.
    let song = song(
        120.0,
        vec![speed(10.0, 100.0, 120.0, true), speed(30.0, 150.0, 120.0, false)],
        vec![region("r", 0.0, 60.0, Some(120.0))],
    );
    let map = WarpMap::build(&song);
    let v10 = map.view_at_source(10.0);
    let v30 = map.view_at_source(30.0);
    let clicked = TempoSpan {
        start: v10,
        end: v30,
        start_bpm: 100.0,
        end_bpm: 150.0,
    }
    .quarters_between(v10, v30);
    assert!(close(clicked, 40.0));
}

#[test]
fn a_clip_across_a_speed_change_is_drawn_in_pieces() {
    let song = song(
        120.0,
        vec![speed(30.0, 60.0, 120.0, false)],
        vec![region("r", 0.0, 60.0, Some(120.0))],
    );
    // Un clip de 20 a 40: 10 s a ritmo 1 y 10 s a la mitad (20 s en vista).
    let pieces = clip_warp_pieces(&song, 20.0, 20.0).expect("trozos");
    assert_eq!(pieces.len(), 2);
    assert!(close(pieces[0].view_length, 10.0));
    assert!(close(pieces[1].view_offset, 10.0));
    assert!(close(pieces[1].view_length, 20.0));
    assert!(close(pieces[1].source_offset, 10.0));
    // Sin automatización, el dibujo de siempre.
    let plain = song_without_markers();
    assert!(clip_warp_pieces(&plain, 0.0, 10.0).is_none());
}

#[test]
fn a_ramp_inside_a_clip_is_drawn_in_several_straight_pieces() {
    let song = song(
        120.0,
        vec![speed(10.0, 120.0, 120.0, true), speed(20.0, 60.0, 120.0, false)],
        vec![region("r", 0.0, 60.0, Some(120.0))],
    );
    let pieces = clip_warp_pieces(&song, 0.0, 30.0).expect("trozos");
    assert!(pieces.len() >= 8);
    // Contiguos y cubriendo el clip entero.
    let mut view = 0.0;
    let mut source = 0.0;
    for piece in &pieces {
        assert!(close(piece.view_offset, view));
        assert!(close(piece.source_offset, source));
        view += piece.view_length;
        source += piece.source_length;
    }
    assert!(close(source, 30.0));
    let map = WarpMap::build(&song);
    assert!(close(view, map.view_at_source(30.0)));
}

fn song_without_markers() -> Song {
    song(120.0, vec![], vec![region("r", 0.0, 60.0, Some(100.0))])
}
