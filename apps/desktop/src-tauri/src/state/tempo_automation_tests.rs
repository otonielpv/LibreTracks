//! Puntos de velocidad (`tempo_automation.rs`) a través de la sesión, como los
//! manda el carril de tempo: posiciones en VISTA, un paso de deshacer cada uno.
//!
//! Fixture de `song_structure_tests`: 120 BPM 4/4, canción r2 de 8 a 40 y la
//! marca de tempo t2 en 8. Sin warp: al principio vista = fuente.

use libretracks_core::warp_timeline_seconds_at;

use super::song_structure::tests::{base_song, close, session_with, song_of};
use super::SpeedPointRef;
use crate::audio::engine::AudioController;

#[test]
fn a_speed_point_slows_the_song_from_there_and_undoes_in_one_step() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    let before = song_of(&session);
    let base_bpm = libretracks_core::effective_bpm_at(&before, 24.0);

    session
        .insert_song_speed_point(24.0, Some(base_bpm / 2.0), &audio)
        .expect("insert");

    let song = song_of(&session);
    let point = song
        .tempo_markers
        .iter()
        .find(|marker| marker.source_bpm.is_some())
        .expect("punto de velocidad");
    close(point.start_seconds, 24.0, "en su sitio");
    close(point.bpm, base_bpm / 2.0, "suena a la mitad");
    close(point.source_bpm.unwrap(), base_bpm, "grabado al tempo de siempre");
    assert!(song.regions.iter().find(|r| r.id == "r2").unwrap().warp_enabled);
    // 8 s grabados desde el punto duran 16.
    close(warp_timeline_seconds_at(&song, 32.0), 40.0, "estirado");

    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), before, "un solo deshacer lo devuelve todo");
}

#[test]
fn changing_a_point_by_reference_changes_the_speed() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    let base_bpm = libretracks_core::effective_bpm_at(&song_of(&session), 24.0);
    session.insert_song_speed_point(24.0, None, &audio).expect("insert");
    let id = song_of(&session)
        .tempo_markers
        .iter()
        .find(|marker| marker.source_bpm.is_some())
        .expect("punto")
        .id
        .clone();

    session
        .set_song_speed_bpm(
            &SpeedPointRef { marker_id: Some(id.clone()), region_id: None },
            base_bpm * 2.0,
            &audio,
        )
        .expect("set");
    // Al doble: 8 s grabados duran 4.
    close(warp_timeline_seconds_at(&song_of(&session), 32.0), 28.0, "acelerado");

    // Quitarle la velocidad devuelve el ritmo de antes.
    session.set_song_tempo_marker_speed(&id, false, &audio).expect("clear");
    close(warp_timeline_seconds_at(&song_of(&session), 32.0), 32.0, "como se grabó");
}

#[test]
fn outside_a_song_there_is_nothing_to_stretch() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    assert!(session.insert_song_speed_point(500.0, Some(90.0), &audio).is_err());
}

/// Un anuncio personalizado guarda el nombre de su WAV; cambiarle el tipo a
/// uno de serie lo olvida.
#[test]
fn a_custom_announcement_marker_keeps_its_file_name() {
    use libretracks_core::{MarkerCategory, MarkerKind};
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    session
        .create_section_marker_in_lane(
            12.0,
            Some(MarkerKind::CustomCue),
            None,
            Some("Subir intensidad fuerte".into()),
            None,
            Some("subir_intensidad_fuerte".into()),
            &audio,
        )
        .expect("create");
    let song = song_of(&session);
    let marker = song
        .section_markers
        .iter()
        .find(|marker| marker.kind == MarkerKind::CustomCue)
        .expect("anuncio");
    assert_eq!(marker.cue_name.as_deref(), Some("subir_intensidad_fuerte"));
    assert_eq!(marker.category(), MarkerCategory::Cue);
    let id = marker.id.clone();

    session
        .set_section_marker_kind(&id, MarkerKind::Build, None, Some("ignorado".into()), &audio)
        .expect("retype");
    let song = song_of(&session);
    let marker = song.section_markers.iter().find(|marker| marker.id == id).unwrap();
    assert_eq!(marker.kind, MarkerKind::Build);
    assert!(marker.cue_name.is_none());
}

/// Un cambio de tono solo, sin warp en la canción: lo activa (el tono no
/// puede cambiar la velocidad), y editarlo después lo mantiene.
#[test]
fn a_pitch_change_alone_turns_warp_on_and_keeps_it() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    assert!(!song_of(&session).regions.iter().find(|r| r.id == "r2").unwrap().warp_enabled);

    session.apply_song_changes_at(24.0, None, Some(3), &audio).expect("apply");
    let song = song_of(&session);
    let region = song.regions.iter().find(|r| r.id == "r2").unwrap();
    assert!(region.warp_enabled, "el cambio de tono activa el warp");
    assert!(region.warp_source_bpm.is_some());
    close(warp_timeline_seconds_at(&song, 32.0), 32.0, "sin cambiar la velocidad");

    let change_id = region.pitch_changes[0].id.clone();
    session.update_song_pitch_change(&change_id, Some(0), None, &audio).expect("update");
    let region = song_of(&session).regions.into_iter().find(|r| r.id == "r2").unwrap();
    assert!(region.warp_enabled);
    assert_eq!(region.pitch_changes[0].semitones, 0);
}

