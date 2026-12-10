//! Song structure for the assistant (plan mcp-server, step 05): tempo,
//! meter, key, sections, loop and the analysis. Pure planners, like
//! `plans.rs`: names and musical positions in, UI commands out (view
//! seconds, as the UI sends them). Nothing here writes the model.

use libretracks_core::model::{Song, SongRegion};
use libretracks_core::section_vocab::{canonical_section, marker_section_id};
use libretracks_core::MarkerKind;
use serde_json::{json, Value};

use libretracks_mcp::ToolResult;

use super::musical::{bar_and_beat, region_start, resolve_position, At};
use super::plans::{Plan, Planned, Step};
use super::resolve::{markers_of, resolve_section, resolve_song, resolve_track, tracks_of};

fn fail<T>(message: impl Into<String>) -> Result<T, ToolResult> {
    Err(ToolResult::error(message))
}

fn one(command: &'static str, args: Value, info: Value) -> Plan {
    Plan {
        steps: vec![Step::Command { command, args }],
        info,
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolResult> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolResult::error(format!("Missing required text argument '{key}'")))
}

fn song_of<'a>(song: &'a Song, args: &Value) -> Result<&'a SongRegion, ToolResult> {
    resolve_song(song, text(args, "song")?).map_err(|e| ToolResult::error(e.message()))
}

fn number(args: &Value, key: &str) -> Result<f64, ToolResult> {
    args.get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .ok_or_else(|| ToolResult::error(format!("'{key}' must be a number")))
}

/// `at` when given; otherwise the start of the song.
fn position(song: &Song, region: &SongRegion, args: &Value, key: &str) -> Result<At, ToolResult> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(region_start(song, region)),
        Some(value) => resolve_position(song, region, value).map_err(ToolResult::error),
    }
}

fn required_position(song: &Song, region: &SongRegion, args: &Value, key: &str) -> Result<At, ToolResult> {
    match args.get(key) {
        None | Some(Value::Null) => fail(format!("Missing required position '{key}'")),
        Some(value) => resolve_position(song, region, value).map_err(ToolResult::error),
    }
}

fn describe(song: &Song, region: &SongRegion, at: At) -> Value {
    let (bar, beat) = bar_and_beat(song, region, at.source);
    json!({"bar": bar, "beat": beat, "seconds": at.view})
}

// ---- tempo and meter ----------------------------------------------------------

pub fn set_tempo(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let bpm = number(args, "bpm")?;
    if !(20.0..=300.0).contains(&bpm) {
        return fail("bpm must be between 20 and 300");
    }
    let at = position(song, region, args, "at")?;
    Ok(one(
        "upsert_song_tempo_marker",
        json!({"startSeconds": at.view, "bpm": bpm}),
        json!({"song": region.name, "bpm": bpm, "at": describe(song, region, at)}),
    ))
}

/// The ramp flag belongs to a marker and runs to the next one, so the marker
/// must exist (set_tempo creates it).
pub fn set_tempo_ramp(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let at = required_position(song, region, args, "at")?;
    let ramp = args.get("ramp").and_then(Value::as_bool).unwrap_or(true);
    let marker = song
        .tempo_markers
        .iter()
        .find(|m| (m.start_seconds - at.source).abs() < 0.01)
        .ok_or_else(|| {
            let known: Vec<Value> = song
                .tempo_markers
                .iter()
                .filter(|m| m.start_seconds >= region.start_seconds && m.start_seconds < region.end_seconds)
                .map(|m| describe(song, region, At::from_source(song, m.start_seconds)))
                .collect();
            ToolResult::error(format!(
                "There is no tempo marker there. Create it with set_tempo first. Markers in this song: {known:?}"
            ))
        })?;
    Ok(one(
        "set_song_tempo_marker_ramp",
        json!({"markerId": marker.id, "ramp": ramp}),
        json!({"song": region.name, "ramp": ramp, "at": describe(song, region, at), "bpm": marker.bpm}),
    ))
}

fn valid_signature(signature: &str) -> bool {
    let Some((top, bottom)) = signature.split_once('/') else {
        return false;
    };
    let top_ok = top.parse::<u32>().is_ok_and(|n| (1..=32).contains(&n));
    let bottom_ok = bottom.parse::<u32>().is_ok_and(|n| [1, 2, 4, 8, 16, 32].contains(&n));
    top_ok && bottom_ok
}

