//! Reglas por sección (plan `cue-library`, paso 06): preview, aplicar a varias
//! canciones, reaplicar sin duplicar ni pisar lo editado a mano, y sacar un
//! pack de una canción montada.

use libretracks_core::cue_library::{
    Anchor, CueBody, CueItem, CuePack, MidiDestination, MusicalTime, Occurrence, PlacementRule,
    PortableAction, PortableMidiEvent, PortableMidiKind, PortableSection, TrackRef,
};
use libretracks_core::{MarkerKind, MidiClip, MidiEvent, MidiEventKind, Song, Track, TrackKind};

use super::cue_place::AssignmentKind;
use super::song_structure::tests::{base_song, marker, region, session_with};
use crate::audio::engine::AudioController;
use crate::state::DesktopSession;

fn track(id: &str, name: &str, kind: TrackKind) -> Track {
    Track {
        eq: None,
        id: id.into(),
        name: name.into(),
        kind,
        parent_track_id: None,
        volume: 1.0,
        pan: 0.0,
        muted: false,
        solo: false,
        transpose_enabled: true,
        audio_to: "master".into(),
        channel_mode: Default::default(),
        color: None,
        auto_created: false,
        midi_port: None,
        midi_channel: 1,
        midi_enabled: true,
        collapsed: false,
        height_offset: None,
        match_aliases: Vec::new(),
        guide: None,
        song_region_id: None,
    }
}

fn chorus(id: &str, at: f64) -> libretracks_core::Marker {
    let mut m = marker(id, at, MarkerKind::Chorus);
    m.name = "Coro".into();
    m
}

/// r1 [0,60) con 3 coros, r2 [60,120) con 2, r3 [120,180) sin ninguno.
fn three_songs(bpm: f64) -> Song {
    let mut song = base_song();
    song.bpm = bpm;
    song.tempo_markers.clear();
    song.duration_seconds = 180.0;
    song.regions = vec![region("r1", 0.0, 60.0), region("r2", 60.0, 120.0), region("r3", 120.0, 180.0)];
    song.tracks = vec![track("luces", "Luces", TrackKind::Midi), track("click", "Click", TrackKind::Audio)];
    song.clips.clear();
    song.midi_clips.clear();
    song.section_markers = vec![
        chorus("c1a", 10.0),
        chorus("c1b", 30.0),
        chorus("c1c", 50.0),
        chorus("c2a", 70.0),
        chorus("c2b", 90.0),
        marker("v3", 130.0, MarkerKind::Verse),
    ];
    song
}

fn midi_item(id: &str, name: &str, program: u8) -> CueItem {
    CueItem {
        id: id.into(),
        name: name.into(),
        group: String::new(),
        color: None,
        body: CueBody::Midi {
            events: vec![PortableMidiEvent {
                at: MusicalTime::Quarters { count: 0.0 },
                channel: None,
                kind: PortableMidiKind::ProgramChange { program },
            }],
            lead: None,
        },
        destination: Some(MidiDestination { track_name: "Luces".into(), port: None, channel: None }),
    }
}

fn chorus_rule(rule_id: &str, items: &[&str]) -> PlacementRule {
    PlacementRule {
        id: rule_id.into(),
        item_ids: items.iter().map(|id| id.to_string()).collect(),
        anchor: Anchor::Section {
            section: PortableSection { kind: MarkerKind::Chorus, variant: None },
            occurrence: Occurrence::All,
        },
        offset: MusicalTime::zero(),
    }
}

fn pack_with(items: Vec<CueItem>, rules: Vec<PlacementRule>) -> CuePack {
    let mut pack = CuePack::new("pack-1", "Coros");
    pack.items = items;
    pack.rules = rules;
    pack
}

