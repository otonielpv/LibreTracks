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
        crossfade_seconds: None,
        overlap_seconds: None,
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

/// Cinco canciones con duraciones, huecos y tempos «feos» (como los de un
/// import real), cada una con dos o tres secciones. Generador determinista.
fn ugly_song(seed: u64) -> libretracks_core::Song {
    use libretracks_core::{MarkerKind, TempoMarker};
    use crate::state::song_structure::tests::{clip, marker, region};
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    let mut next = move || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((state >> 33) as f64) / ((1u64 << 31) as f64)
    };
    let mut song = base_song();
    song.regions.clear();
    song.clips.clear();
    song.section_markers.clear();
    song.tempo_markers.clear();
    let mut cursor = 0.0;
    for index in 0..5 {
        let gap_roll = next();
        let start = cursor
            + if index == 0 {
                0.0
            } else if gap_roll < 0.3 {
                0.0
            } else if gap_roll < 0.5 {
                next() * 2e-4
            } else {
                next() * 6.0
            };
        let sections = 2 + (next() * 2.0) as usize;
        let mut at = start;
        for section in 0..sections {
            let length = 7.0 + next() * 40.0;
            let id = format!("s{index}_{section}");
            song.section_markers.push(marker(&id, at, MarkerKind::Verse));
            song.clips.push(clip(&format!("x{index}_{section}"), at, length));
            at += length;
        }
        let bpm = 60.0 + (next() * 120.0).round();
        song.tempo_markers.push(TempoMarker {
            id: format!("t{index}"),
            start_seconds: start,
            bpm,
            ramp: false,
            source_bpm: None,
        });
        let mut r = region(&format!("r{index}"), start, at);
        if next() < 0.5 {
            r.warp_enabled = true;
            r.warp_source_bpm = Some(bpm);
        }
        song.regions.push(r);
        cursor = at;
    }
    song.duration_seconds = cursor;
    song
}

/// Medleys de cinco canciones sobre disposiciones «feas». Atrapó (2026-12-13):
/// - aplicar las secciones a una canción pegada a la siguiente la dejaba
///   1e-12 s dentro de ella (`lay_out_songs` aparca y vuelve en coma
///   flotante) → `RegionsOutOfOrder`;
/// - tempo común con secciones elegidas → el punto de velocidad chocaba con
///   la guardia del arreglo (`SongStructureLocked`);
/// - reordenar una canción arreglada que hereda el tempo: la marca que lo
///   fija también chocaba con la guardia.
/// De la misma familia que el `region …_fragment_… has invalid bounds` que
/// vio un usuario con 5 canciones.
const SEEDS: u64 = 40;

#[test]
fn medleys_of_five_songs_with_ugly_layouts_never_break_the_song() {
    let audio = AudioController::default();
    for seed in 0..SEEDS {
        let song = ugly_song(seed);
        let mut session = session_with(song.clone(), vec![]);
        // Orden revuelto, secciones parciales en algunas, tempo común en la mitad.
        let mut order: Vec<usize> = (0..5).collect();
        order.rotate_left((seed % 5) as usize);
        if seed % 3 == 0 {
            order.swap(1, 3);
        }
        let songs = order
            .iter()
            .map(|&index| {
                let sections: Vec<String> = song
                    .section_markers
                    .iter()
                    .filter(|m| m.id.starts_with(&format!("s{index}_")))
                    .map(|m| m.id.clone())
                    .collect();
                let chosen = if (seed + index as u64) % 2 == 0 && sections.len() > 1 {
                    Some(sections.iter().rev().take(sections.len() - 1).rev().cloned().collect())
                } else {
                    None
                };
                MedleySongPlan {
                    region_id: format!("r{index}"),
                    section_marker_ids: chosen,
                    transpose_semitones: Some(((seed as i32 + index as i32) % 5) - 2),
                }
            })
            .collect();
        let target_bpm = (seed % 2 == 0).then_some(70.0 + (seed % 7) as f64 * 11.3);
        let result = session.create_medley(plan(songs, target_bpm), &audio);
        assert!(result.is_ok(), "semilla {seed}: {:?}", result.err());
        let after = song_of(&session);
        for index in 0..5 {
            let id = format!("r{index}");
            assert!(
                after.regions.iter().any(|r| r.id == id),
                "semilla {seed}: {id} desapareció: {:?}",
                after.regions.iter().map(|r| (&r.id, r.start_seconds, r.end_seconds)).collect::<Vec<_>>()
            );
        }
        assert!(
            after.regions.iter().all(|r| !r.id.contains("_fragment_")),
            "semilla {seed}: fragmentos {:?}",
            after.regions.iter().map(|r| (&r.id, r.start_seconds, r.end_seconds)).collect::<Vec<_>>()
        );
        libretracks_core::validation::validate_song(&after).expect("canción válida");
        if let Some(bpm) = target_bpm {
            for index in 0..5 {
                let start = span(&after, &format!("r{index}")).0;
                let sounding = libretracks_core::effective_bpm_at(&after, start + 1e-3);
                assert!(
                    (sounding - bpm).abs() < 1e-6,
                    "semilla {seed}: r{index} arranca a {sounding}, no a {bpm}"
                );
            }
        }
    }
}

