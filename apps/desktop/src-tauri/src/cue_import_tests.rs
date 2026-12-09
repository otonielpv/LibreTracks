//! Importar packs de cues (plan `cue-library`, paso 03). Los fixtures son
//! propios y se generan aquí: nunca ficheros de packs comerciales.

use std::fs;
use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;
use libretracks_core::cue_library::{
    Anchor, CueBody, CueItem, MusicalTime, Occurrence, PlacementRule, PortableMidiKind,
    PortableSection,
};
use libretracks_core::MarkerKind;

use super::*;

// --- constructor de Standard MIDI Files -------------------------------------

fn vlq(mut value: u32) -> Vec<u8> {
    let mut bytes = vec![(value & 0x7f) as u8];
    value >>= 7;
    while value > 0 {
        bytes.push(((value & 0x7f) as u8) | 0x80);
        value >>= 7;
    }
    bytes.reverse();
    bytes
}

/// (delta ticks, bytes del mensaje con su estado).
fn track(name: Option<&str>, events: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    if let Some(name) = name {
        body.extend(vlq(0));
        body.extend([0xff, 0x03, name.len() as u8]);
        body.extend(name.as_bytes());
    }
    for (delta, message) in events {
        body.extend(vlq(*delta));
        body.extend(message);
    }
    body.extend(vlq(0));
    body.extend([0xff, 0x2f, 0x00]);
    let mut chunk = b"MTrk".to_vec();
    chunk.extend((body.len() as u32).to_be_bytes());
    chunk.extend(body);
    chunk
}

fn smf(format: u16, division: u16, tracks: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = b"MThd".to_vec();
    bytes.extend(6u32.to_be_bytes());
    bytes.extend(format.to_be_bytes());
    bytes.extend((tracks.len() as u16).to_be_bytes());
    bytes.extend(division.to_be_bytes());
    for track in tracks {
        bytes.extend(track);
    }
    bytes
}

fn note_on(channel: u8, note: u8, velocity: u8) -> Vec<u8> {
    vec![0x90 | channel, note, velocity]
}

fn note_off(channel: u8, note: u8) -> Vec<u8> {
    vec![0x80 | channel, note, 0]
}

fn import_mid(bytes: &[u8]) -> CueImportPreview {
    import_midi_file(bytes, "pack", "pack.mid").expect("import")
}

fn midi_events(item: &CueItem) -> &Vec<libretracks_core::cue_library::PortableMidiEvent> {
    match &item.body {
        CueBody::Midi { events, .. } => events,
        _ => panic!("not a midi item"),
    }
}

fn beats(time: MusicalTime) -> f64 {
    match time {
        MusicalTime::Quarters { count } => count,
        other => panic!("expected beats, got {other:?}"),
    }
}

// --- .mid -------------------------------------------------------------------

#[test]
fn smf_format_0_is_one_item_named_after_the_file() {
    let bytes = smf(
        0,
        480,
        &[track(
            None,
            &[
                (0, note_on(0, 60, 100)),
                (480, note_off(0, 60)),
                (0, vec![0xc0, 5]),
            ],
        )],
    );
    let preview = import_mid(&bytes);
    assert_eq!(preview.items.len(), 1);
    assert!(preview.warnings.is_empty());
    let item = &preview.items[0];
    assert_eq!(item.name, "pack");
    let events = midi_events(item);
    assert_eq!(events.len(), 2);
    let PortableMidiKind::Note { note, velocity, duration } = &events[0].kind else {
        panic!("note first");
    };
    assert_eq!((*note, *velocity), (60, 100));
    assert!((beats(*duration) - 1.0).abs() < 1e-9);
    assert!((beats(events[1].at) - 1.0).abs() < 1e-9);
    assert!(matches!(events[1].kind, PortableMidiKind::ProgramChange { program: 5 }));
    assert!(events.iter().all(|event| event.channel.is_none()), "un canal: se descarta");
}

