use super::*;
use crate::model::{Song, SongMaster, SongRegion};

fn song(regions: Vec<SongRegion>) -> Song {
    Song {
        id: "s".into(),
        title: "S".into(),
        artist: None,
        key: None,
        bpm: 120.0,
        time_signature: "4/4".into(),
        duration_seconds: 600.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions,
        tracks: vec![],
        clips: vec![],
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![],
    }
}

fn region(id: &str, start: f64, medley: Option<&str>) -> SongRegion {
    SongRegion { crossfade_seconds: None, crossfade_shape: None,
        drum_loop: None,
        lyrics: None,
        key_changes: Vec::new(),
        id: id.into(),
        name: id.into(),
        start_seconds: start,
        end_seconds: start + 10.0,
        transpose_semitones: 0,
        warp_enabled: false,
        warp_source_bpm: None,
        key: None,
        master: SongMaster::default(),
        compact_column_width_rem: None,
        chart: None,
        cover_image: None,
        voice_guide_count_style: None,
        structure: None,
        pitch_changes: Vec::new(),
        medley: medley.map(str::to_string),
    }
}

#[test]
fn only_songs_followed_by_the_same_medley_flow_into_the_next() {
    // Desordenadas a propósito: manda el inicio, no la posición en el vector.
    let song = song(vec![
        region("c", 20.0, Some("Alabanza")),
        region("a", 0.0, Some("Alabanza")),
        region("b", 10.0, Some(" Alabanza ")),
        region("d", 30.0, None),
    ]);
    let flows = |id: &str| {
        let region = song.regions.iter().find(|r| r.id == id).unwrap();
        flows_into_next(&song, region)
    };
    assert!(flows("a"));
    assert!(flows("b"));
    // La última del medley para como siempre.
    assert!(!flows("c"));
    assert!(!flows("d"));
}

#[test]
fn groups_are_runs_of_two_or_more_songs() {
    let song = song(vec![
        region("a", 0.0, Some("Uno")),
        region("b", 10.0, Some("Uno")),
        region("c", 20.0, None),
        region("d", 30.0, Some("Uno")),
        region("e", 40.0, Some("Dos")),
        region("f", 50.0, Some("Dos")),
        region("g", 60.0, Some("Dos")),
    ]);
    assert_eq!(
        medley_groups(&song),
        vec![
            ("Uno".to_string(), vec!["a".to_string(), "b".to_string()]),
            (
                "Dos".to_string(),
                vec!["e".to_string(), "f".to_string(), "g".to_string()]
            ),
        ]
    );
}

#[test]
fn blank_names_are_no_medley() {
    assert_eq!(normalized_medley_name(Some("   ")), None);
    assert_eq!(normalized_medley_name(None), None);
    assert_eq!(normalized_medley_name(Some(" X ")), Some("X".into()));
}
