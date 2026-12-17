use std::cell::Cell;

use serde_json::{json, Value};

use super::*;
use crate::automation::{AutomationJumpTarget, AutomationTransitionMode};
use crate::mix_scene::{SceneRule, TrackChange};
use crate::model::{Marker, MarkerKind, Song, SongRegion, TempoMarker};

fn marker(id: &str, kind: MarkerKind, variant: Option<u8>, start: f64) -> Marker {
    Marker { owner_region_id: None,
        id: id.into(),
        name: format!("Sección {}", id.trim_start_matches("m-")),
        start_seconds: start,
        digit: None,
        kind,
        variant,
        color: None,
        category_override: None,
        cue_name: None,
    }
}

fn region(id: &str, start: f64, end: f64, warp_source_bpm: Option<f64>) -> SongRegion {
    serde_json::from_value(json!({
        "id": id,
        "name": format!("Canción {id}"),
        "startSeconds": start,
        "endSeconds": end,
        "transposeSemitones": 0,
        "warpEnabled": warp_source_bpm.is_some(),
        "warpSourceBpm": warp_source_bpm,
    }))
    .expect("region")
}

fn track(id: &str, name: &str, kind: &str, aliases: &[&str]) -> Track {
    serde_json::from_value(json!({
        "id": id,
        "name": name,
        "kind": kind,
        "parentTrackId": null,
        "volume": 1.0,
        "pan": 0.0,
        "muted": false,
        "solo": false,
        "matchAliases": aliases,
        "midiPort": "Puerto 1",
        "midiChannel": 3,
    }))
    .expect("track")
}

fn base_song(bpm: f64) -> Song {
    Song {
        id: "song-1".into(),
        title: "Origen".into(),
        artist: None,
        key: None,
        bpm,
        time_signature: "4/4".into(),
        duration_seconds: 300.0,
        tempo_markers: vec![],
        time_signature_markers: vec![],
        regions: vec![region("r1", 0.0, 200.0, None)],
        tracks: vec![
            track("t-luces", "Luces", "midi", &[]),
            track("t-bajo", "Bajo", "audio", &["Bass"]),
        ],
        clips: vec![],
        midi_clips: vec![],
        video_clips: vec![],
        section_markers: vec![],
    }
}

fn sections_song() -> Song {
    let mut song = base_song(120.0);
    song.section_markers = vec![
        marker("m-intro", MarkerKind::Intro, None, 0.0),
        marker("m-v1", MarkerKind::Verse, Some(1), 8.0),
        marker("m-c1", MarkerKind::Chorus, None, 16.0),
        marker("m-v2", MarkerKind::Verse, Some(2), 24.0),
        marker("m-c2", MarkerKind::Chorus, None, 32.0),
        marker("m-b", MarkerKind::Bridge, None, 40.0),
        marker("m-c3", MarkerKind::Chorus, None, 48.0),
    ];
    song
}

fn id_maker() -> impl Fn(&str) -> String {
    let counter = Cell::new(0u32);
    move |prefix: &str| {
        counter.set(counter.get() + 1);
        format!("new-{prefix}-{}", counter.get())
    }
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1.0e-9,
        "expected {expected}, got {actual}"
    );
}

fn midi_event(id: &str, at: f64, kind: MidiEventKind) -> MidiEvent {
    MidiEvent {
        id: id.into(),
        at_seconds: at,
        channel: None,
        kind,
    }
}

fn sample_clip(start: f64) -> MidiClip {
    MidiClip {
        id: "clip-1".into(),
        track_id: "t-luces".into(),
        timeline_start_seconds: start,
        name: "Siguiente".into(),
        events: vec![
            midi_event(
                "e1",
                0.0,
                MidiEventKind::Note {
                    note: 60,
                    velocity: 100,
                    duration_seconds: 0.7,
                },
            ),
            midi_event(
                "e2",
                1.3,
                MidiEventKind::ControlCurve {
                    controller: 7,
                    from_value: 0,
                    to_value: 127,
                    duration_seconds: 2.0,
                },
            ),
            midi_event("e3", 2.0, MidiEventKind::ProgramChange { program: 5 }),
            midi_event(
                "e4",
                2.5,
                MidiEventKind::ControlChange {
                    controller: 1,
                    value: 9,
                },
            ),
        ],
        color: Some("#ff0000".into()),
        lead: Some(LeadTime::Beats { count: 2.0 }),
        origin: None,
    }
}

fn resolve_midi_clip(item: &CueItem, song: &Song, at: f64) -> MidiClip {
    let ctx = ResolveContext::new(&[]);
    let resolution = resolve_item(item, song, "r1", at, &ctx, &id_maker());
    assert!(resolution.unresolved.is_empty(), "{:?}", resolution.unresolved);
    match resolution.resolved.expect("resolved") {
        Resolved::Midi(clip) => clip,
        other => panic!("not midi: {other:?}"),
    }
}

