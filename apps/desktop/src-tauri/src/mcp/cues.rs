//! MIDI cues and automation cues for the assistant (plan mcp-server, step 08).
//! Everything goes through the cue-library engine: the tool builds a PORTABLE
//! item (tracks, marks and scenes by NAME, time in quarters, never session
//! ids) and `place_cue_items` / `apply_cue_pack` resolve and place it in ONE
//! undo step. A reference that does not match anything is reported and
//! nothing is placed (cue-library D5): the assistant decides what to do.

use libretracks_core::automation::{AutomationAction, AutomationTransition, AutomationTransitionMode, SceneMode};
use libretracks_core::cue_library::{
    CueBody, CueItem, MarkerRef, MidiDestination, MusicalTime, PortableAction, PortableJumpTarget,
    PortableMidiEvent, PortableMidiKind, SceneRef, TrackRef,
};
use libretracks_core::lead_time::LeadTime;
use libretracks_core::model::{Song, SongRegion, TrackKind};
use libretracks_mcp::{PathGuard, ToolResult};
use serde_json::{json, Value};

use super::musical::{bar_and_beat, resolve_position, At};
use super::plans::{Plan, Planned, Step};
use super::resolve::{resolve_sections, resolve_song, resolve_track, songs_in_order};
use super::tracks::db_to_gain;
use crate::state::MAX_TRACK_GAIN;

const MAX_EVENTS: usize = 512;
const MAX_ACTIONS: usize = 64;
const MAX_SPOTS: usize = 64;

fn fail<T>(message: impl Into<String>) -> Result<T, ToolResult> {
    Err(ToolResult::error(message))
}

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, ToolResult> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolResult::error(format!("Missing required text argument '{key}'")))
}

fn in_range(value: &Value, key: &str, low: f64, high: f64) -> Result<Option<f64>, ToolResult> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_f64() {
            Some(n) if n.is_finite() && (low..=high).contains(&n) => Ok(Some(n)),
            _ => fail(format!("'{key}' must be a number from {low} to {high}")),
        },
    }
}

fn byte(value: &Value, key: &str, default: Option<u8>) -> Result<u8, ToolResult> {
    match in_range(value, key, 0.0, 127.0)? {
        Some(n) => Ok(n as u8),
        None => default.ok_or_else(|| ToolResult::error(format!("Missing '{key}' (0 to 127)"))),
    }
}

fn channel(value: &Value) -> Result<Option<u8>, ToolResult> {
    Ok(in_range(value, "channel", 1.0, 16.0)?.map(|n| n as u8))
}

pub fn song_of<'a>(song: &'a Song, args: &Value) -> Result<&'a SongRegion, ToolResult> {
    resolve_song(song, text(args, "song")?).map_err(|e| ToolResult::error(e.message()))
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn lead_of(args: &Value) -> Result<Option<LeadTime>, ToolResult> {
    let Some(lead) = args.get("lead").filter(|l| !l.is_null()) else {
        return Ok(None);
    };
    if let Some(n) = in_range(lead, "beats", 0.0, 600.0)? {
        return Ok(Some(LeadTime::Beats { count: n }));
    }
    if let Some(n) = in_range(lead, "bars", 0.0, 600.0)? {
        return Ok(Some(LeadTime::Bars { count: n }));
    }
    if let Some(n) = in_range(lead, "seconds", 0.0, 600.0)? {
        return Ok(Some(LeadTime::Seconds { seconds: n }));
    }
    fail("'lead' is {beats: n}, {bars: n} or {seconds: n}")
}

// ---- MIDI -------------------------------------------------------------------

fn midi_event(raw: &Value, index: usize) -> Result<PortableMidiEvent, ToolResult> {
    let at = in_range(raw, "at", 0.0, 4096.0)?.unwrap_or(0.0);
    let kind = match raw.get("type").and_then(Value::as_str) {
        Some("note") => PortableMidiKind::Note {
            note: byte(raw, "note", None)?,
            velocity: byte(raw, "velocity", Some(100))?.max(1),
            duration: MusicalTime::Quarters {
                count: in_range(raw, "beats", 0.01, 4096.0)?.unwrap_or(0.5),
            },
        },
        Some("cc") => PortableMidiKind::ControlChange {
            controller: byte(raw, "controller", None)?,
            value: byte(raw, "value", None)?,
        },
        Some("program") => PortableMidiKind::ProgramChange {
            program: byte(raw, "program", None)?,
        },
        _ => return fail(format!("events[{index}].type must be 'note', 'cc' or 'program'")),
    };
    Ok(PortableMidiEvent {
        at: MusicalTime::Quarters { count: at },
        channel: channel(raw)?,
        kind,
    })
}

