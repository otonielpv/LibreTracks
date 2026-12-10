//! Transport tools for the assistant (plan mcp-server, step 09): try what was
//! built (play a section, jump, check a vamp) at Controller level. Names in,
//! commands out, pure and tested without an app. One call, one effect: no
//! polling and no session. They never touch the audio devices.
//!
//! The live guard (D8) does not live here: it blocks the EDITING tools while
//! the transport plays (`McpRuntime::check_call`); these Controller tools
//! keep working, which is what lets the assistant stop playback first.

use libretracks_core::model::Song;
use libretracks_mcp::ToolResult;
use serde_json::{json, Value};

use super::musical::{bar_and_beat, resolve_position, At};
use super::plans::{Plan, Planned, Step};
use super::resolve::{resolve_section, resolve_song, songs_in_order};

fn fail<T>(message: impl Into<String>) -> Result<T, ToolResult> {
    Err(ToolResult::error(message))
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolResult> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolResult::error(format!("Missing required text argument '{key}'")))
}

fn one(command: &'static str, args: Value, info: Value) -> Plan {
    Plan { steps: vec![Step::Command { command, args }], info }
}

/// `play`, `pause` and `stop` take no arguments.
pub fn simple(tool: &str) -> Option<Plan> {
    let command = match tool {
        "play" => "play_transport",
        "pause" => "pause_transport",
        "stop" => "stop_transport",
        "cancel_jump" => "cancel_marker_jump",
        _ => return None,
    };
    Some(one(command, json!({}), json!({"done": tool})))
}

/// Move the playhead to a bar, a section or a time of a song.
pub fn seek(song: &Song, args: &Value) -> Planned {
    let region = resolve_song(song, text(args, "song")?).map_err(|e| ToolResult::error(e.message()))?;
    let to = args
        .get("to")
        .ok_or_else(|| ToolResult::error("'to' is {bar, beat?}, {section, offsetBeats?} or {seconds}"))?;
    let at = resolve_position(song, region, to).map_err(ToolResult::error)?;
    let (bar, beat) = bar_and_beat(song, region, at.source);
    Ok(one(
        "seek_transport",
        json!({"positionSeconds": at.view}),
        json!({"song": region.name, "bar": bar, "beat": beat}),
    ))
}

/// Jump to a section by name. Several matches or none: the candidates, no jump.
pub fn jump_to_section(song: &Song, args: &Value) -> Planned {
    let region = resolve_song(song, text(args, "song")?).map_err(|e| ToolResult::error(e.message()))?;
    let marker = resolve_section(song, region, text(args, "section")?).map_err(|e| ToolResult::error(e.message()))?;
    Ok(one(
        "schedule_marker_jump",
        json!({"targetMarkerId": marker.id}),
        json!({"song": region.name, "section": marker.name,
               "note": "The jump happens when the app's jump setting says (now, next bar...)."}),
    ))
}

pub fn jump_to_song(song: &Song, args: &Value) -> Planned {
    let region = resolve_song(song, text(args, "song")?).map_err(|e| ToolResult::error(e.message()))?;
    Ok(one(
        "schedule_region_jump",
        json!({"targetRegionId": region.id}),
        json!({"song": region.name}),
    ))
}

/// Vamp: hold a section (or a number of bars) until the user releases it.
pub fn toggle_vamp(args: &Value) -> Planned {
    let mode = match args.get("mode").and_then(Value::as_str).unwrap_or("section") {
        m @ ("section" | "section_marker" | "cue" | "bars") => m,
        other => return fail(format!("mode must be section, section_marker, cue or bars, got '{other}'")),
    };
    let bars = match args.get("bars") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64() {
            Some(n) if (1..=64).contains(&n) => Some(n),
            _ => return fail("'bars' must be a whole number from 1 to 64"),
        },
    };
    Ok(one("toggle_vamp", json!({"mode": mode, "bars": bars}), json!({"mode": mode, "bars": bars})))
}

/// What the assistant needs to know about the transport: state, where it is
/// (song, bar, beat), what is pending. The snapshot itself is far larger.
pub fn describe(song: &Song, snapshot: &Value) -> Value {
    let view = snapshot["positionSeconds"].as_f64().unwrap_or(0.0);
    let at = At::from_view(song, view);
    let region = songs_in_order(song)
        .into_iter()
        .find(|r| at.source >= r.start_seconds && at.source < r.end_seconds);
    let position = region.map(|r| {
        let (bar, beat) = bar_and_beat(song, r, at.source);
        json!({"song": r.name, "bar": bar, "beat": beat})
    });
    json!({
        "state": snapshot["playbackState"],
        "position": position,
        "section": snapshot["currentMarker"]["name"],
        "pendingJump": snapshot["pendingMarkerJump"].as_object().map(|j| json!({
            "section": j.get("targetMarkerName"), "when": j.get("trigger"),
        })),
        "vampActive": !snapshot["activeVamp"].is_null(),
        "fadingToStop": snapshot["fadingToStop"],
        "songGapVamp": snapshot["songGapVamp"],
    })
}