fn assert_same_events(actual: &MidiClip, expected: &MidiClip) {
    assert_eq!(actual.events.len(), expected.events.len());
    for (a, e) in actual.events.iter().zip(&expected.events) {
        close(a.at_seconds, e.at_seconds);
        close(a.duration_seconds(), e.duration_seconds());
        assert_eq!(a.channel, e.channel);
        match (&a.kind, &e.kind) {
            (
                MidiEventKind::Note { note: n1, velocity: v1, .. },
                MidiEventKind::Note { note: n2, velocity: v2, .. },
            ) => assert_eq!((n1, v1), (n2, v2)),
            (
                MidiEventKind::ControlCurve { controller: c1, from_value: f1, to_value: t1, .. },
                MidiEventKind::ControlCurve { controller: c2, from_value: f2, to_value: t2, .. },
            ) => assert_eq!((c1, f1, t1), (c2, f2, t2)),
            (a, e) => assert_eq!(a, e),
        }
    }
}

fn full_pack() -> CuePack {
    let song = sections_song();
    let mut pack = CuePack::new("pack-1", "Luces y mezcla");
    pack.items.push(midi_clip_to_item(
        &song,
        &sample_clip(16.0),
        "item-midi",
        "Luces",
    ));
    let scene = MixScene {
        id: "scene-1".into(),
        name: "Sin bajo".into(),
        ramp_seconds: 1.0,
        rules: vec![SceneRule {
            select: TrackSelector::Track {
                track_id: "t-bajo".into(),
            },
            except: vec![],
            change: TrackChange {
                muted: Some(true),
                ..TrackChange::default()
            },
        }],
    };
    let actions = vec![
        AutomationAction::SetTrackMute {
            track_id: "t-bajo".into(),
            muted: true,
        },
        AutomationAction::SetTrackSolo {
            track_id: "t-bajo".into(),
            solo: false,
        },
        AutomationAction::SetTrackMix {
            track_id: "t-bajo".into(),
            volume: Some(0.5),
            pan: None,
            ramp_seconds: Some(1.0),
        },
        AutomationAction::SetTrackEq {
            track_id: "t-bajo".into(),
            eq: None,
            ramp_seconds: None,
        },
        AutomationAction::SetTrackEqEnabled {
            track_id: "t-bajo".into(),
            enabled: true,
        },
        AutomationAction::ApplyScene {
            scene_id: "scene-1".into(),
            ramp_seconds: None,
            mode: SceneMode::Apply,
        },
        AutomationAction::SetPad {
            enabled: true,
            pad_id: "pad-warm".into(),
            pad_key: 2,
            volume: 0.8,
            output: "main".into(),
            fade_in_seconds: Some(2.0),
            fade_out_seconds: None,
        },
        AutomationAction::Wait {
            duration_seconds: 1.0,
        },
        AutomationAction::Jump {
            target: AutomationJumpTarget::Marker {
                marker_id: "m-c2".into(),
            },
            transition: AutomationTransition {
                mode: AutomationTransitionMode::FadeOut,
                duration_seconds: Some(2.0),
            },
            mix_scene_id: Some("scene-1".into()),
        },
    ];
    let cue = AutomationCue {
        id: "cue-1".into(),
        name: "Todo".into(),
        at_seconds: 16.0,
        enabled: true,
        max_runs: Some(2),
        actions,
        lead: None,
        origin: None,
    };
    pack.items.push(automation_cue_to_item(
        &song,
        &[scene],
        &cue,
        "item-auto",
        "Mezcla",
    ));
    pack.rules.push(PlacementRule {
        id: "rule-1".into(),
        item_ids: vec!["item-midi".into()],
        anchor: Anchor::Section {
            section: PortableSection {
                kind: MarkerKind::Chorus,
                variant: None,
            },
            occurrence: Occurrence::Nth { n: 2 },
        },
        offset: MusicalTime::Quarters { count: -1.0 },
    });
    pack
}

// C1 ------------------------------------------------------------------------

