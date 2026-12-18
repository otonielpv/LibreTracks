//! Paso 10 del plan crossfade: libro de crossfades, recuperación y paquetes.

use super::*;
use crate::song_store::{
    load_song_from_file, load_song_from_file_with_recovery, parse_song_document,
    save_song_to_file, serialize_song_document, SONG_FORMAT_VERSION,
};
use libretracks_core::crossfade::{collapse_crossfades, expand_crossfades};
use libretracks_core::validate_song;
use serde_json::json;
use std::path::PathBuf;

fn region(id: &str, start: f64, end: f64, medley: Option<&str>, crossfade: Option<f64>) -> serde_json::Value {
    let mut value = json!({"id": id, "name": id.to_uppercase(), "startSeconds": start, "endSeconds": end});
    if let Some(m) = medley {
        value["medley"] = json!(m);
    }
    if let Some(n) = crossfade {
        value["crossfadeSeconds"] = json!(n);
    }
    value
}

fn song(regions: Vec<serde_json::Value>) -> Song {
    serde_json::from_value(json!({
        "id": "s", "title": "S", "artist": null, "key": null, "bpm": 120.0,
        "timeSignature": "4/4", "durationSeconds": 200.0,
        "tempoMarkers": [], "timeSignatureMarkers": [],
        "regions": regions, "tracks": [], "clips": [], "sectionMarkers": [],
    }))
    .expect("song")
}

/// A 0-40, B 40-80 (crossfade 4), C 80-120 (crossfade 3), medley M.
fn file_song() -> Song {
    song(vec![
        region("a", 0.0, 40.0, Some("M"), None),
        region("b", 40.0, 80.0, Some("M"), Some(4.0)),
        region("c", 80.0, 120.0, Some("M"), Some(3.0)),
    ])
}