/// «Desde aquí»: tempo y tono a la vez, un solo paso de deshacer.
#[test]
fn changes_from_here_apply_tempo_and_pitch_in_one_step() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    let before = song_of(&session);
    let base_bpm = libretracks_core::effective_bpm_at(&before, 24.0);

    session
        .apply_song_changes_at(24.0, Some(base_bpm / 2.0), Some(3), &audio)
        .expect("apply");
    let song = song_of(&session);
    let region = song.regions.iter().find(|r| r.id == "r2").unwrap();
    assert_eq!(region.transpose_at(24.0 - region.start_seconds), 3);
    assert_eq!(region.transpose_at(10.0 - region.start_seconds), 0);
    close(warp_timeline_seconds_at(&song, 32.0), 40.0, "a la mitad");

    let change_id = region.pitch_changes[0].id.clone();
    session.delete_song_pitch_change(&change_id, &audio).expect("delete");
    assert!(song_of(&session).regions.iter().all(|r| r.pitch_changes.is_empty()));

    session.undo_action(&audio).expect("undo delete");
    session.undo_action(&audio).expect("undo apply");
    assert_eq!(song_of(&session), before, "cada acción es un solo deshacer");
}

/// «Datos de la canción»: tempo, compás y escala de una canción que no
/// arranca en 0, en un solo paso.
#[test]
fn song_info_sets_tempo_signature_and_key_of_a_song() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    let before = song_of(&session);
    session
        .set_song_region_info("r2", Some(90.0), Some("6/8".into()), Some(Some("Am".into())), &audio)
        .expect("info");
    let song = song_of(&session);
    let start = song.regions.iter().find(|r| r.id == "r2").unwrap().start_seconds;
    close(libretracks_core::effective_bpm_at(&song, start + 0.5), 90.0, "tempo");
    assert!(song
        .time_signature_markers
        .iter()
        .any(|marker| (marker.start_seconds - start).abs() < 1e-3 && marker.signature == "6/8"));
    assert_eq!(song.regions.iter().find(|r| r.id == "r2").unwrap().key.as_deref(), Some("Am"));
    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), before);
}

/// «Datos de la canción» no cambia el tempo ni el compás de la canción
/// siguiente, que los heredaba.
#[test]
fn song_info_keeps_the_next_song_tempo_and_signature() {
    let mut base = base_song();
    let r2 = base.regions.iter().find(|r| r.id == "r2").unwrap().clone();
    base.regions.retain(|region| region.start_seconds < r2.end_seconds - 1e-6);
    let mut r3 = r2.clone();
    r3.id = "r3".into();
    r3.name = "R3".into();
    r3.start_seconds = r2.end_seconds;
    r3.end_seconds = r2.end_seconds + 8.0;
    base.duration_seconds = base.duration_seconds.max(r3.end_seconds);
    base.regions.push(r3.clone());
    let mut session = session_with(base, vec![]);
    let audio = AudioController::default();
    let before = song_of(&session);
    let next_bpm = libretracks_core::effective_bpm_at(&before, r3.start_seconds + 0.5);

    session
        .set_song_region_info("r2", Some(90.0), Some("6/8".into()), None, &audio)
        .expect("info");
    let song = song_of(&session);
    let r3_start = song.regions.iter().find(|r| r.id == "r3").unwrap().start_seconds;
    close(libretracks_core::effective_bpm_at(&song, r3_start + 0.5), next_bpm, "la siguiente conserva su tempo");
    let signature_at_r3 = song
        .time_signature_markers
        .iter()
        .filter(|marker| marker.start_seconds <= r3_start + 1e-3)
        .max_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds))
        .map(|marker| marker.signature.clone())
        .unwrap_or_else(|| song.time_signature.clone());
    assert_eq!(signature_at_r3, before.time_signature, "y su compás");
}