#[test]
fn smf_format_1_gives_one_item_per_track_and_keeps_channels_only_when_several() {
    let conductor = track(Some("Conductor"), &[(0, vec![0xff, 0x51, 0x03, 0x07, 0xa1, 0x20])]);
    let luces = track(
        Some("Luces"),
        &[
            (0, note_on(0, 60, 100)),
            (480, note_off(0, 60)),
            (0, note_on(1, 62, 90)),
            (960, note_off(1, 62)),
            (0, vec![0xb0, 7, 64]),
        ],
    );
    let single = track(Some("Un canal"), &[(0, note_on(2, 64, 80)), (240, note_off(2, 64))]);
    let preview = import_mid(&smf(1, 480, &[conductor, luces, single]));
    assert_eq!(preview.items.len(), 2, "la pista de tempo no es un item");
    assert_eq!(preview.items[0].name, "Luces");
    assert_eq!(preview.items[1].name, "Un canal");

    let events = midi_events(&preview.items[0]);
    assert_eq!(events[0].channel, Some(1));
    assert_eq!(events[1].channel, Some(2));
    assert_eq!(events[2].channel, Some(1), "el CC va al canal 1");
    let PortableMidiKind::Note { duration, .. } = &events[0].kind else { panic!() };
    assert!((beats(*duration) - 1.0).abs() < 1e-9);
    let PortableMidiKind::Note { duration, .. } = &events[1].kind else { panic!() };
    assert!((beats(*duration) - 2.0).abs() < 1e-9);
    assert!((beats(events[1].at) - 1.0).abs() < 1e-9);

    let single_events = midi_events(&preview.items[1]);
    assert!(single_events[0].channel.is_none());
    let PortableMidiKind::Note { duration, .. } = &single_events[0].kind else { panic!() };
    assert!((beats(*duration) - 0.5).abs() < 1e-9);
}

#[test]
fn smf_with_sysex_imports_the_rest_and_counts_what_it_skipped() {
    let bytes = smf(
        0,
        96,
        &[track(
            None,
            &[
                (0, vec![0xf0, 0x03, 0x7e, 0x7f, 0xf7]),
                (0, note_on(0, 60, 100)),
                (48, vec![0xf0, 0x02, 0x01, 0xf7]),
                (48, note_off(0, 60)),
                (0, vec![0xe0, 0, 64]),
            ],
        )],
    );
    let preview = import_mid(&bytes);
    assert_eq!(preview.items.len(), 1);
    assert_eq!(midi_events(&preview.items[0]).len(), 1);
    let sysex = preview.warnings.iter().find(|w| w.code == "sysexSkipped").expect("aviso");
    assert_eq!(sysex.count, 2);
    let other = preview.warnings.iter().find(|w| w.code == "unsupportedMessages").expect("aviso");
    assert_eq!(other.count, 1, "el pitch bend se cuenta aparte");
}

#[test]
fn smf_running_status_and_note_on_zero_velocity_close_notes() {
    // Estado de ejecución: el segundo mensaje no repite 0x90.
    let bytes = smf(
        0,
        480,
        &[track(
            None,
            &[
                (0, vec![0x90, 60, 100]),
                (240, vec![60, 0]),
                (0, vec![64, 100]),
                (480, vec![64, 0]),
            ],
        )],
    );
    let events_preview = import_mid(&bytes);
    let events = midi_events(&events_preview.items[0]);
    assert_eq!(events.len(), 2);
    let durations: Vec<f64> = events
        .iter()
        .map(|event| match &event.kind {
            PortableMidiKind::Note { duration, .. } => beats(*duration),
            _ => panic!(),
        })
        .collect();
    assert!((durations[0] - 0.5).abs() < 1e-9 && (durations[1] - 1.0).abs() < 1e-9);
    assert!((beats(events[1].at) - 0.5).abs() < 1e-9);
}

#[test]
fn smpte_division_becomes_seconds_and_garbage_is_an_error() {
    // -25 fps (0xE7), 40 ticks por fotograma = 1000 ticks por segundo.
    let division = 0xE728u16;
    let bytes = smf(0, division, &[track(None, &[(0, note_on(0, 60, 100)), (500, note_off(0, 60))])]);
    let preview = import_mid(&bytes);
    let CueBody::Midi { events, .. } = &preview.items[0].body else { panic!() };
    let PortableMidiKind::Note { duration, .. } = &events[0].kind else { panic!() };
    assert!(matches!(duration, MusicalTime::Seconds { seconds } if (*seconds - 0.5).abs() < 1e-9));

    assert!(import_midi_file(b"not a midi file at all", "x", "x.mid").is_err());
    assert!(import_midi_file(&bytes[..10], "x", "x.mid").is_err());
}