pub fn set_time_signature(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let signature = text(args, "signature")?;
    if !valid_signature(signature) {
        return fail(format!("'{signature}' is not a time signature (use 4/4, 3/4, 6/8...)"));
    }
    let at = position(song, region, args, "at")?;
    Ok(one(
        "upsert_song_time_signature_marker",
        json!({"startSeconds": at.view, "signature": signature}),
        json!({"song": region.name, "signature": signature, "at": describe(song, region, at)}),
    ))
}

// ---- key ------------------------------------------------------------------------

/// `Dm`, `F#`, `Bb`, `d minor`, `G major` → the app's own spelling (`Dm`,
/// `F#`, `Bb`, `Dm`, `G`).
pub fn normalize_key(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let mut chars = raw.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    if !('A'..='G').contains(&letter) {
        return None;
    }
    let rest: String = chars.collect();
    let (accidental, mode) = match rest.chars().next() {
        Some(c @ ('#' | '♯')) => ("#", &rest[c.len_utf8()..]),
        Some(c @ ('b' | '♭')) => ("b", &rest[c.len_utf8()..]),
        _ => ("", rest.as_str()),
    };
    let minor = match mode.trim().to_lowercase().as_str() {
        "" | "maj" | "major" | "mayor" => false,
        "m" | "min" | "minor" | "menor" => true,
        _ => return None,
    };
    Some(format!("{letter}{accidental}{}", if minor { "m" } else { "" }))
}

pub fn set_song_key(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let key = match args.get("key") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.trim().is_empty() => None,
        Some(Value::String(s)) => Some(
            normalize_key(s)
                .ok_or_else(|| ToolResult::error(format!("'{s}' is not a key. Use a note A-G with # or b and m for minor: C, F#, Bbm, Dm")))?,
        ),
        Some(_) => return fail("'key' must be text, or null to clear it"),
    };
    Ok(one(
        "update_song_region_key",
        json!({"regionId": region.id, "key": key}),
        json!({"song": region.name, "key": key, "previousKey": region.key}),
    ))
}

pub fn transpose_song(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let semitones = number(args, "semitones")?;
    if semitones.fract() != 0.0 || !(-12.0..=12.0).contains(&semitones) {
        return fail("semitones must be a whole number from -12 to 12");
    }
    Ok(one(
        "update_song_region_transpose",
        json!({"regionId": region.id, "transposeSemitones": semitones as i32}),
        json!({"song": region.name, "semitones": semitones as i32, "previous": region.transpose_semitones}),
    ))
}

/// Modulations. The command takes timeline seconds and stores them relative
/// to the song, so they follow it when it moves.
pub fn set_key_changes(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let list = args
        .get("changes")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolResult::error("'changes' must be a list of {at, key} (empty to clear them)"))?;
    let mut changes = Vec::new();
    let mut shown = Vec::new();
    for item in list {
        let key_text = item.get("key").and_then(Value::as_str).unwrap_or_default();
        let key = normalize_key(key_text)
            .ok_or_else(|| ToolResult::error(format!("'{key_text}' is not a key (C, F#, Bbm, Dm...)")))?;
        let at = match item.get("at") {
            Some(value) => resolve_position(song, region, value).map_err(ToolResult::error)?,
            None => return fail("Every change needs 'at'"),
        };
        if at.source <= region.start_seconds + 0.001 {
            return fail("A key change must come after the start of the song; use set_song_key for the first key");
        }
        shown.push(json!({"key": key, "at": describe(song, region, at)}));
        changes.push((at.view, key));
    }
    changes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let payload: Vec<Value> = changes
        .iter()
        .map(|(view, key)| json!({"startSeconds": view, "key": key}))
        .collect();
    Ok(one(
        "set_song_region_key_changes",
        json!({"regionId": region.id, "changes": payload}),
        json!({"song": region.name, "keyChanges": shown}),
    ))
}