#[test]
fn cue_pack_round_trips_camel_case() {
    let pack = full_pack();
    let json = serde_json::to_value(&pack).unwrap();
    assert_eq!(json["format"], "libretracks-cues");
    assert_eq!(json["version"], 1);
    let back: CuePack = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(back, pack);

    // Claves por nombre: camelCase también dentro de las variantes con campos.
    let midi = &json["items"][0];
    assert_eq!(midi["body"]["type"], "midi");
    assert_eq!(midi["body"]["lead"]["unit"], "beats");
    assert_eq!(midi["destination"]["trackName"], "Luces");
    let events = midi["body"]["events"].as_array().unwrap();
    assert_eq!(events[0]["kind"]["type"], "note");
    assert!(events[0]["kind"]["duration"]["count"].is_number());
    assert!(events[1]["kind"].get("fromValue").is_some());
    assert!(events[1]["kind"].get("toValue").is_some());
    assert_eq!(events[2]["kind"]["type"], "programChange");
    assert_eq!(events[3]["kind"]["type"], "controlChange");

    let actions = json["items"][1]["body"]["actions"].as_array().unwrap();
    let types: Vec<&str> = actions.iter().map(|a| a["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        [
            "setTrackMute",
            "setTrackSolo",
            "setTrackMix",
            "setTrackEq",
            "setTrackEqEnabled",
            "applyScene",
            "setPad",
            "plain",
            "jump"
        ]
    );
    assert_eq!(actions[0]["track"]["name"], "Bajo");
    assert_eq!(actions[2]["rampSeconds"], 1.0);
    assert_eq!(actions[6]["pad"]["padId"], "pad-warm");
    assert_eq!(actions[6]["padKey"], 2);
    assert_eq!(actions[6]["fadeInSeconds"], 2.0);
    assert_eq!(actions[8]["target"]["kind"], "marker");
    assert_eq!(actions[8]["target"]["marker"]["section"]["kind"], "chorus");
    assert_eq!(actions[8]["mixScene"]["name"], "Sin bajo");
    assert_eq!(json["items"][1]["body"]["maxRuns"], 2);

    let rule = &json["rules"][0];
    assert_eq!(rule["itemIds"][0], "item-midi");
    assert_eq!(rule["anchor"]["type"], "section");
    assert_eq!(rule["anchor"]["occurrence"], json!({"type": "nth", "n": 2}));
    assert_eq!(rule["offset"], json!({"unit": "quarters", "count": -1.0}));
}

#[test]
fn jump_to_offset_and_song_round_trip() {
    let action = PortableAction::Jump {
        target: PortableJumpTarget::SongOffset {
            at: MusicalTime::Seconds { seconds: 3.0 },
        },
        transition: AutomationTransition::default(),
        mix_scene: None,
    };
    let json = serde_json::to_value(&action).unwrap();
    assert_eq!(json["target"]["kind"], "songOffset");
    assert_eq!(serde_json::from_value::<PortableAction>(json).unwrap(), action);
    let song_jump = PortableJumpTarget::Song { name: "Otra".into() };
    let json = serde_json::to_value(&song_jump).unwrap();
    assert_eq!(serde_json::from_value::<PortableJumpTarget>(json).unwrap(), song_jump);
}

// C2 ------------------------------------------------------------------------

#[test]
fn clips_and_cues_without_origin_read_and_write_the_same() {
    let clip = r#"{"id":"c","trackId":"t","timelineStartSeconds":1.5,"name":"x","events":[]}"#;
    let parsed: MidiClip = serde_json::from_str(clip).unwrap();
    assert!(parsed.origin.is_none());
    assert_eq!(serde_json::to_string(&parsed).unwrap(), clip);

    let cue = r#"{"id":"c","name":"x","atSeconds":2.0,"enabled":true,"actions":[]}"#;
    let parsed: AutomationCue = serde_json::from_str(cue).unwrap();
    assert!(parsed.origin.is_none());
    assert_eq!(serde_json::to_string(&parsed).unwrap(), cue);

    let mut with_origin = parsed;
    with_origin.origin = Some(CueOrigin {
        item_id: "i".into(),
        pack_id: None,
        rule_id: Some("r".into()),
    });
    let written = serde_json::to_value(&with_origin).unwrap();
    assert_eq!(written["origin"], json!({"itemId": "i", "ruleId": "r"}));
}

// C3 ------------------------------------------------------------------------

fn round_trip_in(song: &Song, start: f64) {
    let clip = sample_clip(start);
    let item = midi_clip_to_item(song, &clip, "item", "Luces");
    let resolved = resolve_midi_clip(&item, song, start);
    assert_eq!(resolved.track_id, "t-luces");
    close(resolved.timeline_start_seconds, start);
    assert_eq!(resolved.lead, clip.lead);
    assert_eq!(resolved.name, clip.name);
    assert_same_events(&resolved, &clip);
    let origin = resolved.origin.as_ref().expect("origin");
    assert_eq!(origin.item_id, "item");
    assert!(resolved.events.iter().all(|event| event.id.starts_with("new-")));
}

#[test]
fn a_clip_resolves_back_to_itself_with_a_fixed_tempo() {
    round_trip_in(&base_song(120.0), 4.0);
}

#[test]
fn a_clip_resolves_back_to_itself_across_a_tempo_ramp() {
    let mut song = base_song(100.0);
    song.tempo_markers = vec![
        TempoMarker {
            id: "t0".into(),
            start_seconds: 0.0,
            bpm: 100.0,
            ramp: false,
            source_bpm: None,
        },
        TempoMarker {
            id: "t1".into(),
            start_seconds: 6.0,
            bpm: 150.0,
            ramp: true,
            source_bpm: None,
        },
    ];
    round_trip_in(&song, 3.0);
}