// --- Ableton ----------------------------------------------------------------

fn midi_clip_xml(name: &str, start: f64, length: f64, key: u8, program: Option<u8>) -> String {
    let program = program.map_or(String::new(), |p| format!("<ProgramChange Value=\"{p}\" />"));
    let notes = if program.is_empty() {
        format!(
            "<Notes><KeyTracks><KeyTrack Id=\"0\"><Notes>\
             <MidiNoteEvent Time=\"0\" Duration=\"0.5\" Velocity=\"100\" IsEnabled=\"true\" />\
             </Notes><MidiKey Value=\"{key}\" /></KeyTrack></KeyTracks></Notes>"
        )
    } else {
        String::new()
    };
    format!(
        "<MidiClip Id=\"0\" Time=\"{start}\"><CurrentStart Value=\"{start}\" />\
         <CurrentEnd Value=\"{}\" /><Name Value=\"{name}\" />{program}{notes}</MidiClip>",
        start + length
    )
}

fn midi_track_xml(name: &str, clips: &[String]) -> String {
    format!(
        "<MidiTrack Id=\"1\"><Name><EffectiveName Value=\"{name}\" /><UserName Value=\"{name}\" /></Name>\
         <DeviceChain><MidiOutputRouting><Target Value=\"MidiOut/External/abc/Ch3\" />\
         <UpperDisplayString Value=\"loopMIDI Port\" /><LowerDisplayString Value=\"Ch. 3\" /></MidiOutputRouting>\
         <MainSequencer><ClipTimeable><ArrangerAutomation><Events>{}</Events></ArrangerAutomation></ClipTimeable>\
         </MainSequencer></DeviceChain></MidiTrack>",
        clips.concat()
    )
}

fn als(tracks: &[String], locators: &[(&str, f64)], extra: &str) -> String {
    let locators: String = locators
        .iter()
        .map(|(name, time)| format!("<Locator><Name Value=\"{name}\"/><Time Value=\"{time}\"/></Locator>"))
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Ableton><LiveSet><Tracks>{}</Tracks>{extra}\
         <Locators><Locators>{locators}</Locators></Locators>\
         <MasterTrack><DeviceChain><Mixer><Tempo><Manual Value=\"120\" /></Tempo></Mixer></DeviceChain></MasterTrack>\
         </LiveSet></Ableton>",
        tracks.concat()
    )
}

fn write_gz(path: &std::path::Path, xml: &str) {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(xml.as_bytes()).unwrap();
    fs::write(path, encoder.finish().unwrap()).unwrap();
}

#[test]
fn alc_is_one_item_with_the_events_of_the_clip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Siguiente.alc");
    let xml = format!(
        "<?xml version=\"1.0\"?><Ableton>{}</Ableton>",
        midi_clip_xml("Siguiente diapositiva", 0.0, 4.0, 72, None)
    );
    write_gz(&path, &xml);

    let preview = read_cue_file(&path).expect("alc");
    assert_eq!(preview.items.len(), 1);
    assert!(preview.rules.is_empty());
    let item = &preview.items[0];
    assert_eq!(item.name, "Siguiente diapositiva");
    let events = midi_events(item);
    assert_eq!(events.len(), 1);
    let PortableMidiKind::Note { note, velocity, duration } = &events[0].kind else { panic!() };
    assert_eq!((*note, *velocity), (72, 100));
    assert!((beats(*duration) - 0.5).abs() < 1e-9);
    assert!(events[0].channel.is_none());
}

