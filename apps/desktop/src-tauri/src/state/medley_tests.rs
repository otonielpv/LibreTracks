//! Asistente de medley a través de la sesión. Fixture de
//! `song_structure_tests`: r1 0–8, r2 8–40 con secciones a (8–16), b (16–32)
//! y c (32–40), r3 40–48; 120 BPM 4/4.

use libretracks_core::medley::{flows_into_next, medley_groups};

use super::{MedleyPlan, MedleySongPlan};
use crate::audio::engine::AudioController;
use crate::state::song_structure::tests::{base_song, close, session_with, song_of, span};

fn entry(id: &str, sections: Option<&[&str]>, transpose: Option<i32>) -> MedleySongPlan {
    MedleySongPlan {
        region_id: id.into(),
        section_marker_ids: sections.map(|ids| ids.iter().map(|id| id.to_string()).collect()),
        transpose_semitones: transpose,
    }
}

fn plan(songs: Vec<MedleySongPlan>, target_bpm: Option<f64>) -> MedleyPlan {
    MedleyPlan {
        name: " Fiesta ".into(),
        songs,
        target_bpm,
        close_gaps: true,
    }
}

#[test]
fn previewing_sections_changes_nothing() {
    let session = session_with(base_song(), vec![]);
    let before = song_of(&session);
    let sections = session.song_sections_preview("r2").expect("preview");
    let ids: Vec<&str> = sections.iter().map(|s| s.marker_id.as_str()).collect();
    assert_eq!(ids, vec!["a", "b", "c"]);
    assert_eq!(song_of(&session), before);
}

#[test]
fn a_medley_chains_the_songs_with_their_sections_and_keys_in_one_undo() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    let before = song_of(&session);

    session
        .create_medley(
            plan(
                vec![entry("r3", None, None), entry("r2", Some(&["c", "a"]), Some(2))],
                None,
            ),
            &audio,
        )
        .expect("medley");

    let song = song_of(&session);
    // Ordenadas: r1 y luego el medley (r3, r2) donde estaba r2.
    let mut order: Vec<(f64, &str)> = song
        .regions
        .iter()
        .map(|r| (r.start_seconds, r.id.as_str()))
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(order.iter().map(|o| o.1).collect::<Vec<_>>(), vec!["r1", "r3", "r2"]);

    // r2 suena solo coro + intro (16 s) y transpuesta +2.
    let (r2_start, r2_end) = span(&song, "r2");
    close(r2_end - r2_start, 16.0, "arreglo del medley");
    let r2 = song.regions.iter().find(|r| r.id == "r2").unwrap();
    assert_eq!(r2.transpose_semitones, 2);
    assert_eq!(
        r2.structure.as_ref().and_then(|s| s.applied_arrangement_id.as_deref()),
        Some("medley_r2")
    );

    // Pegadas y de corrido.
    close(span(&song, "r3").1, r2_start, "sin hueco");
    let r3 = song.regions.iter().find(|r| r.id == "r3").unwrap();
    assert!(flows_into_next(&song, r3));
    assert!(!flows_into_next(&song, r2));
    assert_eq!(
        medley_groups(&song),
        vec![("Fiesta".to_string(), vec!["r3".to_string(), "r2".to_string()])]
    );

    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), before, "un solo deshacer lo devuelve todo");
}

#[test]
fn a_common_tempo_starts_every_song_at_that_tempo() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    session
        .create_medley(
            plan(vec![entry("r1", None, None), entry("r2", None, None)], Some(100.0)),
            &audio,
        )
        .expect("medley");
    let song = song_of(&session);
    for id in ["r1", "r2"] {
        let start = span(&song, id).0;
        let region = song.regions.iter().find(|r| r.id == id).unwrap();
        // El arranque de una canción suena al tempo de su marca (o el de la
        // canción) y su warp guarda el tempo grabado: el audio va más lento.
        close(libretracks_core::effective_bpm_at(&song, start + 1e-3), 100.0, "tempo común");
        assert!(region.warp_enabled, "{id} con warp");
        close(region.warp_source_bpm.unwrap(), 120.0, "grabado a 120");
    }
    // La canción de después del medley conserva su tempo.
    close(
        libretracks_core::effective_bpm_at(&song, span(&song, "r3").0 + 1e-3),
        120.0,
        "r3 intacta",
    );
}

#[test]
fn removing_the_name_breaks_the_medley() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    session
        .create_medley(plan(vec![entry("r1", None, None), entry("r2", None, None)], None), &audio)
        .expect("medley");
    session
        .set_songs_medley(&["r1".to_string(), "r2".to_string()], None, &audio)
        .expect("quitar");
    assert!(medley_groups(&song_of(&session)).is_empty());
}

#[test]
fn dissolving_a_medley_restores_the_original_tempos() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    session
        .create_medley(
            plan(vec![entry("r1", None, None), entry("r2", None, None)], Some(100.0)),
            &audio,
        )
        .expect("medley");
    session
        .set_songs_medley(&["r1".to_string(), "r2".to_string()], None, &audio)
        .expect("quitar");
    let song = song_of(&session);
    for id in ["r1", "r2"] {
        let start = span(&song, id).0;
        close(
            libretracks_core::effective_bpm_at(&song, start + 1e-3),
            120.0,
            "tempo original",
        );
    }
}

#[test]
fn a_medley_needs_two_songs_and_a_name() {
    let mut session = session_with(base_song(), vec![]);
    let audio = AudioController::default();
    assert!(session
        .create_medley(plan(vec![entry("r1", None, None)], None), &audio)
        .is_err());
    let mut unnamed = plan(vec![entry("r1", None, None), entry("r2", None, None)], None);
    unnamed.name = "  ".into();
    assert!(session.create_medley(unnamed, &audio).is_err());
}