#[test]
fn the_medley_crossfade_sets_the_fades_of_every_junction_without_moving_songs() {
    let audio = AudioController::default();
    let mut baseline = session_with(base_song(), vec![]);
    baseline
        .create_medley(
            plan(vec![entry("r1", None, None), entry("r2", None, None), entry("r3", None, None)], None),
            &audio,
        )
        .expect("medley");
    let laid_out = song_of(&baseline);

    let mut session = session_with(base_song(), vec![]);
    let mut with_fade =
        plan(vec![entry("r1", None, None), entry("r2", None, None), entry("r3", None, None)], None);
    with_fade.crossfade_seconds = Some(4.0);
    session.create_medley(with_fade, &audio).expect("medley");
    let song = song_of(&session);

    let master = |id: &str| song.regions.iter().find(|r| r.id == id).unwrap().master.clone();
    assert_eq!(master("r1").fade_out_seconds, 4.0);
    assert_eq!(master("r2").fade_in_seconds, 4.0);
    assert_eq!(master("r2").fade_out_seconds, 4.0);
    assert_eq!(master("r3").fade_in_seconds, 4.0);
    for (a, b) in laid_out.regions.iter().zip(song.regions.iter()) {
        assert_eq!((a.start_seconds, a.end_seconds), (b.start_seconds, b.end_seconds), "{}", a.id);
    }

    // Sigue siendo un solo deshacer.
    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), base_song());
}

#[test]
fn the_medley_overlap_crossfades_every_junction_in_one_undo() {
    let audio = AudioController::default();
    let mut session = session_with(base_song(), vec![]);
    let mut with_overlap =
        plan(vec![entry("r1", None, None), entry("r2", None, None), entry("r3", None, None)], None);
    with_overlap.overlap_seconds = Some(4.0);
    session.create_medley(with_overlap, &audio).expect("medley");
    let song = session.engine.song().expect("song");
    for id in ["r2", "r3"] {
        let region = song.regions.iter().find(|r| r.id == id).unwrap();
        assert_eq!(region.crossfade_seconds, Some(4.0), "{id}");
    }
    let (r1, r2, r3) = (&song.regions[0], &song.regions[1], &song.regions[2]);
    assert!(r2.start_seconds < r1.end_seconds, "r2 empieza antes de que acabe r1");
    assert!(r3.start_seconds < r2.end_seconds, "r3 empieza antes de que acabe r2");

    session.undo_action(&audio).expect("undo");
    assert_eq!(song_of(&session), base_song());
}

#[test]
fn an_overlap_out_of_range_is_rejected() {
    let audio = AudioController::default();
    let mut session = session_with(base_song(), vec![]);
    let mut bad = plan(vec![entry("r1", None, None), entry("r2", None, None)], None);
    bad.overlap_seconds = Some(31.0);
    assert!(session.create_medley(bad, &audio).is_err());
}