pub fn set_song_warp(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let enabled = args
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| ToolResult::error("'enabled' must be true or false"))?;
    let source_bpm = match args.get("sourceBpm") {
        None | Some(Value::Null) => region.warp_source_bpm,
        Some(v) => Some(v.as_f64().filter(|b| (20.0..=300.0).contains(b)).ok_or_else(|| {
            ToolResult::error("sourceBpm must be a number from 20 to 300")
        })?),
    };
    if enabled && source_bpm.is_none() {
        return fail("Warp needs the tempo of the original audio: pass sourceBpm");
    }
    Ok(one(
        "update_song_region_warp",
        json!({"regionId": region.id, "warpEnabled": enabled, "warpSourceBpm": source_bpm}),
        json!({"song": region.name, "warp": enabled, "sourceBpm": source_bpm}),
    ))
}

pub fn set_song_master_gain(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let db = number(args, "db")?;
    let db = db.clamp(-60.0, 6.0);
    let gain = 10f64.powf(db / 20.0);
    Ok(one(
        "update_song_region_master_gain",
        json!({"regionId": region.id, "masterGain": gain}),
        json!({"song": region.name, "db": db, "gain": gain}),
    ))
}

pub fn set_song_loop(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    if args.get("clear").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(one("clear_song_loop", json!({"regionId": region.id}), json!({"song": region.name, "loop": null})));
    }
    let pattern = args
        .get("pattern")
        .filter(|p| p.is_object())
        .ok_or_else(|| ToolResult::error("Give a loop 'pattern' (as the app's loop editor saves it) or clear: true"))?;
    Ok(one(
        "assign_loop_to_song",
        json!({
            "regionId": region.id, "pattern": pattern,
            "autostart": args.get("autostart").and_then(Value::as_bool).unwrap_or(true),
        }),
        json!({"song": region.name, "loop": true}),
    ))
}

// ---- sections -------------------------------------------------------------------

/// What a section name means: «Coro 2» → chorus 2, free text → a custom
/// marker that keeps the text.
fn section_identity(name: &str) -> (MarkerKind, Option<u8>) {
    match canonical_section(name) {
        Some(id) => (id.kind, id.variant),
        None => (MarkerKind::Custom, None),
    }
}

fn kind_token(kind: MarkerKind) -> Value {
    serde_json::to_value(kind).unwrap_or(Value::Null)
}

/// Idempotent: the same section (kind and number) at the same spot is not
/// created twice, and the answer says so. The same numbered section at
/// another spot is an error, not a silent second copy.
pub fn create_section_marker(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let name = text(args, "section")?;
    let at = required_position(song, region, args, "at")?;
    let (kind, variant) = section_identity(name);
    let existing = markers_of(song, region);
    for marker in &existing {
        let same_spot = (marker.start_seconds - at.source).abs() < 0.05;
        let same_section = kind != MarkerKind::Custom
            && marker_section_id(marker).is_some_and(|id| id.kind == kind && id.variant == variant);
        if same_spot && (same_section || marker.name.eq_ignore_ascii_case(name)) {
            return Ok(Plan {
                steps: Vec::new(),
                info: json!({
                    "song": region.name, "section": marker.name, "alreadyExisted": true,
                    "at": describe(song, region, at),
                }),
            });
        }
        if same_section && variant.is_some() {
            let (bar, beat) = bar_and_beat(song, region, marker.start_seconds);
            return fail(format!(
                "'{}' already exists at bar {bar} beat {beat}. Use update_section_marker to move it, or give another number.",
                marker.name
            ));
        }
    }
    Ok(one(
        "create_section_marker",
        json!({
            "startSeconds": at.view,
            "kind": kind_token(kind),
            "variant": variant,
            "name": name,
        }),
        json!({"song": region.name, "section": name, "kind": kind_token(kind), "variant": variant, "at": describe(song, region, at)}),
    ))
}