#[test]
fn a_clip_resolves_back_to_itself_in_a_warped_region() {
    let mut song = base_song(120.0);
    song.regions = vec![region("r1", 0.0, 200.0, Some(90.0))];
    round_trip_in(&song, 5.0);
}

// C4 ------------------------------------------------------------------------

#[test]
fn an_item_saved_at_70_bpm_lasts_half_as_long_at_140() {
    let origin = base_song(70.0);
    let mut clip = sample_clip(0.0);
    clip.lead = None;
    let item = midi_clip_to_item(&origin, &clip, "item", "Luces");

    let slow = resolve_midi_clip(&item, &origin, 0.0);
    let fast = resolve_midi_clip(&item, &base_song(140.0), 0.0);
    for (slow_event, fast_event) in slow.events.iter().zip(&fast.events) {
        close(fast_event.at_seconds, slow_event.at_seconds / 2.0);
        close(fast_event.duration_seconds(), slow_event.duration_seconds() / 2.0);
    }
    let curve = |clip: &MidiClip| clip.events[1].duration_seconds();
    close(curve(&slow), 2.0);
    close(curve(&fast), 1.0);
    let note = |clip: &MidiClip| clip.events[0].duration_seconds();
    close(note(&fast), note(&slow) / 2.0);
}

// C5 ------------------------------------------------------------------------

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        Value::Object(map) => map.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

#[test]
fn automation_items_carry_no_session_id() {
    let pack = full_pack();
    let json = serde_json::to_value(&pack).unwrap();
    let mut strings = Vec::new();
    collect_strings(&json, &mut strings);
    let session_ids = [
        "t-luces", "t-bajo", "m-intro", "m-v1", "m-c1", "m-v2", "m-c2", "m-b", "m-c3", "r1",
        "scene-1", "song-1", "clip-1", "cue-1", "e1", "e2",
    ];
    for id in session_ids {
        assert!(
            !strings.iter().any(|text| text == id),
            "el id de sesión {id} salió en el paquete: {json}"
        );
    }
    // La escena embebida pierde su id y su regla por id de pista.
    let scene = &json["items"][1]["body"]["actions"][5]["scene"]["scene"];
    assert_eq!(scene["id"], "");
    assert_eq!(scene["rules"][0]["select"]["type"], "nameContains");
}

// C6 ------------------------------------------------------------------------

fn automation_item(actions: Vec<PortableAction>) -> CueItem {
    CueItem {
        id: "item".into(),
        name: "Cue".into(),
        group: String::new(),
        color: None,
        body: CueBody::Automation {
            actions,
            max_runs: None,
            lead: None,
        },
        destination: None,
    }
}

fn track_ref_to(name: &str, aliases: &[&str]) -> TrackRef {
    TrackRef {
        name: name.into(),
        kind: TrackKind::Audio,
        aliases: aliases.iter().map(|alias| alias.to_string()).collect(),
    }
}

#[test]
fn resolve_matches_tracks_by_alias_and_reports_what_does_not_match() {
    let song = sections_song();
    let item = automation_item(vec![
        // Por alias de la pista de destino ("Bass" está en el Bajo).
        PortableAction::SetTrackMute {
            track: track_ref_to("Bass", &[]),
            muted: true,
        },
        // Pista que no existe.
        PortableAction::SetTrackMute {
            track: track_ref_to("Coros", &[]),
            muted: true,
        },
        // Por alias del elemento (el nombre del paquete no existe aquí).
        PortableAction::SetTrackSolo {
            track: track_ref_to("Low", &["Bajo"]),
            solo: true,
        },
        // Salto a una marca que la canción no tiene.
        PortableAction::Jump {
            target: PortableJumpTarget::Marker {
                marker: MarkerRef {
                    section: Some(PortableSection {
                        kind: MarkerKind::Outro,
                        variant: None,
                    }),
                    name: "Final".into(),
                    occurrence: 1,
                },
            },
            transition: AutomationTransition::default(),
            mix_scene: None,
        },
        // Un id que no se inventa: la escena no existe y no viene embebida.
        PortableAction::ApplyScene {
            scene: SceneRef {
                name: "Fantasma".into(),
                scene: None,
            },
            ramp_seconds: None,
            mode: SceneMode::Apply,
        },
        PortableAction::Plain {
            action: AutomationAction::Wait { duration_seconds: 2.0 },
        },
    ]);
    let ctx = ResolveContext::new(&[]);
    let resolution = resolve_item(&item, &song, "r1", 10.0, &ctx, &id_maker());
    let Some(Resolved::Automation { cue, scenes_to_create }) = resolution.resolved else {
        panic!("expected a cue");
    };
    assert!(scenes_to_create.is_empty());
    assert_eq!(
        cue.actions,
        vec![
            AutomationAction::SetTrackMute { track_id: "t-bajo".into(), muted: true },
            AutomationAction::SetTrackSolo { track_id: "t-bajo".into(), solo: true },
            AutomationAction::Wait { duration_seconds: 2.0 },
        ]
    );
    let unresolved: Vec<(Option<usize>, UnresolvedKind, &str)> = resolution
        .unresolved
        .iter()
        .map(|u| (u.action_index, u.kind, u.name.as_str()))
        .collect();
    assert_eq!(
        unresolved,
        vec![
            (Some(1), UnresolvedKind::Track, "Coros"),
            (Some(3), UnresolvedKind::Marker, "Final"),
            (Some(4), UnresolvedKind::Scene, "Fantasma"),
        ]
    );
    close(cue.at_seconds, 10.0);
}

