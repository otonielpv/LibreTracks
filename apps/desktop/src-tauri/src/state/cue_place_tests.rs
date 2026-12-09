//! Colocar elementos MIDI de la biblioteca (plan `cue-library`, paso 04): un
//! solo paso de deshacer, pista por nombre o creada, tiempo de vista y
//! `origin` que se pierde al editar a mano.

use libretracks_core::cue_library::{
    CueBody, CueItem, CueOrigin, MidiDestination, MusicalTime, PortableMidiEvent, PortableMidiKind,
};
use libretracks_core::{
    MidiClip, MidiEvent, MidiEventKind, Song, Track, TrackKind,
};

use super::song_structure::tests::{
    arrangement, base_cues, base_song, captured, marker, song_of,
};
use super::cue_place::{AssignmentKind, CueAssignment, CuePlacementRequest};
use libretracks_core::cue_library::{
    MarkerRef, PadRef, PortableAction, PortableJumpTarget, PortableSection, SceneRef, TrackRef,
};
use libretracks_core::mix_scene::MixScene;
use crate::audio::engine::AudioController;
use crate::state::DesktopSession;

fn midi_track(id: &str, name: &str) -> Track {
    Track {
        eq: None,
        id: id.into(),
        name: name.into(),
        kind: TrackKind::Midi,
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

fn item(id: &str, destination: Option<&str>) -> CueItem {
    CueItem {
        id: id.into(),
        name: format!("Item {id}"),
        group: String::new(),
        color: None,
        body: CueBody::Midi {
            events: vec![PortableMidiEvent {
                at: MusicalTime::Quarters { count: 0.0 },
                channel: None,
                kind: PortableMidiKind::ProgramChange { program: 5 },
            }],
            lead: None,
        },
        destination: destination.map(|name| MidiDestination {
            track_name: name.into(),
            port: Some("ProPresenter Port".into()),
            channel: Some(7),
        }),
    }
}

fn request(item: CueItem, at: f64) -> CuePlacementRequest {
    CuePlacementRequest {
        item,
        at_seconds: at,
        pack_id: Some("pack-1".into()),
        rule_id: None,
    }
}

fn session_with_midi_track(name: Option<&str>) -> (DesktopSession, AudioController) {
    let mut song = base_song();
    if let Some(name) = name {
        song.tracks.push(midi_track("luces", name));
    }
    captured(song, base_cues())
}

/// C1: tres items en una pista = tres clips; un deshacer los quita todos y
/// rehacer los devuelve.
#[test]
fn a_batch_of_three_is_one_undo_step() {
    let (mut session, audio) = session_with_midi_track(Some("ProPresenter"));
    let before = song_of(&session).midi_clips.len();
    let (_, outcome) = session
        .place_cue_items(
            &[
                request(item("a", Some("ProPresenter")), 10.0),
                request(item("b", Some("ProPresenter")), 12.0),
                request(item("c", Some("ProPresenter")), 14.0),
            ],
            None,
            &[],
            None,
            &audio,
        )
        .expect("colocar");
    assert_eq!(outcome.midi_clips_placed, 3);
    assert_eq!(song_of(&session).midi_clips.len(), before + 3);

    session.undo_action(&audio).expect("deshacer");
    assert_eq!(song_of(&session).midi_clips.len(), before, "un solo deshacer los quita");
    session.redo_action(&audio).expect("rehacer");
    assert_eq!(song_of(&session).midi_clips.len(), before + 3);
}

/// C2: `Auto` con la pista existente la usa; sin ella crea una MIDI con el
/// nombre, puerto y canal del destino.
#[test]
fn auto_uses_the_named_track_or_creates_it() {
    let (mut session, audio) = session_with_midi_track(Some("ProPresenter"));
    let tracks_before = song_of(&session).tracks.len();
    let (_, outcome) = session
        .place_cue_items(&[request(item("a", Some("ProPresenter")), 10.0)], None, &[], None, &audio)
        .expect("colocar");
    assert!(outcome.tracks_created.is_empty());
    let song = song_of(&session);
    assert_eq!(song.tracks.len(), tracks_before);
    assert_eq!(song.midi_clips.last().map(|c| c.track_id.as_str()), Some("luces"));

    let (mut session, audio) = session_with_midi_track(None);
    let tracks_before = song_of(&session).tracks.len();
    let (_, outcome) = session
        .place_cue_items(&[request(item("a", Some("ProPresenter")), 10.0)], None, &[], None, &audio)
        .expect("colocar y crear");
    assert_eq!(outcome.tracks_created.len(), 1);
    let song = song_of(&session);
    assert_eq!(song.tracks.len(), tracks_before + 1);
    let created = song.tracks.iter().find(|t| t.id == outcome.tracks_created[0]).unwrap();
    assert_eq!(created.kind, TrackKind::Midi);
    assert_eq!(created.name, "ProPresenter");
    assert_eq!(created.midi_port.as_deref(), Some("ProPresenter Port"));
    assert_eq!(created.midi_channel, 7);
    assert!(song.midi_clips.iter().any(|c| c.track_id == created.id));
    // Crear la pista y colocar el clip es un solo paso.
    session.undo_action(&audio).expect("deshacer");
    let song = song_of(&session);
    assert_eq!(song.tracks.len(), tracks_before);
    assert!(song.midi_clips.is_empty());
}

/// Un carril concreto manda sobre el nombre del destino.
#[test]
fn a_target_track_wins_over_the_destination_name() {
    let (mut session, audio) = session_with_midi_track(Some("Otra"));
    session
        .place_cue_items(&[request(item("a", Some("ProPresenter")), 10.0)], Some("luces"), &[], None, &audio)
        .expect("colocar");
    let song = song_of(&session);
    assert_eq!(song.tracks.len(), base_song().tracks.len() + 1, "no crea pista");
    assert_eq!(song.midi_clips[0].track_id, "luces");
}

fn warped() -> Song {
    let mut song = base_song();
    song.tracks.push(midi_track("luces", "Luces"));
    for region in song.regions.iter_mut() {
        region.warp_enabled = true;
        region.warp_source_bpm = Some(song.bpm / 2.0);
    }
    song
}

/// C3: en una región con warp el clip cae donde se soltó en vista.
#[test]
fn placing_in_a_warped_region_lands_where_it_was_dropped() {
    let (mut placed, audio) = captured(warped(), base_cues());
    let (mut manual, _) = captured(warped(), base_cues());
    placed
        .place_cue_items(&[request(item("a", Some("Luces")), 20.0)], None, &[], None, &audio)
        .expect("colocar");
    let mut clip = midi_clip_at("manual", "luces", 20.0);
    clip.name = "Item a".into();
    manual.upsert_midi_clip(clip, &audio).expect("a mano");

    let by_place = song_of(&placed).midi_clips.last().unwrap().timeline_start_seconds;
    let by_hand = song_of(&manual).midi_clips.last().unwrap().timeline_start_seconds;
    assert!((by_place - by_hand).abs() < 1e-9, "{by_place} vs {by_hand}");
    assert!((by_place - 20.0).abs() > 0.5, "el warp hace que vista y fuente difieran");
}

fn midi_clip_at(id: &str, track: &str, at: f64) -> MidiClip {
    MidiClip {
        origin: None,
        lead: None,
        id: id.into(),
        track_id: track.into(),
        timeline_start_seconds: at,
        name: "Item a".into(),
        events: vec![MidiEvent {
            id: "e".into(),
            at_seconds: 0.0,
            channel: None,
            kind: MidiEventKind::ProgramChange { program: 5 },
        }],
        color: None,
    }
}

/// C4: con un arreglo aplicado el clip queda donde cae, igual que crearlo a
/// mano ahí.
#[test]
fn placing_in_an_applied_arrangement_matches_creating_the_clip_by_hand() {
    let build = || {
        let mut song = base_song();
        song.tracks.push(midi_track("luces", "Luces"));
        let (mut session, audio) = captured(song, base_cues());
        session
            .save_song_arrangement("r2", arrangement("largo", &["a", "b", "b", "c"]), true, &audio)
            .expect("aplicar");
        (session, audio)
    };
    let (mut placed, audio) = build();
    let (mut manual, _) = build();
    placed
        .place_cue_items(&[request(item("a", Some("Luces")), 40.0)], None, &[], None, &audio)
        .expect("colocar");
    manual.upsert_midi_clip(midi_clip_at("manual", "luces", 40.0), &audio).expect("a mano");

    let key = |song: &Song| {
        song.midi_clips
            .iter()
            .map(|c| {
                let events: Vec<_> =
                    c.events.iter().map(|e| (e.at_seconds, e.channel, e.kind.clone())).collect();
                (c.track_id.clone(), c.timeline_start_seconds, events)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(key(&song_of(&placed)), key(&song_of(&manual)));
    assert_eq!(song_of(&placed).midi_clips.len(), 1);
}

fn placed_with_origin() -> (DesktopSession, AudioController, String) {
    let (mut session, audio) = session_with_midi_track(Some("Luces"));
    session
        .place_cue_items(&[request(item("a", Some("Luces")), 10.0)], None, &[], None, &audio)
        .expect("colocar");
    let clip = song_of(&session).midi_clips[0].clone();
    assert_eq!(
        clip.origin,
        Some(CueOrigin { item_id: "a".into(), pack_id: Some("pack-1".into()), rule_id: None })
    );
    (session, audio, clip.id)
}

/// C5, un camino cada vez: editar, mover, duplicar y Alt+arrastrar dejan el
/// clip sin `origin` (D7).
#[test]
fn editing_a_placed_clip_clears_its_origin() {
    let (mut session, audio, id) = placed_with_origin();
    let mut edited = song_of(&session).midi_clips[0].clone();
    edited.name = "Retocado".into();
    session.upsert_midi_clip(edited, &audio).expect("editar");
    let clip = song_of(&session).midi_clips.iter().find(|c| c.id == id).cloned().unwrap();
    assert_eq!(clip.origin, None);
}

#[test]
fn moving_a_placed_clip_clears_its_origin() {
    let (mut session, audio, id) = placed_with_origin();
    session.move_midi_clip(&id, 20.0, None, &audio).expect("mover");
    let clip = song_of(&session).midi_clips.iter().find(|c| c.id == id).cloned().unwrap();
    assert_eq!(clip.origin, None);
}

#[test]
fn duplicating_a_placed_clip_gives_a_copy_without_origin() {
    // Duplicar y Alt+arrastrar llegan al backend como un `upsert_midi_clip`
    // con id nuevo y el contenido del original, `origin` incluido.
    let (mut session, audio, id) = placed_with_origin();
    let mut copy = song_of(&session).midi_clips.iter().find(|c| c.id == id).cloned().unwrap();
    copy.id = "copia".into();
    copy.timeline_start_seconds = 30.0;
    assert!(copy.origin.is_some());
    session.upsert_midi_clip(copy, &audio).expect("duplicar");
    let song = song_of(&session);
    assert_eq!(song.midi_clips.iter().find(|c| c.id == "copia").unwrap().origin, None);
    // El original no se toca.
    assert!(song.midi_clips.iter().find(|c| c.id == id).unwrap().origin.is_some());
}

#[test]
fn alt_dragging_a_placed_clip_gives_a_copy_without_origin() {
    // Alt+arrastrar = copia con id nuevo en otra posición (y a veces otra
    // pista); mismo camino que duplicar pero a otro carril.
    let (mut session, audio, id) = placed_with_origin();
    let mut other = midi_track("otra", "Otra");
    other.midi_channel = 3;
    let mut song = song_of(&session);
    song.tracks.push(other);
    session
        .persist_song_update(song, &audio, crate::state::AudioChangeImpact::MixerOnly, true)
        .expect("pista");
    let mut copy = song_of(&session).midi_clips.iter().find(|c| c.id == id).cloned().unwrap();
    copy.id = "arrastrada".into();
    copy.track_id = "otra".into();
    copy.timeline_start_seconds = 25.0;
    session.upsert_midi_clip(copy, &audio).expect("alt+arrastrar");
    let clip = song_of(&session)
        .midi_clips
        .iter()
        .find(|c| c.id == "arrastrada")
        .cloned()
        .unwrap();
    assert_eq!(clip.origin, None);
    assert_eq!(clip.track_id, "otra");
}

/// Paso 05, historial: una entrada con cues las devuelve al deshacer y al
/// rehacer; una sin ellas deja las cues como están (las ediciones de cues a
/// mano no se deshacen, como siempre).
#[test]
fn an_entry_with_cues_restores_them_and_one_without_leaves_them_alone() {
    let (mut session, audio) = session_with_midi_track(Some("Luces"));
    let original = session.automation.cues.clone();
    assert!(!original.is_empty(), "el fixture trae cues");

    // Paso con cues: las quitamos a la vez que el historial las recuerda.
    let delta = super::history::CueDelta::between(&original, &[], &[], &[]);
    session.push_history_entry_with_cues(delta);
    session.redo_stack.clear();
    let song = song_of(&session);
    let mut automation = session.automation.clone();
    automation.cues.clear();
    session
        .persist_song_and_automation(
            song,
            Some(automation),
            &audio,
            crate::state::AudioChangeImpact::TimelineWindow,
            false,
            crate::state::UpdatePhase::Commit,
        )
        .expect("quitar cues");
    assert!(session.automation.cues.is_empty());

    session.undo_action(&audio).expect("deshacer");
    assert_eq!(session.automation.cues, original, "deshacer devuelve las cues");
    session.redo_action(&audio).expect("rehacer");
    assert!(session.automation.cues.is_empty(), "rehacer las vuelve a quitar");

    // Paso sin cues: deshacer no las toca.
    session.undo_action(&audio).expect("deshacer");
    let mut edited = session.automation.clone();
    edited.cues.truncate(1);
    session.automation = edited.clone();
    let mut tracks = song_of(&session);
    tracks.tracks.push(midi_track("extra", "Extra"));
    session
        .persist_song_update(tracks, &audio, crate::state::AudioChangeImpact::MixerOnly, true)
        .expect("pista");
    session.undo_action(&audio).expect("deshacer la pista");
    assert_eq!(session.automation.cues, edited.cues);
}


// ---------------------------------------------------------------------------
// Paso 05: automatizaciones
// ---------------------------------------------------------------------------

fn automation_item(id: &str, actions: Vec<PortableAction>) -> CueItem {
    CueItem {
        id: id.into(),
        name: format!("Cue {id}"),
        group: String::new(),
        color: None,
        body: CueBody::Automation { actions, max_runs: None, lead: None },
        destination: None,
    }
}

fn mute(track: &str) -> PortableAction {
    PortableAction::SetTrackMute {
        track: TrackRef { name: track.into(), kind: TrackKind::Audio, aliases: Vec::new() },
        muted: true,
    }
}

fn automation_session() -> (DesktopSession, AudioController) {
    let mut song = base_song();
    let mut click = midi_track("click-id", "Click");
    click.kind = TrackKind::Audio;
    song.tracks.push(click);
    let mut other = midi_track("bajo-id", "Bajo");
    other.kind = TrackKind::Audio;
    song.tracks.push(other);
    song.tracks.push(midi_track("luces", "Luces"));
    captured(song, Vec::new())
}

fn first_cue_track(session: &DesktopSession) -> String {
    use libretracks_core::AutomationAction;
    match &session.automation.cues[0].actions[0] {
        AutomationAction::SetTrackMute { track_id, .. } => track_id.clone(),
        other => panic!("unexpected action {other:?}"),
    }
}

/// C1: el cue apunta al id de la pista de esta sesión.
#[test]
fn a_cue_resolves_its_track_by_name() {
    let (mut session, audio) = automation_session();
    let (_, outcome) = session
        .place_cue_items(
            &[request(automation_item("m", vec![mute("Click")]), 10.0)],
            None,
            &[],
            None,
            &audio,
        )
        .expect("colocar");
    assert_eq!(outcome.cues_placed, 1);
    assert_eq!(first_cue_track(&session), "click-id");
    assert!(session.automation.track_present);
    assert_eq!(
        session.automation.cues[0].origin.as_ref().map(|o| o.item_id.as_str()),
        Some("m")
    );
}

/// C2: sin pista, `NeedsAssignment` y la sesión no cambia; con la asignación
/// se coloca y el alias queda; la siguiente vez casa sin preguntar.
#[test]
fn a_missing_track_asks_then_remembers_the_alias() {
    let (mut session, audio) = automation_session();
    let before_song = song_of(&session);
    let before_cues = session.automation.cues.clone();
    let before_undo = session.undo_stack.len();
    let requests = [request(automation_item("m", vec![mute("Metrónomo")]), 10.0)];

    let (_, outcome) = session.place_cue_items(&requests, None, &[], None, &audio).expect("pedir");
    assert_eq!(outcome.needs_assignment.len(), 1);
    assert_eq!(outcome.needs_assignment[0].kind, AssignmentKind::Track);
    assert_eq!(outcome.needs_assignment[0].name, "Metrónomo");
    assert_eq!(song_of(&session), before_song, "la canción no cambia");
    assert_eq!(session.automation.cues, before_cues, "las cues no cambian");
    assert_eq!(session.undo_stack.len(), before_undo, "ni el historial");

    let assignments = [CueAssignment {
        kind: AssignmentKind::Track,
        name: "Metrónomo".into(),
        choice: Some("click-id".into()),
    }];
    let (_, outcome) =
        session.place_cue_items(&requests, None, &assignments, None, &audio).expect("asignar");
    assert_eq!(outcome.cues_placed, 1);
    assert_eq!(outcome.aliases_saved, 1);
    assert_eq!(first_cue_track(&session), "click-id");
    let click = song_of(&session).tracks.into_iter().find(|t| t.id == "click-id").unwrap();
    assert!(click.match_aliases.iter().any(|alias| alias == "Metrónomo"));

    // Segunda colocación: casa sola.
    let (_, outcome) = session.place_cue_items(&requests, None, &[], None, &audio).expect("otra vez");
    assert!(outcome.needs_assignment.is_empty());
    assert_eq!(outcome.cues_placed, 1);
}

/// Omitir una referencia quita esa acción; sin acciones, el cue no se coloca.
#[test]
fn omitting_a_reference_drops_its_action() {
    let (mut session, audio) = automation_session();
    let omit = [CueAssignment {
        kind: AssignmentKind::Track,
        name: "Metrónomo".into(),
        choice: None,
    }];
    let (_, outcome) = session
        .place_cue_items(
            &[
                request(automation_item("m", vec![mute("Metrónomo")]), 10.0),
                request(automation_item("n", vec![mute("Metrónomo"), mute("Bajo")]), 12.0),
            ],
            None,
            &omit,
            None,
            &audio,
        )
        .expect("omitir");
    assert_eq!(outcome.cues_placed, 1, "el que quedó sin acciones no se coloca");
    assert_eq!(session.automation.cues[0].actions.len(), 1);
    assert_eq!(first_cue_track(&session), "bajo-id");
}

fn scene(id: &str, name: &str, ramp: f64) -> MixScene {
    MixScene { id: id.into(), name: name.into(), ramp_seconds: ramp, rules: Vec::new() }
}

fn apply_scene(name: &str, embedded: Option<MixScene>) -> PortableAction {
    PortableAction::ApplyScene {
        scene: SceneRef { name: name.into(), scene: embedded },
        ramp_seconds: None,
        mode: Default::default(),
    }
}

/// C3: la escena embebida que no existe se crea; la que ya existe con ese
/// nombre se usa y no se toca.
#[test]
fn embedded_scenes_are_created_or_reused_never_overwritten() {
    use libretracks_core::AutomationAction;
    let (mut session, audio) = automation_session();
    session
        .place_cue_items(
            &[request(automation_item("e", vec![apply_scene("Coro", Some(scene("x", "Coro", 0.5)))]), 10.0)],
            None, &[], None, &audio,
        )
        .expect("crear");
    assert_eq!(session.automation.mix_scenes.len(), 1);
    let created = session.automation.mix_scenes[0].clone();
    assert_ne!(created.id, "x", "id nuevo");
    match &session.automation.cues[0].actions[0] {
        AutomationAction::ApplyScene { scene_id, .. } => assert_eq!(scene_id, &created.id),
        other => panic!("{other:?}"),
    }

    // Misma escena por nombre, con otro contenido: se reutiliza sin pisar.
    session
        .place_cue_items(
            &[request(automation_item("f", vec![apply_scene("coro", Some(scene("y", "Coro", 0.9)))]), 20.0)],
            None, &[], None, &audio,
        )
        .expect("reutilizar");
    assert_eq!(session.automation.mix_scenes.len(), 1, "no se duplica");
    assert_eq!(session.automation.mix_scenes[0], created, "no se modifica");

    // Y dentro del mismo lote, dos items con la misma escena nueva = una sola.
    let (mut fresh, audio) = automation_session();
    fresh
        .place_cue_items(
            &[
                request(automation_item("g", vec![apply_scene("Puente", Some(scene("p", "Puente", 0.4)))]), 10.0),
                request(automation_item("h", vec![apply_scene("Puente", Some(scene("p", "Puente", 0.4)))]), 20.0),
            ],
            None, &[], None, &audio,
        )
        .expect("lote");
    assert_eq!(fresh.automation.mix_scenes.len(), 1);
}

fn jump_to(section: PortableSection, n: u32) -> PortableAction {
    PortableAction::Jump {
        target: PortableJumpTarget::Marker {
            marker: MarkerRef { name: "Coro".into(), section: Some(section), occurrence: n },
        },
        transition: Default::default(),
        mix_scene: None,
    }
}

/// C4: el salto a Coro/2 apunta a la segunda marca Coro de ESA canción, no a la
/// de otra canción de la sesión.
#[test]
fn a_marker_jump_targets_the_marker_of_its_own_song() {
    use libretracks_core::{AutomationAction, AutomationJumpTarget, MarkerKind};
    let mut song = base_song();
    let r1 = song.regions[0].clone();
    let r2 = song.regions.iter().find(|r| r.id == "r2").expect("r2").clone();
    song.section_markers.retain(|m| m.kind != MarkerKind::Chorus);
    let chorus = |id: &str, at: f64| {
        let mut m = marker(id, at, MarkerKind::Chorus);
        m.name = "Coro".into();
        m
    };
    song.section_markers.push(chorus("c1-uno", r1.start_seconds + 1.0));
    song.section_markers.push(chorus("c1-dos", r1.start_seconds + 3.0));
    song.section_markers.push(chorus("c2-uno", r2.start_seconds + 1.0));
    song.section_markers.push(chorus("c2-dos", r2.start_seconds + 3.0));
    song.section_markers.sort_by(|l, r| l.start_seconds.partial_cmp(&r.start_seconds).unwrap());
    let (mut session, audio) = captured(song, Vec::new());
    let at = r2.start_seconds + 0.5;
    session
        .place_cue_items(
            &[request(automation_item("j", vec![jump_to(PortableSection { kind: MarkerKind::Chorus, variant: None }, 2)]), at)],
            None, &[], None, &audio,
        )
        .expect("colocar salto");
    match &session.automation.cues[0].actions[0] {
        AutomationAction::Jump { target: AutomationJumpTarget::Marker { marker_id }, .. } => {
            assert_eq!(marker_id, "c2-dos", "la segunda de r2, no la de r1")
        }
        other => panic!("{other:?}"),
    }
}

/// Pads: por id, si no por nombre, si no sin resolver.
#[test]
fn pads_match_by_id_then_by_name_then_ask() {
    use libretracks_core::AutomationAction;
    let (mut session, audio) = automation_session();
    let pad = |id: &str, name: &str| PortableAction::SetPad {
        enabled: true,
        pad: PadRef { pad_id: id.into(), name: name.into() },
        pad_key: 0,
        volume: 0.7,
        output: "master".into(),
        fade_in_seconds: None,
        fade_out_seconds: None,
    };
    let installed = vec![("organic".to_string(), "Organic".to_string())];
    let place = |session: &mut DesktopSession, action| {
        session
            .place_cue_items(
                &[request(automation_item("p", vec![action]), 10.0)],
                None, &[], Some(&installed), &audio,
            )
            .expect("colocar")
            .1
    };
    let by_id = place(&mut session, pad("organic", "Cualquiera"));
    assert_eq!(by_id.cues_placed, 1);
    let by_name = place(&mut session, pad("otro-id", "organic"));
    assert_eq!(by_name.cues_placed, 1);
    let ids: Vec<_> = session
        .automation
        .cues
        .iter()
        .map(|cue| match &cue.actions[0] {
            AutomationAction::SetPad { pad_id, .. } => pad_id.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, vec!["organic", "organic"]);
    let missing = place(&mut session, pad("no-instalado", "Nada"));
    assert_eq!(missing.needs_assignment.len(), 1);
    assert_eq!(missing.needs_assignment[0].kind, AssignmentKind::Pad);
}

/// C5: 2 clips + 2 cues en un lote se deshacen de golpe, y se rehacen.
#[test]
fn a_mixed_batch_is_one_undo_step() {
    let (mut session, audio) = automation_session();
    let clips_before = song_of(&session).midi_clips.len();
    let undo_before = session.undo_stack.len();
    session
        .place_cue_items(
            &[
                request(item("a", Some("Luces")), 10.0),
                request(item("b", Some("Luces")), 12.0),
                request(automation_item("m", vec![mute("Click")]), 14.0),
                request(automation_item("n", vec![mute("Bajo")]), 16.0),
            ],
            None, &[], None, &audio,
        )
        .expect("lote");
    assert_eq!(song_of(&session).midi_clips.len(), clips_before + 2);
    assert_eq!(session.automation.cues.len(), 2);
    assert_eq!(session.undo_stack.len(), undo_before + 1, "una sola entrada");

    session.undo_action(&audio).expect("deshacer");
    assert_eq!(song_of(&session).midi_clips.len(), clips_before);
    assert!(session.automation.cues.is_empty(), "las cues también");
    session.redo_action(&audio).expect("rehacer");
    assert_eq!(song_of(&session).midi_clips.len(), clips_before + 2);
    assert_eq!(session.automation.cues.len(), 2);
}

/// C6: con arreglo aplicado el cue queda en su bloque (igual que a mano).
#[test]
fn cues_in_an_applied_arrangement_land_in_their_block() {
    let build = || {
        let mut song = base_song();
        let mut click = midi_track("click-id", "Click");
        click.kind = TrackKind::Audio;
        song.tracks.push(click);
        let (mut session, audio) = captured(song, base_cues());
        session
            .save_song_arrangement("r2", arrangement("largo", &["a", "b", "b", "c"]), true, &audio)
            .expect("aplicar");
        (session, audio)
    };
    let (mut placed, audio) = build();
    let (mut manual, _) = build();
    placed
        .place_cue_items(&[request(automation_item("m", vec![mute("Click")]), 40.0)], None, &[], None, &audio)
        .expect("colocar");
    let mut cue = manual.automation.cues[0].clone();
    cue.id = "a-mano".into();
    cue.at_seconds = 40.0;
    cue.actions = vec![libretracks_core::AutomationAction::SetTrackMute {
        track_id: "click-id".into(),
        muted: true,
    }];
    manual.upsert_automation_cue(cue, &audio).expect("a mano");

    let shape = |session: &DesktopSession| {
        session.automation.cues.iter().map(|c| (c.at_seconds, c.actions.clone())).collect::<Vec<_>>()
    };
    assert_eq!(shape(&placed), shape(&manual));
    let song = song_of(&placed);
    let in_block = song.regions.iter().filter_map(|r| r.structure.as_ref()).any(|structure| {
        structure.arrangements.iter().flat_map(|a| &a.blocks).any(|block| {
            block.content.as_ref().is_some_and(|c| c.automation_cues.iter().any(|cue| cue.origin.is_some()))
        })
    });
    assert!(in_block, "el cue vive en el contenido de su bloque");
}

/// C7: editar un cue colocado le quita `origin`.
#[test]
fn editing_a_placed_cue_clears_its_origin() {
    let (mut session, audio) = automation_session();
    session
        .place_cue_items(&[request(automation_item("m", vec![mute("Click")]), 10.0)], None, &[], None, &audio)
        .expect("colocar");
    let mut cue = session.automation.cues[0].clone();
    assert!(cue.origin.is_some());
    cue.name = "Retocado".into();
    session.upsert_automation_cue(cue, &audio).expect("editar");
    assert_eq!(session.automation.cues[0].origin, None);
}

/// Deshacer una colocación solo quita lo suyo: un cue hecho a mano después (sin
/// entrada de historial) y las escenas ajenas se quedan; las escenas que creó
/// el lote se van con él.
#[test]
fn undoing_a_placement_keeps_cues_made_by_hand_afterwards() {
    let (mut session, audio) = automation_session();
    session
        .place_cue_items(
            &[request(
                automation_item("e", vec![apply_scene("Coro", Some(scene("x", "Coro", 0.5)))]),
                10.0,
            )],
            None, &[], None, &audio,
        )
        .expect("colocar con escena");
    assert_eq!(session.automation.mix_scenes.len(), 1);
    let placed_id = session.automation.cues[0].id.clone();

    // A mano, después: no apila historial.
    let mut manual = session.automation.cues[0].clone();
    manual.id = "a-mano".into();
    manual.at_seconds = 20.0;
    manual.origin = None;
    session.upsert_automation_cue(manual, &audio).expect("a mano");
    assert_eq!(session.automation.cues.len(), 2);

    session.undo_action(&audio).expect("deshacer");
    let ids: Vec<_> = session.automation.cues.iter().map(|c| c.id.clone()).collect();
    assert_eq!(ids, vec!["a-mano".to_string()], "el de a mano se queda y el colocado se va");
    assert!(ids.iter().all(|id| id != &placed_id));
    assert!(session.automation.mix_scenes.is_empty(), "la escena creada por el lote también");

    session.redo_action(&audio).expect("rehacer");
    assert_eq!(session.automation.cues.len(), 2);
    assert_eq!(session.automation.mix_scenes.len(), 1);
}

/// Elegir una escena o un pad para una referencia sin casar la resuelve a esa
/// elección (sin guardar nada más); un id que no existe se rechaza.
#[test]
fn scenes_and_pads_can_be_assigned_to_an_existing_choice() {
    use libretracks_core::AutomationAction;
    let (mut session, audio) = automation_session();
    session.automation.mix_scenes = vec![scene("real", "Estribillo real", 0.5)];
    let requests = [request(automation_item("e", vec![apply_scene("Coro", None)]), 10.0)];

    let (_, outcome) = session.place_cue_items(&requests, None, &[], None, &audio).expect("pedir");
    assert_eq!(outcome.needs_assignment.len(), 1);
    assert_eq!(outcome.needs_assignment[0].kind, AssignmentKind::Scene);

    let bad = [CueAssignment { kind: AssignmentKind::Scene, name: "Coro".into(), choice: Some("no-existe".into()) }];
    assert!(session.place_cue_items(&requests, None, &bad, None, &audio).is_err());

    let good = [CueAssignment { kind: AssignmentKind::Scene, name: "Coro".into(), choice: Some("real".into()) }];
    session.place_cue_items(&requests, None, &good, None, &audio).expect("asignar escena");
    match &session.automation.cues[0].actions[0] {
        AutomationAction::ApplyScene { scene_id, .. } => assert_eq!(scene_id, "real"),
        other => panic!("{other:?}"),
    }
    assert_eq!(session.automation.mix_scenes.len(), 1, "no se crea ninguna escena");

    // Pads: la elección debe estar instalada.
    let pad_item = automation_item("p", vec![PortableAction::SetPad {
        enabled: true,
        pad: PadRef { pad_id: "ausente".into(), name: "Cálido".into() },
        pad_key: 0, volume: 0.7, output: "master".into(), fade_in_seconds: None, fade_out_seconds: None,
    }]);
    let installed = vec![("organic".to_string(), "Organic".to_string())];
    let ask = session
        .place_cue_items(&[request(pad_item.clone(), 20.0)], None, &[], Some(&installed), &audio)
        .expect("pedir pad");
    assert_eq!(ask.1.needs_assignment[0].kind, AssignmentKind::Pad);
    let choose = [CueAssignment { kind: AssignmentKind::Pad, name: "Cálido".into(), choice: Some("organic".into()) }];
    session
        .place_cue_items(&[request(pad_item, 20.0)], None, &choose, Some(&installed), &audio)
        .expect("asignar pad");
    let last = session.automation.cues.last().unwrap();
    assert!(matches!(&last.actions[0], AutomationAction::SetPad { pad_id, .. } if pad_id == "organic"));
}