/// LIB-5: en una sesión real (7 canciones pegadas, tempos de 60 a 138) ningún
/// punto de tempo ni de tono se añadía. Realinear las canciones tras la
/// edición dejaba la última 1e-11 s antes del final de la anterior (redondeo
/// vista -> fuente) y la validación rechazaba el cambio entero.
#[test]
fn realigning_after_a_speed_edit_never_overlaps_touching_songs() {
    use libretracks_core::TempoMarker;
    use super::song_structure::tests::region;
    let marker = |id: &str, start: f64, bpm: f64| TempoMarker {
        id: id.into(),
        start_seconds: start,
        bpm,
        ramp: false,
        source_bpm: None,
    };
    let mut song = base_song();
    song.bpm = 67.5;
    song.section_markers.clear();
    song.clips.clear();
    song.tempo_markers = vec![
        marker("m0", 0.0, 67.5),
        marker("m1", 373.3362500000003, 97.95),
        marker("m2", 647.7631232452768, 98.0),
        marker("m3", 658.6484557823132, 138.0),
        marker("m4", 950.8241218820876, 130.0),
        marker("m5", 1203.7472057823145, 71.0),
        marker("m6", 1548.5371881766805, 60.55),
        marker("m7", 1552.5008545680903, 63.0),
        marker("m8", 1579.9899574829906, 70.0),
        marker("m9", 1902.2804291383216, 69.5),
    ];
    song.regions = vec![
        region("g0", 0.0, 373.3362500000003),
        region("g1", 373.3362500000003, 658.6423724489796),
        region("g2", 658.6484557823132, 950.82237244898),
        region("g3", 950.8241218820876, 1203.7472057823145),
        region("g4", 1203.7472057823145, 1579.988838435369),
        region("g5", 1579.9899574829906, 1902.2756717687153),
        region("g6", 1902.2804291383216, 2399.543671768707),
    ];
    song.regions[0].warp_source_bpm = Some(67.5);
    song.regions[2].warp_source_bpm = Some(138.0);
    song.time_signature_markers = [1203.7472057823145, 1579.9899574829906, 1902.2804291383216]
        .iter()
        .enumerate()
        .map(|(index, start)| libretracks_core::TimeSignatureMarker {
            id: format!("ts{index}"),
            start_seconds: *start,
            signature: "4/4".into(),
        })
        .collect();
    song.duration_seconds = 2399.543671768707;
    let mut session = session_with(song, vec![]);
    let audio = AudioController::default();

    session.insert_song_speed_point(100.0, None, &audio).expect("punto de tempo");
    session.apply_song_changes_at(150.0, None, Some(2), &audio).expect("punto de tono");

    let song = song_of(&session);
    assert!(song.tempo_markers.iter().any(|m| m.source_bpm.is_some()));
    assert_eq!(song.regions[0].pitch_changes.len(), 1);
    for pair in song.regions.windows(2) {
        assert!(pair[1].start_seconds >= pair[0].end_seconds, "{} pisa {}", pair[1].id, pair[0].id);
    }
}

#[test]
fn a_ramp_from_the_song_start_in_the_tempo_lane_undoes_in_one_step() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    let base_bpm = libretracks_core::effective_bpm_at(&song_of(&session), 24.0);
    session
        .insert_song_speed_point(24.0, Some(base_bpm / 2.0), &audio)
        .expect("insert");
    let before = song_of(&session);
    let region = before
        .regions
        .iter()
        .find(|region| region.start_seconds <= 24.0 && region.end_seconds > 24.0)
        .expect("canción del punto")
        .clone();
    let view_before = warp_timeline_seconds_at(&before, 24.0);

    session
        .set_song_speed_ramp(
            &SpeedPointRef { marker_id: None, region_id: Some(region.id.clone()) },
            true,
            &audio,
        )
        .expect("ramp");
    let song = song_of(&session);
    let start = song
        .tempo_markers
        .iter()
        .find(|marker| (marker.start_seconds - region.start_seconds).abs() < 1e-6)
        .expect("marca en el arranque");
    assert!(start.ramp, "la rampa sale del arranque de la canción");
    // De tempo base a la mitad, en vez de a tempo base hasta el punto: tarda más.
    assert!(warp_timeline_seconds_at(&song, 24.0) > view_before + 0.1);

    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), before, "un solo deshacer lo devuelve todo");
}

#[test]
fn a_ramp_from_the_last_point_of_a_song_speeds_its_end_into_the_next_song() {
    // r2 (8-40 s) frena a 60 en el 24; r3 arranca a 120. La rampa desde el 24
    // acelera el final de r2 hasta 120: r3 suena antes y a su velocidad.
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    session.insert_song_speed_point(24.0, Some(60.0), &audio).expect("insert");
    let before = song_of(&session);
    let marker_id = before
        .tempo_markers
        .iter()
        .find(|marker| (marker.start_seconds - 24.0).abs() < 1e-6)
        .expect("punto del 24")
        .id
        .clone();
    let r3_view_before = warp_timeline_seconds_at(&before, 40.0);

    session
        .set_song_speed_ramp(&SpeedPointRef { marker_id: Some(marker_id), region_id: None }, true, &audio)
        .expect("rampa hacia la canción siguiente");
    let song = song_of(&session);
    let r3 = song.regions.iter().find(|region| region.id == "r3").expect("r3");
    assert!(
        warp_timeline_seconds_at(&song, r3.start_seconds) < r3_view_before - 1.0,
        "el final de r2 dura menos"
    );
    close(libretracks_core::effective_bpm_at(&song, r3.start_seconds), 120.0, "r3 a su tempo");

    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), before, "un solo deshacer lo devuelve todo");
}