#[test]
fn a_midi_item_without_its_track_is_unresolved_and_a_target_track_wins() {
    let mut song = sections_song();
    song.tracks.push(track("t-pp", "ProPresenter", "midi", &[]));
    let item = midi_clip_to_item(&song, &sample_clip(0.0), "item", "Luces");

    let mut other = song.clone();
    other.tracks.retain(|track| track.id != "t-luces");
    let ctx = ResolveContext::new(&[]);
    let missing = resolve_item(&item, &other, "r1", 0.0, &ctx, &id_maker());
    assert!(missing.resolved.is_none());
    assert_eq!(missing.unresolved.len(), 1);
    assert_eq!(missing.unresolved[0].kind, UnresolvedKind::Track);
    assert_eq!(missing.unresolved[0].name, "Luces");

    let ctx = ResolveContext {
        target_track_id: Some("t-pp"),
        ..ResolveContext::new(&[])
    };
    let dropped = resolve_item(&item, &other, "r1", 0.0, &ctx, &id_maker());
    let Some(Resolved::Midi(clip)) = dropped.resolved else {
        panic!("expected a clip");
    };
    assert_eq!(clip.track_id, "t-pp");

    // Un carril que no es MIDI no vale como destino.
    let ctx = ResolveContext {
        target_track_id: Some("t-bajo"),
        ..ResolveContext::new(&[])
    };
    assert!(resolve_item(&item, &other, "r1", 0.0, &ctx, &id_maker())
        .resolved
        .is_none());
}

#[test]
fn markers_scenes_and_offsets_resolve_against_the_destination_song() {
    let origin = sections_song();
    let scene = MixScene {
        id: "scene-9".into(),
        name: "Coro".into(),
        ramp_seconds: 0.0,
        rules: vec![],
    };
    let cue = AutomationCue {
        id: "c".into(),
        name: "Salta".into(),
        at_seconds: 40.0,
        enabled: true,
        max_runs: None,
        actions: vec![
            AutomationAction::ApplyScene {
                scene_id: "scene-9".into(),
                ramp_seconds: None,
                mode: SceneMode::Apply,
            },
            AutomationAction::Jump {
                target: AutomationJumpTarget::Marker { marker_id: "m-c2".into() },
                transition: AutomationTransition::default(),
                mix_scene_id: None,
            },
        ],
        lead: None,
        origin: None,
    };
    let item = automation_cue_to_item(&origin, &[scene.clone()], &cue, "item", "");
    let PortableAction::Jump { target: PortableJumpTarget::Marker { marker }, .. } =
        (match &item.body {
            CueBody::Automation { actions, .. } => actions[1].clone(),
            _ => unreachable!(),
        })
    else {
        panic!("expected a marker jump");
    };
    // «m-c2» es el segundo coro.
    assert_eq!(marker.occurrence, 2);

    // Destino: otra canción con los mismos coros 8 s después, sin la escena.
    let mut dest = sections_song();
    for marker in &mut dest.section_markers {
        marker.id = format!("d-{}", marker.id);
        marker.start_seconds += 8.0;
    }
    let ctx = ResolveContext::new(&[]);
    let resolution = resolve_item(&item, &dest, "r1", 50.0, &ctx, &id_maker());
    let Some(Resolved::Automation { cue, scenes_to_create }) = resolution.resolved else {
        panic!("expected a cue");
    };
    assert!(resolution.unresolved.is_empty());
    // Escena embebida que no existe: se crea con id nuevo y el cue lo usa.
    assert_eq!(scenes_to_create.len(), 1);
    assert_eq!(scenes_to_create[0].name, "Coro");
    assert_ne!(scenes_to_create[0].id, "scene-9");
    assert_eq!(
        cue.actions[0],
        AutomationAction::ApplyScene {
            scene_id: scenes_to_create[0].id.clone(),
            ramp_seconds: None,
            mode: SceneMode::Apply,
        }
    );
    assert_eq!(
        cue.actions[1],
        AutomationAction::Jump {
            target: AutomationJumpTarget::Marker { marker_id: "d-m-c2".into() },
            transition: AutomationTransition::default(),
            mix_scene_id: None,
        }
    );

    // Si la escena ya existe por nombre, se usa la del destino.
    let existing = [MixScene { id: "mine".into(), name: "coro".into(), ramp_seconds: 0.0, rules: vec![] }];
    let ctx = ResolveContext::new(&existing);
    let resolution = resolve_item(&item, &dest, "r1", 50.0, &ctx, &id_maker());
    let Some(Resolved::Automation { cue, scenes_to_create }) = resolution.resolved else {
        panic!("expected a cue");
    };
    assert!(scenes_to_create.is_empty());
    assert!(matches!(&cue.actions[0], AutomationAction::ApplyScene { scene_id, .. } if scene_id == "mine"));
}