pub fn update_section_marker(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let marker = resolve_section(song, region, text(args, "section")?).map_err(|e| ToolResult::error(e.message()))?;
    let name = match args.get("name").and_then(Value::as_str).map(str::trim) {
        Some("") => return fail("'name' cannot be empty"),
        Some(n) => n.to_string(),
        None => marker.name.clone(),
    };
    let at = match args.get("at") {
        None | Some(Value::Null) => At::from_source(song, marker.start_seconds),
        Some(value) => resolve_position(song, region, value).map_err(ToolResult::error)?,
    };
    Ok(one(
        "update_section_marker",
        json!({"sectionId": marker.id, "name": name, "startSeconds": at.view}),
        json!({"song": region.name, "section": name, "previousName": marker.name, "at": describe(song, region, at)}),
    ))
}

pub fn delete_section_marker(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let marker = resolve_section(song, region, text(args, "section")?).map_err(|e| ToolResult::error(e.message()))?;
    Ok(one(
        "delete_section_marker",
        json!({"sectionId": marker.id}),
        json!({"song": region.name, "deleted": marker.name, "undo": "Call undo to bring it back."}),
    ))
}

/// Several marks in one go (one command, one undo step).
pub fn move_markers(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let list = args
        .get("moves")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| ToolResult::error("'moves' must be a non-empty list of {section, to}"))?;
    let mut moves = Vec::new();
    let mut shown = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for item in list {
        let name = item.get("section").and_then(Value::as_str).unwrap_or_default();
        let marker = resolve_section(song, region, name).map_err(|e| ToolResult::error(e.message()))?;
        if seen.contains(&marker.id) {
            return fail(format!("'{name}' appears twice in the moves"));
        }
        seen.push(marker.id.clone());
        let to = item
            .get("to")
            .ok_or_else(|| ToolResult::error(format!("Move '{name}' needs 'to'")))?;
        let at = resolve_position(song, region, to).map_err(ToolResult::error)?;
        moves.push(json!({"kind": "section", "id": marker.id, "startSeconds": at.view}));
        shown.push(json!({"section": marker.name, "to": describe(song, region, at)}));
    }
    Ok(one(
        "move_ruler_markers",
        json!({"moves": moves}),
        json!({"song": region.name, "moved": shown}),
    ))
}

// ---- analysis -------------------------------------------------------------------

fn track_ids(song: &Song, region: &SongRegion, args: &Value, key: &str) -> Result<Vec<String>, ToolResult> {
    let Some(list) = args.get(key).and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    list.iter()
        .filter_map(Value::as_str)
        .map(|name| {
            resolve_track(song, region, name)
                .map(|t| t.id.clone())
                .map_err(|e| ToolResult::error(e.message()))
        })
        .collect()
}

/// Without an explicit choice, the click and the guide are found by name and
/// the rest of the tracks are the music.
pub fn analyze_song_request(song: &Song, args: &Value) -> Result<(Value, Value), ToolResult> {
    let region = song_of(song, args)?;
    let mut click = track_ids(song, region, args, "clickTracks")?;
    let mut guide = track_ids(song, region, args, "guideTracks")?;
    let mut key = track_ids(song, region, args, "keyTracks")?;
    let mut music = track_ids(song, region, args, "musicTracks")?;
    let explicit = !(click.is_empty() && guide.is_empty() && key.is_empty() && music.is_empty());
    if !explicit {
        for track in tracks_of(song, region) {
            let folded = libretracks_core::track_matching::fold_text(&track.name);
            let has = |words: &[&str]| words.iter().any(|w| folded.contains(w));
            if has(&["click", "metronom", "clic"]) {
                click.push(track.id.clone());
            } else if has(&["guide", "guia", "cue", "voz guia"]) {
                guide.push(track.id.clone());
            } else if matches!(track.kind, libretracks_core::TrackKind::Audio) {
                key.push(track.id.clone());
                music.push(track.id.clone());
            }
        }
    }
    if click.is_empty() && guide.is_empty() && key.is_empty() && music.is_empty() {
        return fail(format!("'{}' has no tracks to analyse", region.name));
    }
    if !click.is_empty() {
        music.clear();
    }
    Ok((
        json!({
            "regionId": region.id, "clickTrackIds": click, "musicTempoTrackIds": music,
            "keyTrackIds": key, "guideTrackIds": guide,
        }),
        json!({"song": region.name, "region": region.id}),
    ))
}

