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