#[test]
fn a_frame_jump_is_relative_to_the_song_start_in_beats() {
    let mut origin = base_song(120.0);
    origin.regions = vec![region("r1", 10.0, 200.0, None)];
    let cue = AutomationCue {
        id: "c".into(),
        name: "Salto".into(),
        at_seconds: 12.0,
        enabled: true,
        max_runs: None,
        actions: vec![AutomationAction::Jump {
            target: AutomationJumpTarget::Frame { seconds: 14.0 },
            transition: AutomationTransition::default(),
            mix_scene_id: None,
        }],
        lead: None,
        origin: None,
    };
    let item = automation_cue_to_item(&origin, &[], &cue, "item", "");
    let CueBody::Automation { actions, .. } = &item.body else { unreachable!() };
    let PortableAction::Jump { target: PortableJumpTarget::SongOffset { at }, .. } = &actions[0] else {
        panic!("expected an offset");
    };
    // 4 s a 120 BPM = 8 pulsos desde el inicio de la canción.
    assert_eq!(*at, MusicalTime::Quarters { count: 8.0 });

    let mut dest = base_song(60.0);
    dest.regions = vec![region("r1", 100.0, 300.0, None)];
    let ctx = ResolveContext::new(&[]);
    let resolution = resolve_item(&item, &dest, "r1", 105.0, &ctx, &id_maker());
    let Some(Resolved::Automation { cue, .. }) = resolution.resolved else { panic!() };
    // 8 pulsos a 60 BPM = 8 s desde el inicio de la región destino.
    assert!(matches!(
        &cue.actions[0],
        AutomationAction::Jump { target: AutomationJumpTarget::Frame { seconds }, .. } if (*seconds - 108.0).abs() < 1.0e-9
    ));
}

// C7 ------------------------------------------------------------------------

fn pack_with_rule(anchor: Anchor, offset: MusicalTime) -> CuePack {
    let mut pack = CuePack::new("p", "P");
    pack.rules.push(PlacementRule {
        id: "rule".into(),
        item_ids: vec!["item".into()],
        anchor,
        offset,
    });
    pack
}

fn section(kind: MarkerKind, variant: Option<u8>) -> PortableSection {
    PortableSection { kind, variant }
}

fn plan(anchor: Anchor, offset: MusicalTime) -> Vec<f64> {
    let song = sections_song();
    plan_rules(&pack_with_rule(anchor, offset), &song, &["r1".to_string()])
        .iter()
        .map(|placement| placement.at_source_seconds)
        .collect()
}

#[test]
fn plan_rules_places_by_section_and_occurrence() {
    let zero = MusicalTime::zero();
    let chorus = section(MarkerKind::Chorus, None);

    assert_eq!(
        plan(Anchor::Section { section: chorus, occurrence: Occurrence::All }, zero),
        vec![16.0, 32.0, 48.0]
    );
    assert_eq!(
        plan(Anchor::Section { section: chorus, occurrence: Occurrence::Nth { n: 2 } }, zero),
        vec![32.0]
    );
    assert_eq!(
        plan(Anchor::Section { section: chorus, occurrence: Occurrence::Last }, zero),
        vec![48.0]
    );
    // Una regla con variante solo casa con esa variante.
    assert_eq!(
        plan(
            Anchor::Section { section: section(MarkerKind::Verse, Some(2)), occurrence: Occurrence::All },
            zero
        ),
        vec![24.0]
    );
    // Sin variante casa con los versos numerados.
    assert_eq!(
        plan(
            Anchor::Section { section: section(MarkerKind::Verse, None), occurrence: Occurrence::All },
            zero
        ),
        vec![8.0, 24.0]
    );
    // Nth fuera de rango no coloca nada (no inventa).
    assert!(plan(
        Anchor::Section { section: chorus, occurrence: Occurrence::Nth { n: 9 } },
        zero
    )
    .is_empty());
}