/// The analysis as a proposal for the model to review: compact, nothing is
/// applied. `tempo` and `key` go back as they are to `apply_song_analysis`;
/// the guide's sections are a hint to place with create_section_marker.
pub fn analysis_proposal(result: &Value, song_name: &str) -> Value {
    let tempo = &result["tempo"];
    let key = &result["key"];
    let guide = &result["guide"];
    let groups: Vec<Value> = guide["analysis"]["groups"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .map(|g| {
                    json!({
                        "labels": g["labels"], "heard": g["transcript"],
                        "times": g["occurrences"], "firstAtSongSeconds": g["firstStartSeconds"],
                        "countedIn": g["countedIn"],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let key_sections = key["analysis"]["sections"].clone();
    json!({
        "song": song_name,
        "applied": false,
        "tempo": if tempo.is_null() { Value::Null } else { json!({
            "proposal": {
                "tempoMarkers": tempo["proposal"]["tempoMarkers"],
                "signatureMarkers": tempo["proposal"]["signatureMarkers"],
            },
            "currentBpm": tempo["proposal"]["currentBpm"],
            "unchanged": tempo["proposal"]["unchanged"],
        })},
        "key": if key.is_null() { Value::Null } else { json!({
            "key": key["analysis"]["key"],
            "confidence": key["analysis"]["confidence"],
            "alternative": key["analysis"]["alternative"],
            "relativeDoubt": key["analysis"]["relativeDoubt"],
            "currentKey": key["currentKey"],
            "changes": key_sections,
        })},
        "sections": groups,
        "missingFiles": result["missingFiles"],
        "next": "Review this, then call apply_song_analysis with the parts you accept. firstAtSongSeconds is counted from the start of the song and can be used as {seconds} in a position.",
    })
}

/// What to apply from a proposal. Tempo is passed through as the analysis
/// gave it (its positions are the model's own, in the session's seconds).
/// Sections and key changes take musical positions, converted here; they
/// cannot be mixed with a tempo change in one call, because the new tempo map
/// moves the bars they are measured on.
pub fn apply_song_analysis(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let tempo = args.get("tempo").filter(|t| !t.is_null());
    let key = match args.get("key") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(
            normalize_key(s).ok_or_else(|| ToolResult::error(format!("'{s}' is not a key (C, F#, Bbm, Dm...)")))?,
        ),
        Some(_) => return fail("'key' must be text"),
    };
    let sections_in = args.get("sections").and_then(Value::as_array);
    let changes_in = args.get("keyChanges").and_then(Value::as_array);
    if tempo.is_none() && key.is_none() && sections_in.is_none() && changes_in.is_none() {
        return fail("Nothing to apply: give tempo, key, keyChanges or sections");
    }
    let by_bar = |v: &Value| v.get("at").is_some_and(|a| a.get("bar").is_some() || a.get("section").is_some());
    if tempo.is_some()
        && (sections_in.is_some_and(|l| l.iter().any(by_bar)) || changes_in.is_some_and(|l| l.iter().any(by_bar)))
    {
        return fail(
            "Apply the tempo first, then call again for sections or key changes by bar: the new tempo moves the bars. Positions in {seconds} can go together.",
        );
    }
    let mut payload = json!({"regionId": region.id});
    if let Some(tempo) = tempo {
        if !tempo["tempoMarkers"].is_array() || !tempo["signatureMarkers"].is_array() {
            return fail("'tempo' must be the proposal as analyze_song returned it: {tempoMarkers, signatureMarkers}");
        }
        payload["tempo"] = tempo.clone();
    }
    if let Some(key) = &key {
        payload["key"] = json!(key);
    }
    if let Some(list) = changes_in {
        let mut out = Vec::new();
        for item in list {
            let key_text = item.get("key").and_then(Value::as_str).unwrap_or_default();
            let k = normalize_key(key_text)
                .ok_or_else(|| ToolResult::error(format!("'{key_text}' is not a key")))?;
            let at = required_position(song, region, item, "at")?;
            out.push(json!({"startSeconds": at.view, "key": k}));
        }
        payload["keyChanges"] = json!(out);
    }
    if let Some(list) = sections_in {
        let mut out = Vec::new();
        for item in list {
            let name = text(item, "section")?;
            let at = required_position(song, region, item, "at")?;
            let (kind, variant) = section_identity(name);
            out.push(json!({
                "startSeconds": at.view, "kind": kind_token(kind), "variant": variant, "name": name,
            }));
        }
        payload["sections"] = json!(out);
    }
    Ok(one(
        "apply_song_analysis",
        payload,
        json!({"song": region.name, "applied": {
            "tempo": tempo.is_some(), "key": key, "keyChanges": changes_in.map(Vec::len),
            "sections": sections_in.map(Vec::len),
        }}),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::musical::tests::song_with;
    use super::*;

    fn cmds(plan: &Plan) -> Vec<(&'static str, Value)> {
        plan.steps
            .iter()
            .filter_map(|s| match s {
                Step::Command { command, args } => Some((*command, args.clone())),
                _ => None,
            })
            .collect()
    }

    fn marker(id: &str, name: &str, kind: &str, variant: Option<u8>, start: f64) -> Value {
        json!({"id": id, "name": name, "startSeconds": start, "digit": null, "kind": kind, "variant": variant})
    }

    // C1 through the planner: «Coro 2» at bar 33 with warp on.
    #[test]
    fn chorus_2_at_bar_33_goes_to_the_view_bar_33_as_a_chorus() {
        let mut song = song_with(json!({}));
        song.regions[0].warp_enabled = true;
        song.regions[0].warp_source_bpm = Some(100.0);
        let plan = create_section_marker(&song, &json!({"song": "Uno", "section": "Coro 2", "at": {"bar": 33}})).unwrap();
        let (command, args) = &cmds(&plan)[0];
        assert_eq!(*command, "create_section_marker");
        assert_eq!(args["kind"], "chorus");
        assert_eq!(args["variant"], 2);
        assert_eq!(args["name"], "Coro 2");
        let start = region_start(&song, &song.regions[0]).view;
        assert!((args["startSeconds"].as_f64().unwrap() - (start + 64.0)).abs() < 1e-3);
    }

    #[test]
    fn free_text_names_become_custom_markers_that_keep_the_text() {
        let song = song_with(json!({}));
        let plan = create_section_marker(&song, &json!({"song": "Uno", "section": "Entra la guitarra", "at": {"bar": 5}})).unwrap();
        let args = &cmds(&plan)[0].1;
        assert_eq!(args["kind"], "custom");
        assert_eq!(args["name"], "Entra la guitarra");
    }

    // C2: same section at the same spot is a no-op; the same numbered
    // section elsewhere is a clear error.
    #[test]
    fn creating_the_same_section_twice_is_idempotent_or_a_clear_error() {
        let song = song_with(json!({"sectionMarkers": [marker("m1", "Chorus 2", "chorus", Some(2), 164.0)]}));
        let again = create_section_marker(&song, &json!({"song": "Uno", "section": "Coro 2", "at": {"bar": 33}})).unwrap();
        assert!(again.steps.is_empty());
        assert_eq!(again.info["alreadyExisted"], true);
        let elsewhere = create_section_marker(&song, &json!({"song": "Uno", "section": "Coro 2", "at": {"bar": 40}}));
        let message = elsewhere.err().expect("error").value.to_string();
        assert!(message.contains("already exists at bar 33"), "{message}");
        // An unnumbered section may repeat at other spots.
        let song = song_with(json!({"sectionMarkers": [marker("m1", "Chorus", "chorus", None, 164.0)]}));
        assert!(!create_section_marker(&song, &json!({"song": "Uno", "section": "Chorus", "at": {"bar": 40}})).unwrap().steps.is_empty());
    }

    #[test]
    fn key_names_are_validated_and_normalised() {
        for (raw, wanted) in [
            ("Dm", "Dm"), ("d minor", "Dm"), ("F#", "F#"), ("Bb", "Bb"), ("bb", "Bb"),
            ("G major", "G"), ("e", "E"), ("Ebm", "Ebm"), ("C♯m", "C#m"),
        ] {
            assert_eq!(normalize_key(raw).as_deref(), Some(wanted), "{raw}");
        }
        for bad in ["H", "", "Dx", "C dorian", "12", "Hm"] {
            assert_eq!(normalize_key(bad), None, "{bad}");
        }
        let song = song_with(json!({}));
        assert!(set_song_key(&song, &json!({"song": "Uno", "key": "Z"})).is_err());
        let ok = set_song_key(&song, &json!({"song": "Uno", "key": "d minor"})).unwrap();
        assert_eq!(cmds(&ok)[0].1["key"], "Dm");
        let clear = set_song_key(&song, &json!({"song": "Uno", "key": null})).unwrap();
        assert!(cmds(&clear)[0].1["key"].is_null());
    }

    #[test]
    fn tempo_and_meter_are_validated_and_placed_in_view_time() {
        let song = song_with(json!({}));
        let plan = set_tempo(&song, &json!({"song": "Uno", "bpm": 90, "at": {"bar": 9}})).unwrap();
        let (command, args) = &cmds(&plan)[0];
        assert_eq!(*command, "upsert_song_tempo_marker");
        assert!((args["startSeconds"].as_f64().unwrap() - 116.0).abs() < 1e-6);
        assert!(set_tempo(&song, &json!({"song": "Uno", "bpm": 10})).is_err());
        // Without 'at' the tempo goes at the start of the song.
        let at_start = set_tempo(&song, &json!({"song": "Uno", "bpm": 90})).unwrap();
        assert_eq!(cmds(&at_start)[0].1["startSeconds"], 100.0);
        assert!(set_time_signature(&song, &json!({"song": "Uno", "signature": "5/3"})).is_err());
        let sig = set_time_signature(&song, &json!({"song": "Uno", "signature": "6/8", "at": {"bar": 3}})).unwrap();
        assert_eq!(cmds(&sig)[0].1["signature"], "6/8");
    }

    #[test]
    fn a_ramp_needs_an_existing_tempo_marker_at_that_spot() {
        let song = song_with(json!({"tempoMarkers": [{"id": "t1", "startSeconds": 116.0, "bpm": 90.0}]}));
        let plan = set_tempo_ramp(&song, &json!({"song": "Uno", "at": {"bar": 9}})).unwrap();
        assert_eq!(cmds(&plan)[0].1, json!({"markerId": "t1", "ramp": true}));
        let none = set_tempo_ramp(&song, &json!({"song": "Uno", "at": {"bar": 10}}));
        assert!(none.err().unwrap().value.to_string().contains("set_tempo first"));
    }

    // C5 (planner side): the changes go to the command in view time, sorted,
    // and `set_region_key_changes` stores them relative to the song.
    #[test]
    fn key_changes_are_positioned_by_bar_and_sorted() {
        let song = song_with(json!({}));
        let plan = set_key_changes(
            &song,
            &json!({"song": "Uno", "changes": [{"at": {"bar": 33}, "key": "A"}, {"at": {"bar": 17}, "key": "Gm"}]}),
        )
        .unwrap();
        let changes = cmds(&plan)[0].1["changes"].clone();
        assert_eq!(changes[0], json!({"startSeconds": 132.0, "key": "Gm"}));
        assert_eq!(changes[1], json!({"startSeconds": 164.0, "key": "A"}));
        assert!(set_key_changes(&song, &json!({"song": "Uno", "changes": [{"at": {"bar": 1}, "key": "A"}]})).is_err());
        assert!(cmds(&set_key_changes(&song, &json!({"song": "Uno", "changes": []})).unwrap())[0].1["changes"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn warp_needs_the_source_tempo_and_gain_is_clamped_in_db() {
        let song = song_with(json!({}));
        assert!(set_song_warp(&song, &json!({"song": "Uno", "enabled": true})).is_err());
        let on = set_song_warp(&song, &json!({"song": "Uno", "enabled": true, "sourceBpm": 100})).unwrap();
        assert_eq!(cmds(&on)[0].1["warpSourceBpm"], 100.0);
        let gain = set_song_master_gain(&song, &json!({"song": "Uno", "db": -200})).unwrap();
        assert!((cmds(&gain)[0].1["masterGain"].as_f64().unwrap() - 10f64.powf(-3.0)).abs() < 1e-9);
        let zero = set_song_master_gain(&song, &json!({"song": "Uno", "db": 0})).unwrap();
        assert!((cmds(&zero)[0].1["masterGain"].as_f64().unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn moving_markers_is_one_command_and_rejects_repeats() {
        let song = song_with(json!({"sectionMarkers": [
            marker("m1", "Verse 1", "verse", Some(1), 104.0),
            marker("m2", "Chorus 1", "chorus", Some(1), 120.0),
        ]}));
        let plan = move_markers(
            &song,
            &json!({"song": "Uno", "moves": [{"section": "Verso 1", "to": {"bar": 3}}, {"section": "Coro 1", "to": {"bar": 9}}]}),
        )
        .unwrap();
        assert_eq!(plan.steps.len(), 1);
        let moves = cmds(&plan)[0].1["moves"].clone();
        assert_eq!(moves[0], json!({"kind": "section", "id": "m1", "startSeconds": 104.0}));
        assert_eq!(moves[1]["startSeconds"], 116.0);
        assert!(move_markers(&song, &json!({"song": "Uno", "moves": [
            {"section": "Verso 1", "to": {"bar": 3}}, {"section": "Verse 1", "to": {"bar": 4}}]}))
        .is_err());
    }

    #[test]
    fn update_and_delete_find_the_marker_by_name() {
        let song = song_with(json!({"sectionMarkers": [marker("m1", "Chorus 1", "chorus", Some(1), 120.0)]}));
        let up = update_section_marker(&song, &json!({"song": "Uno", "section": "Coro 1", "at": {"bar": 11}})).unwrap();
        assert_eq!(cmds(&up)[0].1, json!({"sectionId": "m1", "name": "Chorus 1", "startSeconds": 120.0}));
        let del = delete_section_marker(&song, &json!({"song": "Uno", "section": "Coro"})).unwrap();
        assert_eq!(cmds(&del)[0].1, json!({"sectionId": "m1"}));
        assert!(delete_section_marker(&song, &json!({"song": "Uno", "section": "Puente"})).is_err());
    }

    // C4 (planner side): the proposal never carries a command, and applying
    // is a separate call that refuses to mix bar positions with a new tempo.
    #[test]
    fn the_analysis_proposal_applies_nothing() {
        let result = json!({
            "tempo": {"proposal": {"tempoMarkers": [{"startSeconds": 100.0, "bpm": 72.0, "ramp": false}],
                "signatureMarkers": [], "currentBpm": 120.0, "unchanged": false}},
            "key": {"analysis": {"key": "D", "confidence": 0.4, "alternative": "Bm", "relativeDoubt": true, "sections": []},
                "currentKey": null},
            "guide": {"analysis": {"groups": [{"labels": ["verse_1"], "transcript": "verso uno", "occurrences": 2,
                "firstStartSeconds": 8.0, "countedIn": true}]}},
            "missingFiles": [],
        });
        let proposal = analysis_proposal(&result, "Uno");
        assert_eq!(proposal["applied"], false);
        assert_eq!(proposal["tempo"]["proposal"]["tempoMarkers"][0]["bpm"], 72.0);
        assert_eq!(proposal["sections"][0]["firstAtSongSeconds"], 8.0);
    }

    #[test]
    fn applying_an_analysis_converts_positions_and_refuses_bars_with_a_new_tempo() {
        let song = song_with(json!({}));
        let tempo = json!({"tempoMarkers": [{"startSeconds": 100.0, "bpm": 72.0}], "signatureMarkers": []});
        let both = apply_song_analysis(&song, &json!({"song": "Uno", "tempo": tempo,
            "sections": [{"section": "Verso 1", "at": {"bar": 5}}]}));
        assert!(both.err().unwrap().value.to_string().contains("Apply the tempo first"));
        let ok = apply_song_analysis(&song, &json!({"song": "Uno", "tempo": tempo,
            "sections": [{"section": "Verso 1", "at": {"seconds": 8}}], "key": "d minor"})).unwrap();
        let args = &cmds(&ok)[0].1;
        assert_eq!(args["key"], "Dm");
        assert_eq!(args["sections"][0], json!({"startSeconds": 108.0, "kind": "verse", "variant": 1, "name": "Verso 1"}));
        assert!(apply_song_analysis(&song, &json!({"song": "Uno"})).is_err());
    }
}