/// A MIDI cue as a portable item. Times are quarter notes from the placement
/// point, so they keep their musical length at any tempo.
pub fn midi_item(args: &Value) -> Result<CueItem, ToolResult> {
    let name = text(args, "name")?;
    let events = args
        .get("events")
        .and_then(Value::as_array)
        .filter(|e| !e.is_empty())
        .ok_or_else(|| ToolResult::error("'events' must list at least one MIDI event"))?;
    if events.len() > MAX_EVENTS {
        return fail(format!("At most {MAX_EVENTS} events per cue"));
    }
    let events = events
        .iter()
        .enumerate()
        .map(|(i, e)| midi_event(e, i))
        .collect::<Result<Vec<_>, _>>()?;
    let destination = args
        .get("destination")
        .filter(|d| d.is_object())
        .ok_or_else(|| ToolResult::error("'destination' is {track, port?, channel?}: the MIDI track that sends it"))?;
    Ok(CueItem {
        id: format!("mcp-{}", slug(name)),
        name: name.to_string(),
        group: args.get("group").and_then(Value::as_str).unwrap_or_default().to_string(),
        color: None,
        body: CueBody::Midi { events, lead: lead_of(args)? },
        destination: Some(MidiDestination {
            track_name: text(destination, "track")?.to_string(),
            port: destination.get("port").and_then(Value::as_str).map(str::to_string),
            channel: channel(destination)?,
        }),
    })
}

// ---- automation -------------------------------------------------------------

fn track_ref(song: &Song, region: &SongRegion, raw: &Value) -> Result<TrackRef, ToolResult> {
    let name = text(raw, "track")?;
    // A track that exists keeps its real name and kind; one that does not is
    // passed on as written so the engine reports it instead of guessing.
    Ok(match resolve_track(song, region, name) {
        Ok(track) => TrackRef { name: track.name.clone(), kind: track.kind, aliases: Vec::new() },
        Err(_) => TrackRef { name: name.to_string(), kind: TrackKind::Audio, aliases: Vec::new() },
    })
}

fn action(song: &Song, region: &SongRegion, raw: &Value, index: usize) -> Result<PortableAction, ToolResult> {
    let flag = |key: &str| raw.get(key).and_then(Value::as_bool);
    Ok(match raw.get("type").and_then(Value::as_str) {
        Some("jump") => {
            let target = if let Some(marker) = raw.get("marker").and_then(Value::as_str) {
                PortableJumpTarget::Marker {
                    marker: MarkerRef { section: None, name: marker.trim().to_string(), occurrence: 1 },
                }
            } else if let Some(name) = raw.get("song").and_then(Value::as_str) {
                PortableJumpTarget::Song { name: name.trim().to_string() }
            } else {
                return fail(format!("actions[{index}]: a jump needs 'marker' (a section name) or 'song'"));
            };
            let transition = match in_range(raw, "fadeOutSeconds", 0.0, 60.0)? {
                Some(seconds) => AutomationTransition {
                    mode: AutomationTransitionMode::FadeOut,
                    duration_seconds: Some(seconds),
                },
                None => AutomationTransition::default(),
            };
            PortableAction::Jump { target, transition, mix_scene: None }
        }
        Some("mute") => PortableAction::SetTrackMute {
            track: track_ref(song, region, raw)?,
            muted: flag("muted").unwrap_or(true),
        },
        Some("solo") => PortableAction::SetTrackSolo {
            track: track_ref(song, region, raw)?,
            solo: flag("solo").unwrap_or(true),
        },
        Some("mix") => {
            let db = in_range(raw, "volumeDb", -120.0, 10.0)?;
            let pan = in_range(raw, "pan", -1.0, 1.0)?;
            if db.is_none() && pan.is_none() {
                return fail(format!("actions[{index}]: a mix action needs 'volumeDb' (up to +10) or 'pan'"));
            }
            PortableAction::SetTrackMix {
                track: track_ref(song, region, raw)?,
                volume: db.map(|d| db_to_gain(d).min(MAX_TRACK_GAIN)),
                pan,
                ramp_seconds: in_range(raw, "rampSeconds", 0.0, 60.0)?,
            }
        }
        Some("songVolume") => {
            let Some(db) = in_range(raw, "volumeDb", -120.0, 10.0)? else {
                return fail(format!("actions[{index}]: a songVolume action needs 'volumeDb' (up to +10)"));
            };
            PortableAction::Plain {
                action: AutomationAction::SetSongVolume {
                    volume: db_to_gain(db).min(MAX_TRACK_GAIN),
                    ramp_seconds: in_range(raw, "rampSeconds", 0.0, 60.0)?,
                },
            }
        }
        Some("vamp") => PortableAction::Plain {
            action: AutomationAction::StartVamp {
                bars: in_range(raw, "bars", 1.0, 64.0)?.map(|bars| bars.round() as u32),
            },
        },
        Some("eqEnabled") => PortableAction::SetTrackEqEnabled {
            track: track_ref(song, region, raw)?,
            enabled: flag("enabled").unwrap_or(true),
        },
        Some("scene") => PortableAction::ApplyScene {
            scene: SceneRef { name: text(raw, "scene")?.to_string(), scene: None },
            ramp_seconds: in_range(raw, "rampSeconds", 0.0, 60.0)?,
            mode: SceneMode::Apply,
        },
        _ => {
            return fail(format!(
                "actions[{index}].type must be jump, mute, solo, mix, songVolume, eqEnabled, scene or vamp"
            ))
        }
    })
}