#[test]
fn plan_rules_offsets_and_song_anchors() {
    let chorus = Anchor::Section {
        section: section(MarkerKind::Chorus, None),
        occurrence: Occurrence::Nth { n: 1 },
    };
    // 120 BPM: un pulso = 0,5 s. -1 pulso cae un pulso antes.
    assert_eq!(plan(chorus.clone(), MusicalTime::Quarters { count: -1.0 }), vec![15.5]);
    assert_eq!(plan(chorus.clone(), MusicalTime::Quarters { count: 2.0 }), vec![17.0]);
    assert_eq!(plan(chorus, MusicalTime::Seconds { seconds: -0.25 }), vec![15.75]);
    assert_eq!(plan(Anchor::SongStart, MusicalTime::zero()), vec![0.0]);
    assert_eq!(plan(Anchor::SongEnd, MusicalTime::zero()), vec![200.0]);
    assert_eq!(
        plan(Anchor::SectionText { text: "Sección b".into() }, MusicalTime::zero()),
        vec![40.0]
    );
}

#[test]
fn plan_rules_lists_every_item_per_region_in_order() {
    let mut song = sections_song();
    song.regions.push(region("r2", 200.0, 300.0, None));
    song.section_markers
        .push(marker("m-c-late", MarkerKind::Chorus, None, 220.0));
    let mut pack = pack_with_rule(
        Anchor::Section {
            section: section(MarkerKind::Chorus, None),
            occurrence: Occurrence::Last,
        },
        MusicalTime::zero(),
    );
    pack.rules[0].item_ids = vec!["a".into(), "b".into()];
    let placements = plan_rules(&pack, &song, &["r1".to_string(), "r2".to_string(), "nope".to_string()]);
    let summary: Vec<(&str, &str, f64)> = placements
        .iter()
        .map(|p| (p.region_id.as_str(), p.item_id.as_str(), p.at_source_seconds))
        .collect();
    assert_eq!(
        summary,
        vec![("r1", "a", 48.0), ("r1", "b", 48.0), ("r2", "a", 220.0), ("r2", "b", 220.0)]
    );
    assert!(placements.iter().all(|p| p.rule_id == "rule"));
}

// Unidad de tiempo ----------------------------------------------------------

#[test]
fn a_quarter_note_lasts_the_same_in_6_8_as_in_4_4_and_round_trips() {
    // Ableton y los ficheros MIDI cuentan en negras: en 6/8 una negra son DOS
    // corcheas (el pulso del compás), no una.
    let item = CueItem {
        id: "item".into(),
        name: "Negra".into(),
        group: String::new(),
        color: None,
        body: CueBody::Midi {
            events: vec![PortableMidiEvent {
                at: MusicalTime::Quarters { count: 1.0 },
                channel: None,
                kind: PortableMidiKind::Note {
                    note: 60,
                    velocity: 100,
                    duration: MusicalTime::Quarters { count: 1.0 },
                },
            }],
            lead: None,
        },
        destination: Some(MidiDestination {
            track_name: "Luces".into(),
            port: None,
            channel: None,
        }),
    };
    let common = base_song(120.0);
    let mut six_eight = base_song(120.0);
    six_eight.time_signature = "6/8".into();
    let in_common = resolve_midi_clip(&item, &common, 0.0);
    let in_six_eight = resolve_midi_clip(&item, &six_eight, 0.0);
    // 120 BPM = 0,5 s por negra, con la firma que sea.
    close(in_common.events[0].at_seconds, 0.5);
    close(in_six_eight.events[0].at_seconds, 0.5);
    close(in_common.events[0].duration_seconds(), 0.5);
    close(in_six_eight.events[0].duration_seconds(), 0.5);

    // Y ida y vuelta en 6/8: lo guardado en 6/8 vuelve igual.
    round_trip_in(&six_eight, 3.0);
    let captured = midi_clip_to_item(&six_eight, &sample_clip(0.0), "item", "");
    let CueBody::Midi { events, .. } = &captured.body else { unreachable!() };
    // El clip de muestra tiene una nota de 0,7 s y 120 BPM: 1,4 negras.
    let PortableMidiKind::Note { duration, .. } = &events[0].kind else { panic!() };
    assert!(matches!(duration, MusicalTime::Quarters { count } if (*count - 1.4).abs() < 1e-9));
}

// Pads ----------------------------------------------------------------------