#[test]
fn als_gives_items_per_clip_fuses_equal_ones_and_deduces_rules_from_locators() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pack.als");
    let propresenter = midi_track_xml(
        "ProPresenter",
        &[
            midi_clip_xml("Intro", 0.0, 4.0, 60, None),
            midi_clip_xml("Verso", 16.0, 4.0, 61, None),
            // Mismos eventos en los dos coros: un item, una regla `All`.
            midi_clip_xml("Coro", 32.0, 4.0, 62, None),
            midi_clip_xml("Coro", 48.0, 4.0, 62, None),
        ],
    );
    let luces = midi_track_xml(
        "Luces",
        &[
            midi_clip_xml("Escena 1", 0.0, 2.0, 0, Some(3)),
            // Distintos en cada coro: una regla Nth por coro.
            midi_clip_xml("Foco A", 32.0, 2.0, 70, None),
            midi_clip_xml("Foco B", 48.0, 2.0, 71, None),
            // Lejos de cualquier locator: item sin regla.
            midi_clip_xml("Suelto", 40.0, 2.0, 75, None),
        ],
    );
    // Un clip de Session View: se omite y se avisa.
    let session = "<ClipSlotList><ClipSlot><ClipSlot><Value><MidiClip Id=\"9\" Time=\"0\">\
                   <CurrentStart Value=\"0\" /><CurrentEnd Value=\"4\" /></MidiClip></Value></ClipSlot></ClipSlot></ClipSlotList>";
    let xml = als(
        &[propresenter, luces],
        &[("Intro", 0.0), ("Verse 1", 16.0), ("Chorus", 32.0), ("Chorus", 48.0)],
        session,
    );
    write_gz(&path, &xml);

    let preview = read_cue_file(&path).expect("als");
    let names: Vec<&str> = preview.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(
        names,
        ["Intro", "Escena 1", "Verso", "Coro", "Foco A", "Suelto", "Foco B"],
        "orden por posición; los dos coros iguales son un solo item"
    );
    let item = |name: &str| preview.items.iter().find(|i| i.name == name).unwrap();
    assert_eq!(item("Intro").group, "ProPresenter");
    let destination = item("Foco A").destination.as_ref().unwrap();
    assert_eq!(destination.track_name, "Luces");
    assert_eq!(destination.port.as_deref(), Some("loopMIDI Port"));
    assert_eq!(destination.channel, Some(3));

    let section = |kind, variant| PortableSection { kind, variant };
    let rules_of = |name: &str| -> Vec<&PlacementRule> {
        let id = &item(name).id;
        preview.rules.iter().filter(|rule| rule.item_ids.contains(id)).collect()
    };
    let anchor = |name: &str| rules_of(name).into_iter().map(|r| r.anchor.clone()).collect::<Vec<_>>();
    assert_eq!(
        anchor("Intro"),
        vec![Anchor::Section { section: section(MarkerKind::Intro, None), occurrence: Occurrence::Nth { n: 1 } }]
    );
    assert_eq!(
        anchor("Verso"),
        vec![Anchor::Section { section: section(MarkerKind::Verse, Some(1)), occurrence: Occurrence::Nth { n: 1 } }]
    );
    // Los dos coros con el mismo item: una sola regla `All`.
    assert_eq!(
        anchor("Coro"),
        vec![Anchor::Section { section: section(MarkerKind::Chorus, None), occurrence: Occurrence::All }]
    );
    assert_eq!(
        anchor("Foco A"),
        vec![Anchor::Section { section: section(MarkerKind::Chorus, None), occurrence: Occurrence::Nth { n: 1 } }]
    );
    assert_eq!(
        anchor("Foco B"),
        vec![Anchor::Section { section: section(MarkerKind::Chorus, None), occurrence: Occurrence::Nth { n: 2 } }]
    );
    assert!(rules_of("Suelto").is_empty());
    assert_eq!(rules_of("Escena 1").len(), 1);
    assert!(rules_of("Intro")[0].offset == MusicalTime::Quarters { count: 0.0 });

    let skipped = preview.warnings.iter().find(|w| w.code == "sessionClipsSkipped").expect("aviso");
    assert_eq!(skipped.count, 1);
    // Ningún id de la sesión en lo que se importa (D4): los ids son nuevos.
    assert!(preview.items.iter().all(|item| item.id.starts_with("item-")));
}

#[test]
fn a_locator_without_a_known_section_becomes_section_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pack.als");
    let xml = als(
        &[midi_track_xml("Luces", &[midi_clip_xml("Flash", 8.0, 2.0, 70, None)])],
        &[("Apagón", 8.0)],
        "",
    );
    write_gz(&path, &xml);
    let preview = read_cue_file(&path).expect("als");
    assert_eq!(preview.rules.len(), 1);
    assert_eq!(preview.rules[0].anchor, Anchor::SectionText { text: "apagón".into() });
}