pub fn automation_item(song: &Song, region: &SongRegion, args: &Value) -> Result<CueItem, ToolResult> {
    let name = text(args, "name")?;
    let raw = args
        .get("actions")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| ToolResult::error("'actions' must list at least one action"))?;
    if raw.len() > MAX_ACTIONS {
        return fail(format!("At most {MAX_ACTIONS} actions per cue"));
    }
    let actions = raw
        .iter()
        .enumerate()
        .map(|(i, a)| action(song, region, a, i))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(CueItem {
        id: format!("mcp-{}", slug(name)),
        name: name.to_string(),
        group: args.get("group").and_then(Value::as_str).unwrap_or_default().to_string(),
        color: None,
        body: CueBody::Automation {
            actions,
            max_runs: in_range(args, "maxRuns", 1.0, 1000.0)?.map(|n| n as u32),
            lead: lead_of(args)?,
        },
        destination: None,
    })
}

// ---- where ------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct Spot {
    pub at: At,
}

/// Where to place: musical positions, or a section name that means EVERY
/// section it names («Coro» = each chorus), plus an optional offset in beats.
pub fn positions(song: &Song, region: &SongRegion, args: &Value) -> Result<Vec<Spot>, ToolResult> {
    let specs = args
        .get("where")
        .and_then(Value::as_array)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolResult::error("'where' lists the places: {section, offsetBeats?}, {bar, beat?} or {seconds}"))?;
    let mut spots: Vec<Spot> = Vec::new();
    for spec in specs {
        if let Some(query) = spec.get("section").and_then(Value::as_str) {
            let offset = spec.get("offsetBeats").cloned().unwrap_or(json!(0));
            for marker in resolve_sections(song, region, query).map_err(|e| ToolResult::error(e.message()))? {
                let at = resolve_position(song, region, &json!({"section": marker.id, "offsetBeats": offset}))
                    .map_err(ToolResult::error)?;
                spots.push(Spot { at });
            }
        } else {
            spots.push(Spot { at: resolve_position(song, region, spec).map_err(ToolResult::error)? });
        }
    }
    spots.sort_by(|a, b| a.at.view.total_cmp(&b.at.view));
    spots.dedup_by(|a, b| (a.at.view - b.at.view).abs() < 1e-6);
    if spots.len() > MAX_SPOTS {
        return fail(format!("That is {} places; place at most {MAX_SPOTS} at a time", spots.len()));
    }
    Ok(spots)
}

pub fn spot_json(song: &Song, region: &SongRegion, spot: &Spot) -> Value {
    let (bar, beat) = bar_and_beat(song, region, spot.at.source);
    json!({"bar": bar, "beat": beat, "viewSeconds": spot.at.view})
}

/// The `place_cue_items` arguments: one request per place, in one command.
pub fn placement_args(item: &CueItem, spots: &[Spot], assignments: Option<&Value>) -> Value {
    let requests: Vec<Value> = spots
        .iter()
        .map(|s| json!({"item": item, "atSeconds": s.at.view}))
        .collect();
    let mut out = json!({"requests": requests});
    if let Some(a) = assignments.filter(|a| a.is_array()) {
        out["assignments"] = a.clone();
    }
    out
}