#[test]
fn a_pad_matches_by_id_then_by_name_then_is_unresolved() {
    let action = |id: &str, name: &str| PortableAction::SetPad {
        enabled: true,
        pad: PadRef { pad_id: id.into(), name: name.into() },
        pad_key: 0,
        volume: 0.7,
        output: "master".into(),
        fade_in_seconds: None,
        fade_out_seconds: None,
    };
    let item = |id: &str, name: &str| CueItem {
        id: "i".into(),
        name: "Pad".into(),
        group: String::new(),
        color: None,
        body: CueBody::Automation { actions: vec![action(id, name)], max_runs: None, lead: None },
        destination: None,
    };
    let song = base_song(120.0);
    let installed = vec![("organic".to_string(), "Organic".to_string())];
    let resolve = |item: &CueItem, pads: Option<&[(String, String)]>| {
        let mut ctx = ResolveContext::new(&[]);
        ctx.pads = pads;
        resolve_item(item, &song, "r1", 0.0, &ctx, &id_maker())
    };
    let pad_of = |resolution: &Resolution| match &resolution.resolved {
        Some(Resolved::Automation { cue, .. }) => match cue.actions.first() {
            Some(AutomationAction::SetPad { pad_id, .. }) => Some(pad_id.clone()),
            _ => None,
        },
        _ => None,
    };
    assert_eq!(pad_of(&resolve(&item("organic", "x"), Some(&installed))).as_deref(), Some("organic"));
    assert_eq!(pad_of(&resolve(&item("otro", "ORGANIC"), Some(&installed))).as_deref(), Some("organic"));
    let missing = resolve(&item("nada", "Nada"), Some(&installed));
    assert_eq!(pad_of(&missing), None);
    assert_eq!(missing.unresolved.len(), 1);
    assert_eq!(missing.unresolved[0].kind, UnresolvedKind::Pad);
    // Sin catálogo conocido el id pasa tal cual.
    assert_eq!(pad_of(&resolve(&item("nada", "Nada"), None)).as_deref(), Some("nada"));
}

// Reglas a partir de una canción montada ------------------------------------

fn entry(item: &str, at: f64) -> InferEntry {
    InferEntry { item_id: item.into(), at_seconds: at }
}

fn only_rule(rules: &[PlacementRule]) -> &PlacementRule {
    assert_eq!(rules.len(), 1, "{rules:?}");
    &rules[0]
}

#[test]
fn infer_rules_fuses_equal_items_on_every_chorus_into_all() {
    let song = sections_song();
    let rules = infer_rules(&song, "r1", &[entry("x", 16.0), entry("x", 32.0), entry("x", 48.0)], &id_maker());
    let rule = only_rule(&rules);
    assert_eq!(rule.item_ids, vec!["x".to_string()]);
    assert!(matches!(
        rule.anchor,
        Anchor::Section { occurrence: Occurrence::All, section } if section.kind == MarkerKind::Chorus
    ));
    assert_eq!(rule.offset, MusicalTime::zero());
}

#[test]
fn infer_rules_gives_one_nth_per_chorus_when_not_all_are_covered() {
    let song = sections_song();
    let rules = infer_rules(&song, "r1", &[entry("x", 16.0), entry("x", 48.0)], &id_maker());
    assert_eq!(rules.len(), 2);
    let nths: Vec<u8> = rules
        .iter()
        .map(|rule| match rule.anchor {
            Anchor::Section { occurrence: Occurrence::Nth { n }, .. } => n,
            ref other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(nths, vec![1, 3]);
}

#[test]
fn infer_rules_offsets_from_the_marker_before_and_snaps_close_ones() {
    let song = sections_song();
    // Una negra (0,5 s a 120 BPM) antes del puente: ancla la 2.ª aparición del
    // coro, a +15 negras (offset positivo desde la marca ANTERIOR).
    let rules = infer_rules(&song, "r1", &[entry("x", 39.5)], &id_maker());
    let rule = only_rule(&rules);
    assert!(matches!(
        rule.anchor,
        Anchor::Section { occurrence: Occurrence::Nth { n: 2 }, section } if section.kind == MarkerKind::Chorus
    ));
    assert!(matches!(rule.offset, MusicalTime::Quarters { count } if (count - 15.0).abs() < 1e-6));

    // A menos de 1/16 de negra del puente, aunque sea justo antes: sobre él.
    let rules = infer_rules(&song, "r1", &[entry("x", 40.0 - 0.01)], &id_maker());
    let rule = only_rule(&rules);
    assert!(matches!(rule.anchor, Anchor::Section { section, .. } if section.kind == MarkerKind::Bridge));
    assert_eq!(rule.offset, MusicalTime::zero());
}

#[test]
fn infer_rules_anchors_to_song_start_before_the_first_marker() {
    let mut song = sections_song();
    song.section_markers.retain(|m| m.start_seconds >= 8.0);
    let rules = infer_rules(&song, "r1", &[entry("x", 3.0)], &id_maker());
    let rule = only_rule(&rules);
    assert_eq!(rule.anchor, Anchor::SongStart);
    assert!(matches!(rule.offset, MusicalTime::Quarters { count } if (count - 6.0).abs() < 1e-6));
}

#[test]
fn from_reference_is_optional_and_round_trips() {
    let mut pack = CuePack::new("p", "Cues");
    let json = serde_json::to_string(&pack).unwrap();
    assert!(!json.contains("fromReference"));
    pack.from_reference = Some("Canción".into());
    let back: CuePack = serde_json::from_str(&serde_json::to_string(&pack).unwrap()).unwrap();
    assert_eq!(back.from_reference.as_deref(), Some("Canción"));
    let old: CuePack = serde_json::from_str(&json).unwrap();
    assert_eq!(old.from_reference, None);
}