fn regions(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

fn clips(session: &DesktopSession) -> Vec<MidiClip> {
    session.engine.song().expect("canción").midi_clips.clone()
}

fn program_of(clip: &MidiClip) -> u8 {
    match &clip.events[0].kind {
        MidiEventKind::ProgramChange { program } => *program,
        other => panic!("{other:?}"),
    }
}

fn session() -> (DesktopSession, AudioController) {
    (session_with(three_songs(120.0), Vec::new()), AudioController::default())
}

/// C1: Coro/All a 3 canciones con 3, 2 y 0 coros = 5 clips, y la tercera se
/// informa sin tocarla.
#[test]
fn applying_a_chorus_pack_to_three_songs_places_five_and_reports_the_empty_one() {
    let (mut session, audio) = session();
    let pack = pack_with(vec![midi_item("i", "Siguiente", 1)], vec![chorus_rule("r", &["i"])]);
    let result = session
        .apply_cue_pack(&pack, &regions(&["r1", "r2", "r3"]), &[], None, None, &audio)
        .expect("aplicar");
    assert_eq!(result.outcome.midi_clips_placed, 5);
    assert_eq!(clips(&session).len(), 5);
    assert_eq!(result.songs_without_match.len(), 1);
    assert_eq!(result.songs_without_match[0].region_id, "r3");
    let starts: Vec<f64> = clips(&session).iter().map(|c| c.timeline_start_seconds).collect();
    assert_eq!(starts, vec![10.0, 30.0, 50.0, 70.0, 90.0]);
}

/// C2: aplicar dos veces no duplica.
#[test]
fn applying_twice_does_not_duplicate() {
    let (mut session, audio) = session();
    let pack = pack_with(vec![midi_item("i", "Siguiente", 1)], vec![chorus_rule("r", &["i"])]);
    session.apply_cue_pack(&pack, &regions(&["r1", "r2"]), &[], None, None, &audio).expect("1");
    let first: Vec<_> = clips(&session).iter().map(|c| c.id.clone()).collect();
    let result = session.apply_cue_pack(&pack, &regions(&["r1", "r2"]), &[], None, None, &audio).expect("2");
    assert_eq!(clips(&session).len(), 5, "mismo número");
    assert_eq!(result.replaced, 5);
    let second: Vec<_> = clips(&session).iter().map(|c| c.id.clone()).collect();
    assert!(first.iter().all(|id| !second.contains(id)), "sin restos del primero");
}

/// C3: lo editado a mano se queda y los demás se sustituyen.
#[test]
fn a_hand_edited_clip_survives_a_reapply() {
    let (mut session, audio) = session();
    let pack = pack_with(vec![midi_item("i", "Siguiente", 1)], vec![chorus_rule("r", &["i"])]);
    session.apply_cue_pack(&pack, &regions(&["r1", "r2"]), &[], None, None, &audio).expect("1");
    let mut edited = clips(&session).into_iter().find(|c| c.timeline_start_seconds == 30.0).unwrap();
    let edited_id = edited.id.clone();
    edited.events[0].kind = MidiEventKind::ProgramChange { program: 99 };
    // `upsert` espera tiempo de vista: aquí vista y fuente coinciden (sin warp).
    session.upsert_midi_clip(edited, &audio).expect("editar a mano");

    let before_others: Vec<_> = clips(&session)
        .iter()
        .filter(|c| c.id != edited_id)
        .map(|c| c.id.clone())
        .collect();
    let result = session.apply_cue_pack(&pack, &regions(&["r1", "r2"]), &[], None, None, &audio).expect("2");
    let after = clips(&session);
    assert_eq!(after.len(), 5, "el hueco editado no se rellena otra vez");
    assert_eq!(result.kept, 1);
    assert_eq!(result.replaced, 4);
    let kept = after.iter().find(|c| c.id == edited_id).expect("el editado sigue");
    assert_eq!(program_of(kept), 99, "igual que lo dejó la persona");
    assert!(before_others.iter().all(|id| after.iter().all(|c| &c.id != id)), "los demás, nuevos");
}

fn mute_item(id: &str, track_name: &str) -> CueItem {
    CueItem {
        id: id.into(),
        name: format!("Mute {track_name}"),
        group: String::new(),
        color: None,
        body: CueBody::Automation {
            actions: vec![PortableAction::SetTrackMute {
                track: TrackRef { name: track_name.into(), kind: TrackKind::Audio, aliases: Vec::new() },
                muted: true,
            }],
            max_runs: None,
            lead: None,
        },
        destination: None,
    }
}

/// C4: una pista que falta en todas las canciones es **una** pregunta.
#[test]
fn a_track_missing_everywhere_is_one_unresolved_entry() {
    let (session, _audio) = session();
    let pack = pack_with(vec![mute_item("m", "Metrónomo")], vec![chorus_rule("r", &["m"])]);
    let preview = session.preview_cue_pack(&pack, &regions(&["r1", "r2", "r3"]), None).expect("preview");
    assert_eq!(preview.unresolved.len(), 1, "{:?}", preview.unresolved);
    assert_eq!(preview.unresolved[0].kind, AssignmentKind::Track);
    assert_eq!(preview.unresolved[0].name, "Metrónomo");
    assert_eq!(preview.unresolved[0].songs, 2, "r1 y r2; r3 no tiene coros");
    assert_eq!(preview.songs.iter().filter(|s| s.no_match).count(), 1);
    assert_eq!(preview.songs[0].to_place.len(), 3);
    assert_eq!(preview.songs[1].to_place.len(), 2);
}

/// C5: aplicar a 3 canciones es un solo deshacer.
#[test]
fn applying_to_three_songs_is_one_undo_step() {
    let (mut session, audio) = session();
    let pack = pack_with(
        vec![midi_item("i", "Siguiente", 1), mute_item("m", "Click")],
        vec![chorus_rule("r", &["i", "m"])],
    );
    let undo_before = session.undo_stack.len();
    let result = session
        .apply_cue_pack(&pack, &regions(&["r1", "r2", "r3"]), &[], None, None, &audio)
        .expect("aplicar");
    assert_eq!(result.outcome.midi_clips_placed, 5);
    assert_eq!(result.outcome.cues_placed, 5);
    assert_eq!(session.undo_stack.len(), undo_before + 1);
    session.undo_action(&audio).expect("deshacer");
    assert!(clips(&session).is_empty());
    assert!(session.automation.cues.is_empty());
}

/// Sin asignar, aplicar no cambia nada (ni sustituye).
#[test]
fn an_unresolved_reference_blocks_the_whole_apply() {
    let (mut session, audio) = session();
    let pack = pack_with(
        vec![midi_item("i", "Siguiente", 1), mute_item("m", "Metrónomo")],
        vec![chorus_rule("r", &["i", "m"])],
    );
    let result = session.apply_cue_pack(&pack, &regions(&["r1", "r2"]), &[], None, None, &audio).expect("pedir");
    assert!(!result.outcome.needs_assignment.is_empty());
    assert!(clips(&session).is_empty());
    assert!(session.automation.cues.is_empty());
}

/// C7: capturar la canción A y aplicar en la B (mismas marcas, otro tempo): los
/// clips caen en las mismas marcas y conservan su duración en negras.
#[test]
fn capturing_a_song_and_applying_it_to_another_tempo_keeps_marks_and_quarters() {
    let (mut a, audio) = (session_with(three_songs(120.0), Vec::new()), AudioController::default());
    // Una nota de 1 s (= 2 negras a 120) en cada coro de la primera canción.
    let mut song = a.engine.song().cloned().unwrap();
    for (index, at) in [10.0, 30.0, 50.0].into_iter().enumerate() {
        song.midi_clips.push(MidiClip {
            origin: None,
            lead: None,
            id: format!("a{index}"),
            track_id: "luces".into(),
            timeline_start_seconds: at,
            name: "Nota".into(),
            events: vec![MidiEvent {
                id: format!("e{index}"),
                at_seconds: 0.0,
                channel: None,
                kind: MidiEventKind::Note { note: 60, velocity: 100, duration_seconds: 1.0 },
            }],
            color: None,
        });
    }
    a.persist_song_update(song, &audio, crate::state::AudioChangeImpact::MixerOnly, false).expect("clips");
    let pack = a.capture_cue_pack("r1", None, None).expect("capturar");
    assert_eq!(pack.items.len(), 1, "los tres clips iguales son un solo item");
    assert_eq!(pack.rules.len(), 1);
    assert!(matches!(
        pack.rules[0].anchor,
        Anchor::Section { occurrence: Occurrence::All, .. }
    ));

    let (mut b, audio_b) = (session_with(three_songs(60.0), Vec::new()), AudioController::default());
    b.apply_cue_pack(&pack, &regions(&["r1"]), &[], None, None, &audio_b).expect("aplicar en B");
    let placed = clips(&b);
    let starts: Vec<f64> = placed.iter().map(|c| c.timeline_start_seconds).collect();
    assert_eq!(starts, vec![10.0, 30.0, 50.0], "en las mismas marcas");
    for clip in &placed {
        let MidiEventKind::Note { duration_seconds, .. } = clip.events[0].kind else { panic!() };
        // A 60 BPM una negra dura 1 s: 2 negras = 2 s.
        assert!((duration_seconds - 2.0).abs() < 1e-9, "{duration_seconds}");
    }
}

/// Elegir la pista MIDI al aplicar: todos los clips van a ella y no se crea
/// la pista "Luces" del destino.
#[test]
fn applying_with_a_chosen_midi_track_sends_every_clip_there() {
    let mut song = three_songs(120.0);
    song.tracks.push(track("mi_pista", "Mi pista", TrackKind::Midi));
    let mut session = session_with(song, Vec::new());
    let audio = AudioController::default();
    let pack = pack_with(vec![midi_item("i", "Siguiente", 1)], vec![chorus_rule("r", &["i"])]);
    let result = session
        .apply_cue_pack(&pack, &regions(&["r1", "r2"]), &[], None, Some("mi_pista"), &audio)
        .expect("aplicar");
    assert_eq!(result.outcome.midi_clips_placed, 5);
    assert!(result.outcome.tracks_created.is_empty(), "no crea la pista del destino");
    assert!(clips(&session).iter().all(|c| c.track_id == "mi_pista"));
}