// ---- small planners ---------------------------------------------------------

fn one(command: &'static str, args: Value, info: Value) -> Plan {
    Plan { steps: vec![Step::Command { command, args }], info }
}

pub fn create_midi_track(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let name = text(args, "name")?;
    let after = super::resolve::tracks_of(song, region).last().map(|t| t.id.clone());
    Ok(one(
        "create_track",
        json!({"name": name, "kind": TrackKind::Midi, "insertAfterTrackId": after, "parentTrackId": null}),
        json!({"song": region.name, "created": name, "kind": "midi"}),
    ))
}

pub fn set_midi_track_routing(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let track = resolve_track(song, region, text(args, "track")?).map_err(|e| ToolResult::error(e.message()))?;
    if track.kind != TrackKind::Midi {
        return fail(format!("'{}' is not a MIDI track", track.name));
    }
    let port = args.get("port").and_then(Value::as_str).map(str::to_string);
    let channel = channel(args)?;
    if port.is_none() && channel.is_none() {
        return fail("Give 'port' (the MIDI output name) and/or 'channel' (1 to 16)");
    }
    Ok(one(
        "set_midi_track_routing",
        json!({"trackId": track.id, "port": port, "channel": channel}),
        json!({"song": region.name, "track": track.name, "port": port, "channel": channel}),
    ))
}

/// Delete cues by id, whether they are MIDI clips or automation cues.
pub fn delete_cues(song: &Song, automation_ids: &[String], args: &Value) -> Planned {
    let ids: Vec<&str> = args
        .get("ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .filter(|a: &Vec<&str>| !a.is_empty())
        .ok_or_else(|| ToolResult::error("'ids' lists the cue ids to delete (see list_cues)"))?;
    let mut steps = Vec::new();
    for id in &ids {
        if song.midi_clips.iter().any(|c| c.id == *id) {
            steps.push(Step::Command { command: "delete_midi_clip", args: json!({"clipId": id}) });
        } else if automation_ids.iter().any(|c| c == id) {
            steps.push(Step::Command { command: "delete_automation_cue", args: json!({"cueId": id}) });
        } else {
            return fail(format!("No cue with id '{id}'. Call list_cues."));
        }
    }
    Ok(Plan { steps, info: json!({"deleted": ids}) })
}

pub fn move_midi_clip(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let id = text(args, "id")?;
    if !song.midi_clips.iter().any(|c| c.id == id) {
        return fail(format!("No MIDI clip with id '{id}'. Call list_cues."));
    }
    let to = args.get("to").ok_or_else(|| ToolResult::error("'to' is the new position"))?;
    let at = resolve_position(song, region, to).map_err(ToolResult::error)?;
    let target = match args.get("track").and_then(Value::as_str) {
        Some(name) => {
            let t = resolve_track(song, region, name).map_err(|e| ToolResult::error(e.message()))?;
            if t.kind != TrackKind::Midi {
                return fail(format!("'{}' is not a MIDI track", t.name));
            }
            Some(t.id.clone())
        }
        None => None,
    };
    Ok(one(
        "move_midi_clip",
        json!({"clipId": id, "timelineStartSeconds": at.view, "targetTrackId": target}),
        json!({"song": region.name, "moved": id, "to": spot_json(song, region, &Spot { at })}),
    ))
}

pub fn set_automation_track(args: &Value) -> Planned {
    let action = text(args, "action")?;
    let (command, payload) = match action {
        "add" => ("add_automation_track", json!({"afterTrackId": null})),
        "remove" => ("remove_automation_track", json!({})),
        "enable" => ("set_automation_track_enabled", json!({"enabled": true})),
        "disable" => ("set_automation_track_enabled", json!({"enabled": false})),
        other => return fail(format!("action must be add, remove, enable or disable, got '{other}'")),
    };
    Ok(one(command, payload, json!({"action": action})))
}

// ---- library ----------------------------------------------------------------

/// A pack of the library by id or name.
pub fn find_pack(library: &Value, query: &str) -> Result<Value, ToolResult> {
    let wanted = query.trim().to_lowercase();
    let packs = library["packs"].as_array().cloned().unwrap_or_default();
    let exact: Vec<&Value> = packs
        .iter()
        .filter(|p| {
            p["id"].as_str() == Some(query.trim())
                || p["name"].as_str().map(str::to_lowercase).as_deref() == Some(wanted.as_str())
        })
        .collect();
    match exact.as_slice() {
        [one] => Ok((*one).clone()),
        [] => fail(format!(
            "No pack '{query}'. Packs: {}",
            packs.iter().filter_map(|p| p["name"].as_str()).collect::<Vec<_>>().join(", ")
        )),
        _ => fail(format!("More than one pack is called '{query}': use its id")),
    }
}

/// The songs a pack applies to: the ones named, all of them, or the `song` given.
pub fn region_ids(song: &Song, args: &Value) -> Result<Vec<String>, ToolResult> {
    if args.get("allSongs").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(songs_in_order(song).iter().map(|r| r.id.clone()).collect());
    }
    let names: Vec<&str> = match args.get("songs").and_then(Value::as_array) {
        Some(list) => list.iter().filter_map(Value::as_str).collect(),
        None => args.get("song").and_then(Value::as_str).into_iter().collect(),
    };
    if names.is_empty() {
        return fail("Say which songs: 'songs' (names), 'song', or allSongs: true");
    }
    names
        .into_iter()
        .map(|n| resolve_song(song, n).map(|r| r.id.clone()).map_err(|e| ToolResult::error(e.message())))
        .collect()
}