#[cfg(test)]
mod tests {
    use super::super::musical::tests::song_with;
    use super::*;

    fn song() -> Song {
        song_with(json!({"sectionMarkers": [
            {"id": "m1", "name": "Verse 1", "startSeconds": 100.0, "digit": null, "kind": "verse", "variant": 1},
            {"id": "m2", "name": "Chorus", "startSeconds": 120.0, "digit": null, "kind": "chorus", "variant": 1},
            {"id": "m3", "name": "Chorus 2", "startSeconds": 160.0, "digit": null, "kind": "chorus", "variant": 2},
        ]}))
    }

    fn command(plan: &Plan) -> (&'static str, &Value) {
        match &plan.steps[0] {
            Step::Command { command, args } => (command, args),
            _ => panic!("a command"),
        }
    }

    // C2: «Coro 2» jumps to that mark; an ambiguous or unknown name gives
    // candidates and no jump.
    #[test]
    fn jump_to_section_names_one_mark_or_returns_candidates() {
        let song = song();
        let plan = jump_to_section(&song, &json!({"song": "Uno", "section": "Coro 2"})).unwrap();
        let (name, args) = command(&plan);
        assert_eq!((name, args["targetMarkerId"].as_str()), ("schedule_marker_jump", Some("m3")));

        let ambiguous = jump_to_section(&song, &json!({"song": "Uno", "section": "Coro"})).unwrap_err();
        let text = ambiguous.value.to_string();
        assert!(text.contains("m2") && text.contains("m3"), "{text}");
        assert!(jump_to_section(&song, &json!({"song": "Uno", "section": "Puente"})).is_err());
        assert!(jump_to_section(&song, &json!({"song": "Nada", "section": "Coro 2"})).is_err());
    }

    #[test]
    fn seek_lands_on_the_bar_in_view_seconds_and_reports_it() {
        let song = song();
        let plan = seek(&song, &json!({"song": "Uno", "to": {"bar": 5}})).unwrap();
        let (name, args) = command(&plan);
        assert_eq!(name, "seek_transport");
        assert_eq!(args["positionSeconds"], 108.0); // 120 bpm: 2 s a bar, song at 100
        assert_eq!(plan.info["bar"], 5);
        assert!(seek(&song, &json!({"song": "Uno"})).is_err());
    }

    #[test]
    fn simple_tools_run_one_command_without_arguments() {
        for (tool, expected) in [("play", "play_transport"), ("pause", "pause_transport"), ("stop", "stop_transport")] {
            let plan = simple(tool).unwrap();
            assert_eq!(command(&plan), (expected, &json!({})));
        }
        assert!(simple("delete_song").is_none());
    }

    #[test]
    fn vamp_modes_are_checked_before_calling() {
        let ok = toggle_vamp(&json!({"mode": "bars", "bars": 8})).unwrap();
        assert_eq!(command(&ok).1["bars"], 8);
        assert_eq!(command(&toggle_vamp(&json!({})).unwrap()).1["mode"], "section");
        assert!(toggle_vamp(&json!({"mode": "forever"})).is_err());
        assert!(toggle_vamp(&json!({"mode": "bars", "bars": 0})).is_err());
        assert!(toggle_vamp(&json!({"mode": "bars", "bars": 999})).is_err());
    }

    #[test]
    fn the_transport_answer_is_small_and_speaks_in_songs_and_bars() {
        let song = song();
        let snapshot = json!({
            "playbackState": "playing", "positionSeconds": 108.0,
            "currentMarker": {"id": "m1", "name": "Verse 1"},
            "pendingMarkerJump": {"targetMarkerName": "Chorus 2", "trigger": "nextBar"},
            "activeVamp": null, "fadingToStop": false, "songGapVamp": false,
            "tracksBig": vec!["x"; 1000],
        });
        let described = describe(&song, &snapshot);
        assert_eq!(described["state"], "playing");
        assert_eq!(described["position"], json!({"song": "Uno", "bar": 5, "beat": 1.0}));
        assert_eq!(described["pendingJump"]["section"], "Chorus 2");
        assert_eq!(described["vampActive"], false);
        assert!(!described.to_string().contains("tracksBig"));
    }
}