fn temp_song_file(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lt_crossfade_book_{name}_{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("session.ltsession")
}

/// Lo que haría una versión vieja: leer sin el campo y reescribir sin él, sin
/// tocar el libro.
fn old_version_saves(song_file: &Path, edit: impl FnOnce(&mut Song)) {
    let json = std::fs::read_to_string(song_file).unwrap();
    let mut raw: serde_json::Value = serde_json::from_str(&json).unwrap();
    for region in raw["regions"].as_array_mut().into_iter().flatten() {
        region.as_object_mut().unwrap().remove("crossfadeSeconds");
        region.as_object_mut().unwrap().remove("crossfadeShape");
    }
    let version = raw["version"].clone();
    let mut old: Song = serde_json::from_value(raw).unwrap();
    edit(&mut old);
    let mut doc = serde_json::to_value(&old).unwrap();
    doc["version"] = version;
    std::fs::write(song_file, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
}

#[test]
fn c1_a_saved_session_with_crossfades_is_strictly_valid_and_reloads_the_same() {
    let file = temp_song_file("c1");
    let mut working = file_song();
    expand_crossfades(&mut working);
    save_song_to_file(&file, &working).unwrap();
    let json = std::fs::read_to_string(&file).unwrap();
    let on_disk = parse_song_document(&json, SONG_FORMAT_VERSION).unwrap();
    validate_song(&on_disk).expect("el fichero no tiene solapes");
    assert_eq!(load_song_from_file(&file).unwrap(), working);
    assert!(book_path(&file).exists());
}

#[test]
fn c2_new_then_old_then_new_restores_the_crossfades() {
    let file = temp_song_file("c2");
    let mut working = file_song();
    expand_crossfades(&mut working);
    save_song_to_file(&file, &working).unwrap();
    old_version_saves(&file, |_| {});
    // El .ltsession ya no trae el campo...
    assert!(!std::fs::read_to_string(&file).unwrap().contains("crossfadeSeconds"));
    let (loaded, report) = load_song_from_file_with_recovery(&file).unwrap();
    assert_eq!(report.recovered.len(), 2);
    assert!(report.dropped.is_empty());
    assert_eq!(loaded, working, "la misma forma de trabajo");
}

#[test]
fn c3_an_old_version_that_reorders_or_deletes_drops_only_those_entries() {
    let file = temp_song_file("c3");
    let mut working = file_song();
    expand_crossfades(&mut working);
    save_song_to_file(&file, &working).unwrap();
    // La vieja borra C (su unión ya no existe).
    old_version_saves(&file, |old| old.regions.retain(|r| r.id != "c"));
    let (loaded, report) = load_song_from_file_with_recovery(&file).unwrap();
    assert_eq!(report.recovered.len(), 1);
    assert_eq!(report.recovered[0].incoming_region_id, "b");
    assert_eq!(report.dropped.len(), 1);
    assert_eq!(report.dropped[0].incoming_region_id, "c");
    libretracks_core::validate_working_song(&loaded).expect("la sesión resultante valida");

    // Otra vez, pero la vieja intercambia B y C: ya no son vecinas de A/B.
    let file = temp_song_file("c3b");
    save_song_to_file(&file, &working).unwrap();
    old_version_saves(&file, |old| {
        old.regions.iter_mut().for_each(|r| match r.id.as_str() {
            "b" => { r.start_seconds = 80.0; r.end_seconds = 120.0; }
            "c" => { r.start_seconds = 40.0; r.end_seconds = 80.0; }
            _ => {}
        });
        old.regions.sort_by(|a, b| a.start_seconds.total_cmp(&b.start_seconds));
    });
    let (loaded, report) = load_song_from_file_with_recovery(&file).unwrap();
    assert!(report.recovered.is_empty(), "{report:?}");
    assert_eq!(report.dropped.len(), 2);
    assert!(loaded.regions.iter().all(|r| r.crossfade_seconds.is_none()));
}

#[test]
fn c4_a_session_copied_without_the_book_opens_gapless() {
    let file = temp_song_file("c4");
    let mut working = file_song();
    expand_crossfades(&mut working);
    save_song_to_file(&file, &working).unwrap();
    old_version_saves(&file, |_| {});
    std::fs::remove_file(book_path(&file)).unwrap();
    let (loaded, report) = load_song_from_file_with_recovery(&file).unwrap();
    assert!(report.is_empty());
    assert!(loaded.regions.iter().all(|r| r.crossfade_seconds.is_none()));
}

#[test]
fn c5_a_corrupt_or_future_book_is_ignored_and_a_future_one_is_not_overwritten() {
    let file = temp_song_file("c5");
    let mut working = file_song();
    expand_crossfades(&mut working);
    save_song_to_file(&file, &working).unwrap();
    old_version_saves(&file, |_| {});

    std::fs::write(book_path(&file), "{ esto no es json").unwrap();
    let (loaded, report) = load_song_from_file_with_recovery(&file).unwrap();
    assert!(report.is_empty());
    assert!(loaded.regions.iter().all(|r| r.crossfade_seconds.is_none()));
    // Cargar no toca el libro.
    assert_eq!(std::fs::read_to_string(book_path(&file)).unwrap(), "{ esto no es json");

    let future = r#"{"version": 99, "entries": [], "extra": true}"#;
    std::fs::write(book_path(&file), future).unwrap();
    assert!(read_book(&file).is_none());
    save_song_to_file(&file, &working).unwrap();
    assert_eq!(std::fs::read_to_string(book_path(&file)).unwrap(), future, "no se pisa");
}

#[test]
fn removing_every_crossfade_empties_the_book_so_nothing_comes_back() {
    let file = temp_song_file("empty");
    let mut working = file_song();
    expand_crossfades(&mut working);
    save_song_to_file(&file, &working).unwrap();
    let mut plain = collapse_crossfades(&working);
    plain.regions.iter_mut().for_each(|r| r.crossfade_seconds = None);
    save_song_to_file(&file, &plain).unwrap();
    assert!(read_book(&file).unwrap().entries.is_empty());
    let (_, report) = load_song_from_file_with_recovery(&file).unwrap();
    assert!(report.is_empty());
    // Y una sesión que nunca tuvo crossfades no crea el libro.
    let clean = temp_song_file("clean");
    save_song_to_file(&clean, &plain).unwrap();
    assert!(!book_path(&clean).exists());
    let _ = serialize_song_document(&plain).unwrap();
}

#[test]
fn shape_survives_an_old_version_saving_over_the_session() {
    use libretracks_core::crossfade_shape::{CrossfadeCurve, CrossfadeShape};
    let file = temp_song_file("shape");
    let mut working = file_song();
    expand_crossfades(&mut working);
    let shape = CrossfadeShape::normalized(CrossfadeCurve::Linear, 0.35);
    working.regions[1].crossfade_shape = shape;
    save_song_to_file(&file, &working).unwrap();
    old_version_saves(&file, |_| {});
    let (loaded, report) = load_song_from_file_with_recovery(&file).unwrap();
    assert_eq!(report.recovered.len(), 2);
    let b = loaded.regions.iter().find(|r| r.id == "b").unwrap();
    assert_eq!(b.crossfade_seconds, Some(4.0));
    assert_eq!(b.crossfade_shape, shape);
    let c = loaded.regions.iter().find(|r| r.id == "c").unwrap();
    assert_eq!(c.crossfade_shape, None);
}

#[test]
fn a_book_from_before_the_shape_still_loads() {
    let text = r#"{"version":1,"entries":[{"regionId":"b","seconds":4.0,"prevRegionId":"a","signature":"x"}]}"#;
    let book: CrossfadeBook = serde_json::from_str(text).unwrap();
    assert_eq!(book.entries[0].shape, None);
    assert!(!serde_json::to_string(&book).unwrap().contains("shape"));
}