pub fn pack_summary(pack: &Value) -> Value {
    json!({
        "id": pack["id"], "name": pack["name"],
        "items": pack["items"].as_array().map(|items| items.iter().map(|x| {
            json!({"id": x["id"], "name": x["name"], "group": x["group"], "type": x["body"]["type"]})
        }).collect::<Vec<_>>()),
        "rules": pack["rules"].as_array().map_or(0, Vec::len),
    })
}

/// Paths of `.ltcues`, `.mid`, `.als`, `.alc` files, all inside the allowed roots.
pub fn import_paths(args: &Value, guard: &PathGuard) -> Result<Vec<String>, ToolResult> {
    let files = args
        .get("files")
        .and_then(Value::as_array)
        .filter(|f| !f.is_empty())
        .ok_or_else(|| ToolResult::error("'files' lists the paths to read (.ltcues, .mid, .als, .alc)"))?;
    files
        .iter()
        .filter_map(Value::as_str)
        .map(|p| guard.check(p).map(|path| path.to_string_lossy().to_string()).map_err(ToolResult::error))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::musical::tests::song_with;
    use super::*;
    use libretracks_core::lead_time::LeadGrid;

    fn song_three_choruses() -> Song {
        song_with(json!({"sectionMarkers": [
            {"id": "m1", "name": "Verse 1", "startSeconds": 100.0, "digit": null, "kind": "verse", "variant": 1},
            {"id": "m2", "name": "Chorus", "startSeconds": 120.0, "digit": null, "kind": "chorus"},
            {"id": "m3", "name": "Chorus", "startSeconds": 160.0, "digit": null, "kind": "chorus"},
            {"id": "m4", "name": "Chorus", "startSeconds": 200.0, "digit": null, "kind": "chorus"},
        ], "tracks": [{"id": "t1", "name": "Guitarra", "kind": "audio", "songRegionId": "r1", "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false}]}))
    }

    fn propresenter() -> Value {
        json!({"name": "Siguiente", "events": [{"type": "note", "note": 60, "velocity": 100, "beats": 1}],
               "destination": {"track": "ProPresenter", "port": "loopMIDI", "channel": 1}})
    }

    // C1: a cue «in every Chorus» of a song with 3 choruses = 3 requests in ONE
    // command, so one undo step.
    #[test]
    fn a_cue_in_every_chorus_is_three_requests_in_one_command() {
        let song = song_three_choruses();
        let region = &song.regions[0];
        let item = midi_item(&propresenter()).unwrap();
        let spots = positions(&song, region, &json!({"where": [{"section": "Coro"}]})).unwrap();
        assert_eq!(spots.len(), 3);
        let args = placement_args(&item, &spots, None);
        assert_eq!(args["requests"].as_array().unwrap().len(), 3);
        assert_eq!(args["requests"][1]["atSeconds"], 160.0);
        // «último Coro» and an offset use the same resolver as everywhere.
        let last = positions(&song, region, &json!({"where": [{"section": "último Coro", "offsetBeats": -2}]})).unwrap();
        assert_eq!(last.len(), 1);
        assert!((last[0].at.view - 199.0).abs() < 1e-6, "{:?}", last[0]);
        // The same place twice is placed once.
        let twice = positions(&song, region, &json!({"where": [{"bar": 11}, {"seconds": 20}]})).unwrap();
        assert_eq!(twice.len(), 1);
    }

    // C2 (assistant side): a missing track is passed on by name so the engine
    // can report it; the tool never invents it.
    #[test]
    fn an_action_on_a_missing_track_keeps_the_name_for_the_report() {
        let song = song_three_choruses();
        let region = &song.regions[0];
        let item = automation_item(&song, region, &json!({"name": "Silencio", "actions": [
            {"type": "mute", "track": "Guitarra"}, {"type": "mute", "track": "Cuatro", "muted": false}]})).unwrap();
        let CueBody::Automation { actions, .. } = item.body else { panic!("automation") };
        assert!(matches!(&actions[0], PortableAction::SetTrackMute { track, muted: true } if track.name == "Guitarra"));
        assert!(matches!(&actions[1], PortableAction::SetTrackMute { track, muted: false } if track.name == "Cuatro"));
    }

    // C5: events are quarter notes, never seconds, so their length is musical.
    #[test]
    fn midi_times_are_quarters_and_keep_their_length_at_70_and_140_bpm() {
        let item = midi_item(&json!({"name": "Nota", "events": [
            {"type": "note", "note": 60, "at": 1, "beats": 2}, {"type": "cc", "controller": 7, "value": 90},
            {"type": "program", "program": 5, "channel": 10}],
            "destination": {"track": "Luces"}})).unwrap();
        let CueBody::Midi { events, .. } = item.body else { panic!("midi") };
        let PortableMidiKind::Note { duration, .. } = &events[0].kind else { panic!("note") };
        assert_eq!(*duration, MusicalTime::Quarters { count: 2.0 });
        assert_eq!(events[0].at, MusicalTime::Quarters { count: 1.0 });
        assert_eq!(events[2].channel, Some(10));
        for (bpm, seconds) in [(70.0, 2.0 * 60.0 / 70.0), (140.0, 2.0 * 60.0 / 140.0)] {
            let song = song_with(json!({"bpm": bpm}));
            let grid = LeadGrid::new(&song);
            let end = duration.seconds_from(&grid, 100.0);
            assert!((end - 100.0 - seconds).abs() < 1e-6, "{bpm}: {end}");
        }
    }

    // C6: a portable item holds names, never session ids.
    #[test]
    fn a_portable_item_carries_no_session_ids() {
        let song = song_three_choruses();
        let region = &song.regions[0];
        let midi = serde_json::to_string(&midi_item(&propresenter()).unwrap()).unwrap();
        let auto = serde_json::to_string(&automation_item(&song, region, &json!({"name": "Salto", "actions": [
            {"type": "jump", "marker": "Coro 2"}, {"type": "scene", "scene": "Solo guitarra"},
            {"type": "mix", "track": "Guitarra", "volumeDb": -6}]})).unwrap()).unwrap();
        for text in [midi, auto] {
            for forbidden in ["trackId", "regionId", "\"t1\"", "\"r1\"", "\"m2\""] {
                assert!(!text.contains(forbidden), "{forbidden} in {text}");
            }
        }
    }

    #[test]
    fn bad_input_is_refused_with_what_to_fix() {
        let song = song_three_choruses();
        let region = &song.regions[0];
        for bad in [
            json!({"name": "x", "events": [], "destination": {"track": "T"}}),
            json!({"name": "x", "events": [{"type": "note", "note": 200}], "destination": {"track": "T"}}),
            json!({"name": "x", "events": [{"type": "cc", "controller": 7}], "destination": {"track": "T"}}),
            json!({"name": "x", "events": [{"type": "note", "note": 60}]}),
            json!({"name": "x", "events": [{"type": "note", "note": 60, "channel": 17}], "destination": {"track": "T"}}),
        ] {
            assert!(midi_item(&bad).is_err(), "{bad}");
        }
        assert!(automation_item(&song, region, &json!({"name": "x", "actions": [{"type": "mix", "track": "Guitarra", "volumeDb": 12}]})).is_err());
        assert!(automation_item(&song, region, &json!({"name": "x", "actions": [{"type": "songVolume"}]})).is_err());
        let item = automation_item(&song, region, &json!({"name": "x", "actions": [
            {"type": "songVolume", "volumeDb": 0, "rampSeconds": 2}]})).unwrap();
        let CueBody::Automation { actions, .. } = &item.body else { panic!("automation") };
        assert_eq!(actions[0], PortableAction::Plain {
            action: AutomationAction::SetSongVolume { volume: 1.0, ramp_seconds: Some(2.0) },
        });
        assert!(automation_item(&song, region, &json!({"name": "x", "actions": [{"type": "jump"}]})).is_err());
        assert!(automation_item(&song, region, &json!({"name": "x", "actions": [{"type": "teleport"}]})).is_err());
        assert!(positions(&song, region, &json!({})).is_err());
        assert!(positions(&song, region, &json!({"where": [{"section": "Puente"}]})).is_err());
    }

    #[test]
    fn deleting_and_moving_check_the_ids_first() {
        let song = song_with(json!({"midiClips": [{"id": "c1", "trackId": "t9", "timelineStartSeconds": 110.0, "name": "n", "events": []}]}));
        let plan = delete_cues(&song, &["a1".to_string()], &json!({"ids": ["c1", "a1"]})).unwrap();
        assert_eq!(plan.steps.len(), 2);
        assert!(delete_cues(&song, &[], &json!({"ids": ["zz"]})).is_err());
        assert!(delete_cues(&song, &[], &json!({})).is_err());
        let moved = move_midi_clip(&song, &json!({"song": "Uno", "id": "c1", "to": {"bar": 3}})).unwrap();
        let Step::Command { args, .. } = &moved.steps[0] else { panic!("command") };
        assert_eq!(args["timelineStartSeconds"], 104.0);
        assert!(move_midi_clip(&song, &json!({"song": "Uno", "id": "nope", "to": {"bar": 3}})).is_err());
    }

    #[test]
    fn packs_are_found_by_name_or_id_and_songs_by_name() {
        let library = json!({"packs": [{"id": "p1", "name": "Luces"}, {"id": "p2", "name": "Letra"}]});
        assert_eq!(find_pack(&library, "luces").unwrap()["id"], "p1");
        assert_eq!(find_pack(&library, "p2").unwrap()["name"], "Letra");
        assert!(find_pack(&library, "otro").unwrap_err().value.to_string().contains("Luces"));
        let song = song_with(json!({}));
        assert_eq!(region_ids(&song, &json!({"songs": ["Uno"]})).unwrap(), vec!["r1"]);
        assert_eq!(region_ids(&song, &json!({"allSongs": true})).unwrap(), vec!["r1"]);
        assert!(region_ids(&song, &json!({})).is_err());
    }

    // C7: a file outside the allowed roots is refused.
    #[test]
    fn cue_files_must_be_inside_the_allowed_roots() {
        let base = std::env::temp_dir().join(format!("lt-cues-{}", std::process::id()));
        let (root, outside) = (base.join("in"), base.join("out"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("a.ltcues"), b"x").unwrap();
        std::fs::write(outside.join("b.ltcues"), b"x").unwrap();
        let guard = PathGuard::from_roots(vec![root.clone()]);
        assert!(import_paths(&json!({"files": [root.join("a.ltcues").to_str().unwrap()]}), &guard).is_ok());
        assert!(import_paths(&json!({"files": [outside.join("b.ltcues").to_str().unwrap()]}), &guard).is_err());
        assert!(import_paths(&json!({}), &guard).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn routing_needs_a_midi_track() {
        let song = song_with(json!({"tracks": [
            {"id": "t1", "name": "Guitarra", "kind": "audio", "songRegionId": "r1", "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false},
            {"id": "t2", "name": "Luces", "kind": "midi", "songRegionId": "r1", "parentTrackId": null, "volume": 1.0, "pan": 0.0, "muted": false, "solo": false}]}));
        assert!(set_midi_track_routing(&song, &json!({"song": "Uno", "track": "Guitarra", "channel": 2})).is_err());
        assert!(set_midi_track_routing(&song, &json!({"song": "Uno", "track": "Luces"})).is_err());
        let ok = set_midi_track_routing(&song, &json!({"song": "Uno", "track": "Luces", "port": "loopMIDI", "channel": 2})).unwrap();
        let Step::Command { args, .. } = &ok.steps[0] else { panic!("command") };
        assert_eq!(args["trackId"], "t2");
    }
}