#[test]
fn alp_and_unknown_formats_are_clear_errors_and_one_bad_file_does_not_sink_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let alp = dir.path().join("pack.alp");
    fs::write(&alp, b"cerrado").unwrap();
    let error = read_cue_file(&alp).unwrap_err();
    assert!(error.contains(".alp") && error.contains("Ableton"), "{error}");
    assert!(read_cue_file(&dir.path().join("x.wav")).unwrap_err().contains(".wav"));

    let good = dir.path().join("ok.mid");
    fs::write(&good, smf(0, 480, &[track(None, &[(0, note_on(0, 60, 100)), (480, note_off(0, 60))])])).unwrap();
    let paths = vec![alp.to_string_lossy().to_string(), good.to_string_lossy().to_string()];
    let preview = read_cue_files(&paths).expect("one file worked");
    assert_eq!(preview.items.len(), 1);
    let failed = preview.warnings.iter().find(|w| w.code == "fileError").expect("aviso");
    assert_eq!(failed.file, "pack.alp");

    assert!(read_cue_files(&[alp.to_string_lossy().to_string()]).is_err());
}

#[test]
fn item_helper_types_are_what_the_panel_expects() {
    // La vista previa viaja a la interfaz en camelCase.
    let preview = CueImportPreview {
        warnings: vec![warning("sysexSkipped", "a.mid", 2, "")],
        ..CueImportPreview::default()
    };
    let json = serde_json::to_value(&preview).unwrap();
    assert_eq!(json["warnings"][0]["code"], "sysexSkipped");
    assert_eq!(json["warnings"][0]["count"], 2);
    assert!(json["items"].as_array().unwrap().is_empty());
}

#[test]
fn ltcues_round_trip_keeps_items_and_rules_with_fresh_ids() {
    let mut pack = libretracks_core::cue_library::CuePack::new("p1", "Mi pack");
    let item = import_midi_file(
        &smf(0, 480, &[track(None, &[(0, note_on(0, 60, 100)), (480, note_off(0, 60))])]),
        "n",
        "n.mid",
    )
    .unwrap()
    .items
    .remove(0);
    let old_id = item.id.clone();
    pack.rules.push(PlacementRule {
        id: "r1".into(),
        item_ids: vec![old_id.clone()],
        anchor: Anchor::SongStart,
        offset: MusicalTime::Quarters { count: 2.0 },
    });
    pack.items.push(item);
    let bytes = serde_json::to_vec(&pack).unwrap();
    let preview = import_ltcues(&bytes, "p.ltcues").unwrap();
    assert_eq!(preview.items.len(), 1);
    assert_eq!(preview.pack_name.as_deref(), Some("Mi pack"));
    assert_ne!(preview.items[0].id, old_id, "los ids se renuevan");
    assert_eq!(preview.rules[0].item_ids, vec![preview.items[0].id.clone()]);
    assert!(preview.warnings.is_empty());
}

#[test]
fn ltcues_unknown_action_is_skipped_with_a_warning_and_newer_version_still_reads() {
    let json = serde_json::json!({
        "format": "libretracks-cues",
        "version": 99,
        "name": "Futuro",
        "items": [{
            "id": "a", "name": "X", "group": "",
            "body": { "type": "automation", "actions": [
                { "type": "setTrackMute", "track": { "name": "Bajo", "kind": "audio" }, "muted": true },
                { "type": "teleport", "where": "moon" }
            ]}
        }],
        "rules": []
    });
    let preview = import_ltcues(json.to_string().as_bytes(), "f.ltcues").unwrap();
    let CueBody::Automation { actions, .. } = &preview.items[0].body else { panic!("automation") };
    assert_eq!(actions.len(), 1);
    assert!(preview.warnings.iter().any(|w| w.code == "newerVersion" && w.count == 99));
    assert!(preview.warnings.iter().any(|w| w.code == "unknownActionsSkipped" && w.count == 1));
    assert!(import_ltcues(b"{\"format\":\"otro\"}", "z.ltcues").is_err());
}
