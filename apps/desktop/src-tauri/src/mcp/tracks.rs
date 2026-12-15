//! Tracks and mix for the assistant (plan mcp-server, step 06): pure
//! planners like `plans.rs`. Volumes come in dB and leave as the gain the
//! command takes; names are resolved before anything runs, so a bad name in
//! a batch changes nothing. Track output routing (`audioTo`) is in
//! `set_track_mix`; audio devices are not here.

use libretracks_core::model::{Song, SongRegion, Track, TrackKind};
use libretracks_core::track_eq::{
    EqBand, EqBandKind, TrackEq, TRACK_EQ_MAX_BANDS, TRACK_EQ_MAX_FREQUENCY_HZ, TRACK_EQ_MAX_GAIN_DB,
    TRACK_EQ_MAX_Q, TRACK_EQ_MIN_FREQUENCY_HZ, TRACK_EQ_MIN_GAIN_DB, TRACK_EQ_MIN_Q,
};
use libretracks_core::track_matching::fold_text;
use libretracks_mcp::ToolResult;
use serde_json::{json, Value};

use super::plans::{Plan, Planned, Step};
use super::resolve::{resolve_by_name, resolve_song, resolve_track, tracks_of};
use crate::state::MAX_TRACK_GAIN;

/// Faders go from silence to the top of the fader scale.
const MIN_FADER_DB: f64 = -90.0;
/// Click, guide and pads go higher than a track fader.
const MAX_AUX_DB: f64 = 20.0;

fn fail<T>(message: impl Into<String>) -> Result<T, ToolResult> {
    Err(ToolResult::error(message))
}

fn commands(steps: Vec<(&'static str, Value)>, info: Value) -> Plan {
    Plan {
        steps: steps
            .into_iter()
            .map(|(command, args)| Step::Command { command, args })
            .collect(),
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

fn track_of<'a>(song: &'a Song, region: &SongRegion, name: &str) -> Result<&'a Track, ToolResult> {
    resolve_track(song, region, name).map_err(|e| ToolResult::error(e.message()))
}

pub fn db_to_gain(db: f64) -> f64 {
    if db <= MIN_FADER_DB {
        0.0
    } else {
        10f64.powf(db / 20.0)
    }
}

pub fn gain_to_db(gain: f64) -> f64 {
    if gain <= 0.0 {
        f64::NEG_INFINITY
    } else {
        20.0 * gain.log10()
    }
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// A fader value in dB, checked against the fader's own range.
fn fader_db(db: f64) -> Result<f64, ToolResult> {
    let top = gain_to_db(MAX_TRACK_GAIN);
    if !db.is_finite() || db > top + 1e-6 {
        return fail(format!("A track volume goes up to +{:.0} dB (got {db})", top));
    }
    Ok(db.max(MIN_FADER_DB))
}

/// Output route: `master`, `monitor`, `inherit` (only inside a folder),
/// `ext:N` (mono output, 0-based) or `ext:N-M` (stereo pair, M = N + 1).
fn parse_route(raw: &Value, track: &Track) -> Result<String, String> {
    let route = raw.as_str().map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default();
    let channel = |s: &str| s.parse::<u32>().ok().filter(|n| *n < 64);
    let valid = match route.as_str() {
        "master" | "monitor" => true,
        "inherit" => track.parent_track_id.is_some(),
        _ => match route.strip_prefix("ext:") {
            Some(rest) => match rest.split_once('-') {
                Some((a, b)) => matches!((channel(a), channel(b)), (Some(a), Some(b)) if b == a + 1),
                None => channel(rest).is_some(),
            },
            None => false,
        },
    };
    if valid {
        Ok(route)
    } else {
        Err("audioTo must be 'master', 'monitor', 'inherit' (tracks inside a folder only), 'ext:N' (mono output, counting from 0) or 'ext:N-M' (consecutive pair, e.g. 'ext:2-3' = outputs 3/4)".into())
    }
}

// ---- tracks ----------------------------------------------------------------------

pub fn create_track(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let name = text(args, "name")?;
    let kind = match args.get("kind").and_then(Value::as_str).unwrap_or("audio") {
        "audio" => TrackKind::Audio,
        "folder" => TrackKind::Folder,
        other => return fail(format!("kind must be 'audio' or 'folder', got '{other}'")),
    };
    let after = match args.get("after").and_then(Value::as_str) {
        Some(n) => Some(track_of(song, region, n)?.id.clone()),
        // At the end of this song's tracks, so it lands in the song.
        None => tracks_of(song, region).last().map(|t| t.id.clone()),
    };
    let parent = match args.get("parent").and_then(Value::as_str) {
        Some(n) => {
            let folder = track_of(song, region, n)?;
            if folder.kind != TrackKind::Folder {
                return fail(format!("'{}' is not a folder", folder.name));
            }
            Some(folder.id.clone())
        }
        None => None,
    };
    Ok(commands(
        vec![(
            "create_track",
            json!({"name": name, "kind": kind, "insertAfterTrackId": after, "parentTrackId": parent}),
        )],
        json!({"song": region.name, "created": name, "kind": kind}),
    ))
}

pub fn update_track(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let track = track_of(song, region, text(args, "track")?)?;
    let mut steps = Vec::new();
    let mut info = json!({"song": region.name, "track": track.name});
    if let Some(name) = args.get("name").and_then(Value::as_str).map(str::trim) {
        if name.is_empty() {
            return fail("'name' cannot be empty");
        }
        steps.push(("update_track", json!({"trackId": track.id, "name": name})));
        info["name"] = json!(name);
    }
    if let Some(color) = args.get("color") {
        let color = match color {
            Value::Null => None,
            Value::String(c) if valid_color(c) => Some(c.to_string()),
            _ => return fail("'color' must be a hex colour like #3b82f6, or null to remove it"),
        };
        steps.push(("update_track_color", json!({"trackId": track.id, "color": color})));
        info["color"] = json!(color);
    }
    if steps.is_empty() {
        return fail("Give a new 'name' and/or 'color'");
    }
    Ok(commands(steps, info))
}

fn valid_color(color: &str) -> bool {
    let hex = color.strip_prefix('#').unwrap_or("");
    matches!(hex.len(), 3 | 6) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

/// The tracks that go with a folder, any depth.
fn with_descendants<'a>(song: &'a Song, roots: &[&'a Track]) -> Vec<&'a Track> {
    let mut out: Vec<&Track> = roots.to_vec();
    let mut index = 0;
    while index < out.len() {
        let id = out[index].id.clone();
        for child in song.tracks.iter().filter(|t| t.parent_track_id.as_deref() == Some(id.as_str())) {
            if !out.iter().any(|t| t.id == child.id) {
                out.push(child);
            }
        }
        index += 1;
    }
    out
}

pub fn delete_tracks(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let names = string_list(args, "tracks")?;
    let mut picked: Vec<&Track> = Vec::new();
    for name in &names {
        let track = track_of(song, region, name)?;
        if !picked.iter().any(|t| t.id == track.id) {
            picked.push(track);
        }
    }
    let all = with_descendants(song, &picked);
    let ids: Vec<&str> = all.iter().map(|t| t.id.as_str()).collect();
    let clips = song.clips.iter().filter(|c| ids.contains(&c.track_id.as_str())).count()
        + song.midi_clips.iter().filter(|c| ids.contains(&c.track_id.as_str())).count();
    Ok(commands(
        vec![(
            "delete_tracks",
            json!({"trackIds": picked.iter().map(|t| t.id.clone()).collect::<Vec<_>>()}),
        )],
        json!({
            "song": region.name,
            "deleted": all.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
            "clipsLost": clips,
            "undo": "Call undo to restore the tracks and their clips.",
        }),
    ))
}

pub fn move_track(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let track = track_of(song, region, text(args, "track")?)?;
    let find = |key: &str| -> Result<Option<String>, ToolResult> {
        match args.get(key).and_then(Value::as_str) {
            Some(n) => Ok(Some(track_of(song, region, n)?.id.clone())),
            None => Ok(None),
        }
    };
    let (after, before, parent) = (find("after")?, find("before")?, find("parent")?);
    if after.is_none() && before.is_none() && parent.is_none() {
        return fail("Give 'after', 'before' or 'parent' (a folder)");
    }
    if after.is_some() && before.is_some() {
        return fail("Give 'after' or 'before', not both");
    }
    Ok(commands(
        vec![(
            "move_track",
            json!({"trackId": track.id, "insertAfterTrackId": after, "insertBeforeTrackId": before, "parentTrackId": parent}),
        )],
        json!({"song": region.name, "moved": track.name}),
    ))
}

fn string_list(args: &Value, key: &str) -> Result<Vec<String>, ToolResult> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ToolResult::error(format!("'{key}' must be a non-empty list of track names")))
}

pub fn set_track_aliases(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let track = track_of(song, region, text(args, "track")?)?;
    let aliases: Vec<String> = args
        .get("aliases")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolResult::error("'aliases' must be a list of names (empty to clear)"))?
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect();
    Ok(commands(
        vec![("update_track_match_aliases", json!({"trackId": track.id, "aliases": aliases}))],
        json!({"song": region.name, "track": track.name, "aliases": aliases}),
    ))
}

pub fn color_tracks_by_group(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let ids: Vec<String> = match args.get("tracks").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => list
            .iter()
            .filter_map(Value::as_str)
            .map(|n| track_of(song, region, n).map(|t| t.id.clone()))
            .collect::<Result<_, _>>()?,
        _ => tracks_of(song, region).iter().map(|t| t.id.clone()).collect(),
    };
    Ok(commands(
        vec![("color_tracks_by_group", json!({"trackIds": ids}))],
        json!({"song": region.name, "tracks": ids.len()}),
    ))
}

/// Sorts the tracks of the whole session by group; it takes no arguments.
pub fn sort_tracks_by_group() -> Plan {
    commands(vec![("sort_tracks_by_group", json!({}))], json!({"sorted": true}))
}

// ---- mix -------------------------------------------------------------------------

/// A batch of `{track, db | deltaDb, pan, mute, solo}`, all names resolved
/// and all values checked before the first command is planned.
pub fn set_track_mix(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let list = args
        .get("changes")
        .and_then(Value::as_array)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| ToolResult::error("'changes' must be a non-empty list of {track, db, pan, mute, solo}"))?;
    let mut steps = Vec::new();
    let mut shown = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for item in list {
        let name = text(item, "track")?;
        let track = track_of(song, region, name)?;
        if seen.contains(&track.id) {
            return fail(format!("'{}' appears twice in the batch", track.name));
        }
        seen.push(track.id.clone());
        let mut command = json!({"trackId": track.id});
        let mut row = json!({"track": track.name});
        let db = match (item.get("db").and_then(Value::as_f64), item.get("deltaDb").and_then(Value::as_f64)) {
            (Some(_), Some(_)) => return fail(format!("'{name}': give 'db' or 'deltaDb', not both")),
            (Some(db), None) => Some(db),
            (None, Some(delta)) => Some(gain_to_db(track.volume) + delta),
            (None, None) => None,
        };
        if let Some(db) = db {
            let db = fader_db(db)?;
            command["volume"] = json!(db_to_gain(db).min(MAX_TRACK_GAIN));
            row["db"] = json!(round2(db));
        }
        if let Some(pan) = item.get("pan") {
            let pan = pan
                .as_f64()
                .filter(|p| (-1.0..=1.0).contains(p))
                .ok_or_else(|| ToolResult::error(format!("'{name}': pan goes from -1 (left) to 1 (right)")))?;
            command["pan"] = json!(pan);
            row["pan"] = json!(pan);
        }
        for key in ["mute", "solo"] {
            if let Some(v) = item.get(key) {
                let flag = v
                    .as_bool()
                    .ok_or_else(|| ToolResult::error(format!("'{name}': '{key}' must be true or false")))?;
                command[if key == "mute" { "muted" } else { "solo" }] = json!(flag);
                row[key] = json!(flag);
            }
        }
        if let Some(route) = item.get("audioTo") {
            let route = parse_route(route, track).map_err(|m| ToolResult::error(format!("'{name}': {m}")))?;
            command["audioTo"] = json!(route);
            row["audioTo"] = json!(route);
        }
        if command.as_object().is_some_and(|o| o.len() == 1) {
            return fail(format!("'{name}': nothing to change (give db, deltaDb, pan, mute, solo or audioTo)"));
        }
        steps.push(("commit_track_mix_change", command));
        shown.push(row);
    }
    Ok(commands(steps, json!({"song": region.name, "changed": shown})))
}

// ---- EQ --------------------------------------------------------------------------

fn parse_band(raw: &Value, track: &str) -> Result<EqBand, ToolResult> {
    let kind_text = raw.get("kind").and_then(Value::as_str).unwrap_or("peak");
    let kind: EqBandKind = serde_json::from_value(json!(kind_text)).map_err(|_| {
        ToolResult::error(format!(
            "'{track}': band kind '{kind_text}' is not one of lowCut, lowShelf, peak, highShelf, highCut, notch"
        ))
    })?;
    let frequency = raw
        .get("frequencyHz")
        .and_then(Value::as_f64)
        .ok_or_else(|| ToolResult::error(format!("'{track}': every band needs frequencyHz")))?;
    if !(TRACK_EQ_MIN_FREQUENCY_HZ..=TRACK_EQ_MAX_FREQUENCY_HZ).contains(&frequency) {
        return fail(format!(
            "'{track}': frequencyHz {frequency} is out of range ({TRACK_EQ_MIN_FREQUENCY_HZ}-{TRACK_EQ_MAX_FREQUENCY_HZ} Hz)"
        ));
    }
    let gain = raw.get("gainDb").map_or(Some(0.0), Value::as_f64).unwrap_or(f64::NAN);
    if !(TRACK_EQ_MIN_GAIN_DB..=TRACK_EQ_MAX_GAIN_DB).contains(&gain) {
        return fail(format!(
            "'{track}': gainDb is out of range ({TRACK_EQ_MIN_GAIN_DB} to {TRACK_EQ_MAX_GAIN_DB} dB)"
        ));
    }
    let q = raw.get("q").map_or(Some(0.71), Value::as_f64).unwrap_or(f64::NAN);
    if !(TRACK_EQ_MIN_Q..=TRACK_EQ_MAX_Q).contains(&q) {
        return fail(format!("'{track}': q is out of range ({TRACK_EQ_MIN_Q}-{TRACK_EQ_MAX_Q})"));
    }
    let slope = match raw.get("slope").map(Value::as_u64) {
        None => 12,
        Some(Some(12)) => 12,
        Some(Some(24)) => 24,
        _ => return fail(format!("'{track}': slope must be 12 or 24")),
    };
    Ok(EqBand {
        enabled: raw.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        kind,
        frequency_hz: frequency,
        gain_db: gain,
        q,
        slope,
    })
}

/// `bands` replaces the curve (up to 6); `enabled` alone turns the current
/// one on or off. Out-of-range values are an error, never silently clamped.
pub fn set_track_eq(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let track = track_of(song, region, text(args, "track")?)?;
    if !libretracks_core::track_eq::track_kind_takes_eq(track.kind) {
        return fail(format!("'{}' cannot take an EQ", track.name));
    }
    let enabled = args.get("enabled").and_then(Value::as_bool);
    let eq = match args.get("bands") {
        Some(Value::Array(bands)) => {
            if bands.len() > TRACK_EQ_MAX_BANDS {
                return fail(format!("An EQ has at most {TRACK_EQ_MAX_BANDS} bands"));
            }
            let parsed: Vec<EqBand> = bands.iter().map(|b| parse_band(b, &track.name)).collect::<Result<_, _>>()?;
            TrackEq { enabled: enabled.unwrap_or(true), bands: parsed }
        }
        Some(_) => return fail("'bands' must be a list"),
        None => {
            let Some(enabled) = enabled else {
                return fail("Give 'bands' and/or 'enabled'");
            };
            let mut eq = track.eq.clone().unwrap_or_default();
            eq.enabled = enabled;
            eq
        }
    };
    Ok(commands(
        vec![("commit_track_eq_change", json!({"trackId": track.id, "eq": eq}))],
        json!({"song": region.name, "track": track.name, "bands": eq.bands.len(), "enabled": eq.enabled}),
    ))
}

/// `presets` is what `list_eq_presets` returned: `[{id, name, eq}]`.
pub fn apply_eq_preset(song: &Song, args: &Value, presets: &[Value]) -> Planned {
    let region = song_of(song, args)?;
    let wanted = text(args, "preset")?;
    let entries: Vec<(String, String)> = presets
        .iter()
        .map(|p| (p["id"].as_str().unwrap_or_default().to_string(), p["name"].as_str().unwrap_or_default().to_string()))
        .collect();
    let index = resolve_by_name("EQ preset", &entries, wanted).map_err(|e| ToolResult::error(e.message()))?;
    let preset = &presets[index];
    let mut changes = Vec::new();
    let mut names = Vec::new();
    for name in string_list(args, "tracks")? {
        let track = track_of(song, region, &name)?;
        if !libretracks_core::track_eq::track_kind_takes_eq(track.kind) {
            return fail(format!("'{}' cannot take an EQ", track.name));
        }
        changes.push(json!({"trackId": track.id, "eq": preset["eq"]}));
        names.push(track.name.clone());
    }
    Ok(commands(
        vec![("commit_track_eqs_change", json!({"changes": changes}))],
        json!({"song": region.name, "preset": preset["name"], "tracks": names}),
    ))
}

// ---- mix scenes ------------------------------------------------------------------

fn selector(ctx: Option<(&Song, &SongRegion)>, raw: &Value) -> Result<Value, ToolResult> {
    if raw.get("activeSong").and_then(Value::as_bool) == Some(true) {
        return Ok(json!({"type": "activeSong"}));
    }
    if let Some(folder) = raw.get("folder").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(json!({"type": "folder", "name": folder}));
    }
    if let Some(words) = raw.get("nameContains").and_then(Value::as_array) {
        let words: Vec<String> = words.iter().filter_map(|w| w.as_str().map(|s| s.trim().to_string())).filter(|w| !w.is_empty()).collect();
        if !words.is_empty() {
            return Ok(json!({"type": "nameContains", "words": words}));
        }
    }
    if let Some(name) = raw.get("track").and_then(Value::as_str) {
        let (song, region) = ctx.ok_or_else(|| ToolResult::error("A rule that picks a track by name needs the 'song' argument"))?;
        return Ok(json!({"type": "track", "trackId": track_of(song, region, name)?.id}));
    }
    fail("A selector is {activeSong: true}, {folder: \"Batería\"}, {nameContains: [\"guitar\"]} or {track: \"Bajo\"}")
}

fn scene_change(raw: &Value) -> Result<Value, ToolResult> {
    let mut change = json!({});
    match (raw.get("db").and_then(Value::as_f64), raw.get("relativeDb").and_then(Value::as_f64)) {
        (Some(_), Some(_)) => return fail("A rule gives 'db' or 'relativeDb', not both"),
        (Some(db), None) => change["volume"] = json!({"type": "absolute", "value": db_to_gain(fader_db(db)?).min(MAX_TRACK_GAIN)}),
        (None, Some(db)) => {
            if !(-60.0..=24.0).contains(&db) {
                return fail("relativeDb goes from -60 to 24");
            }
            change["volume"] = json!({"type": "relativeDb", "value": db});
        }
        (None, None) => {}
    }
    match (raw.get("pan").and_then(Value::as_f64), raw.get("relativePan").and_then(Value::as_f64)) {
        (Some(_), Some(_)) => return fail("A rule gives 'pan' or 'relativePan', not both"),
        (Some(p), None) if (-1.0..=1.0).contains(&p) => change["pan"] = json!({"type": "absolute", "value": p}),
        (None, Some(p)) if (-2.0..=2.0).contains(&p) => change["pan"] = json!({"type": "relative", "value": p}),
        (None, None) => {}
        _ => return fail("pan goes from -1 to 1"),
    }
    for (key, field) in [("mute", "muted"), ("solo", "solo")] {
        if let Some(v) = raw.get(key) {
            change[field] = json!(v.as_bool().ok_or_else(|| ToolResult::error(format!("'{key}' must be true or false")))?);
        }
    }
    if let Some(on) = raw.get("eqEnabled").and_then(Value::as_bool) {
        change["eq"] = json!({"enabled": on});
    }
    if change.as_object().is_some_and(|o| o.is_empty()) {
        return fail("A rule must change something: db, relativeDb, pan, relativePan, mute, solo or eqEnabled");
    }
    Ok(change)
}

/// A scene picks tracks by rule, not by id, so a track added later to the
/// folder is included. `scenes` are the session's current ones
/// (`[{id, name}]`): the same name updates that scene.
pub fn upsert_mix_scene(song: Option<&Song>, args: &Value, scenes: &[(String, String)]) -> Planned {
    let name = text(args, "name")?;
    let region = match (song, args.get("song").and_then(Value::as_str)) {
        (Some(s), Some(n)) => Some(resolve_song(s, n).map_err(|e| ToolResult::error(e.message()))?),
        _ => None,
    };
    let rules_in = args
        .get("rules")
        .and_then(Value::as_array)
        .filter(|r| !r.is_empty())
        .ok_or_else(|| ToolResult::error("'rules' must be a non-empty list of {select, except, change}"))?;
    let ctx = song.zip(region);
    let mut rules = Vec::new();
    for rule in rules_in {
        let select = selector(ctx, rule.get("select").unwrap_or(&Value::Null))?;
        let except: Vec<Value> = rule
            .get("except")
            .and_then(Value::as_array)
            .map(|l| l.iter().map(|e| selector(ctx, e)).collect::<Result<_, _>>())
            .transpose()?
            .unwrap_or_default();
        let change = scene_change(rule.get("change").unwrap_or(&Value::Null))?;
        rules.push(json!({"select": select, "except": except, "change": change}));
    }
    let ramp = args.get("rampSeconds").and_then(Value::as_f64).unwrap_or(0.0);
    if !(0.0..=60.0).contains(&ramp) {
        return fail("rampSeconds goes from 0 to 60");
    }
    let existing = scenes.iter().find(|(_, n)| fold_text(n) == fold_text(name));
    let id = existing.map_or_else(
        || {
            let slug: String = fold_text(name).chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
            let mut id = format!("scene_{slug}");
            while scenes.iter().any(|(i, _)| *i == id) {
                id.push('_');
            }
            id
        },
        |(id, _)| id.clone(),
    );
    Ok(commands(
        vec![("upsert_mix_scene", json!({"scene": {"id": id, "name": name, "rampSeconds": ramp, "rules": rules}}))],
        json!({"scene": name, "id": id, "updated": existing.is_some(), "rules": rules.len()}),
    ))
}

fn scene_id(scenes: &[(String, String)], args: &Value) -> Result<(String, String), ToolResult> {
    let index = resolve_by_name("mix scene", scenes, text(args, "scene")?).map_err(|e| ToolResult::error(e.message()))?;
    Ok(scenes[index].clone())
}

pub fn delete_mix_scene(args: &Value, scenes: &[(String, String)]) -> Planned {
    let (id, name) = scene_id(scenes, args)?;
    Ok(commands(
        vec![("delete_mix_scene", json!({"sceneId": id}))],
        json!({"deleted": name, "undo": "Call undo to bring it back."}),
    ))
}

pub fn trigger_mix_scene(args: &Value, scenes: &[(String, String)]) -> Planned {
    let (id, name) = scene_id(scenes, args)?;
    let mode = match args.get("mode").and_then(Value::as_str).unwrap_or("apply") {
        m @ ("apply" | "toggle" | "restore") => m,
        other => return fail(format!("mode must be apply, toggle or restore, got '{other}'")),
    };
    Ok(commands(
        vec![("trigger_mix_scene", json!({"sceneId": id, "mode": mode}))],
        json!({"scene": name, "mode": mode}),
    ))
}

// ---- guide, click and pads (live) -----------------------------------------------

fn aux_gain(args: &Value) -> Result<Option<f64>, ToolResult> {
    match args.get("db") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let db = v.as_f64().filter(|d| d.is_finite()).ok_or_else(|| ToolResult::error("'db' must be a number"))?;
            if db > MAX_AUX_DB {
                return fail(format!("db goes up to +{MAX_AUX_DB}"));
            }
            Ok(Some(db_to_gain(db.max(MIN_FADER_DB))))
        }
    }
}

/// Live settings: they act now and are not part of the song (no undo).
pub fn set_voice_guide(args: &Value) -> Planned {
    let gain = aux_gain(args)?.ok_or_else(|| ToolResult::error("Give 'db'"))?;
    Ok(commands(
        vec![("set_voice_guide_volume_realtime", json!({"volume": gain}))],
        json!({"voiceGuideDb": args["db"], "live": true}),
    ))
}

pub fn set_pad(args: &Value) -> Planned {
    let gain = aux_gain(args)?.ok_or_else(|| ToolResult::error("Give 'db'"))?;
    Ok(commands(
        vec![("set_pad_volume_realtime", json!({"volume": gain}))],
        json!({"padDb": args["db"], "live": true}),
    ))
}

pub fn set_metronome(args: &Value) -> Planned {
    let mut steps = Vec::new();
    let mut info = json!({"live": true});
    if let Some(on) = args.get("enabled").and_then(Value::as_bool) {
        steps.push(("set_metronome_enabled_realtime", json!({"enabled": on})));
        info["enabled"] = json!(on);
    }
    if let Some(gain) = aux_gain(args)? {
        steps.push(("set_metronome_volume_realtime", json!({"volume": gain})));
        info["db"] = args["db"].clone();
    }
    if steps.is_empty() {
        return fail("Give 'enabled' and/or 'db'");
    }
    Ok(commands(steps, info))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, name: &str, kind: &str, parent: Option<&str>, volume: f64) -> Value {
        json!({"id": id, "name": name, "kind": kind, "parentTrackId": parent,
               "volume": volume, "pan": 0.0, "muted": false, "solo": false})
    }

    fn song() -> Song {
        let mut s: Song = serde_json::from_value(json!({
            "id": "s", "title": "T", "artist": null, "key": null, "bpm": 120.0,
            "durationSeconds": 200.0, "sectionMarkers": [],
            "regions": [{"id": "r1", "name": "Uno", "startSeconds": 0.0, "endSeconds": 100.0}],
            "tracks": [
                track("f1", "Batería", "folder", None, 1.0),
                track("t1", "Kick", "audio", Some("f1"), 1.0),
                track("t2", "Snare", "audio", Some("f1"), 1.0),
                track("t3", "Electric Guitar", "audio", None, 0.5),
                track("t4", "Bass", "audio", None, 1.0),
            ],
            "clips": [],
        }))
        .unwrap();
        for (i, t) in ["t1", "t1", "t2", "t3"].iter().enumerate() {
            s.clips.push(
                serde_json::from_value(json!({
                    "id": format!("c{i}"), "trackId": t, "filePath": "D:/a.wav",
                    "timelineStartSeconds": 0.0, "sourceStartSeconds": 0.0, "durationSeconds": 5.0,
                    "gain": 1.0, "fadeInSeconds": null, "fadeOutSeconds": null
                }))
                .unwrap(),
            );
        }
        s
    }

    fn cmds(plan: &Plan) -> Vec<(&'static str, Value)> {
        plan.steps
            .iter()
            .filter_map(|s| match s {
                Step::Command { command, args } => Some((*command, args.clone())),
                _ => None,
            })
            .collect()
    }

    // C1
    #[test]
    fn minus_6_db_is_a_gain_of_0_5012_not_0_5() {
        let plan = set_track_mix(&song(), &json!({"song": "Uno", "changes": [{"track": "Bass", "db": -6}]})).unwrap();
        let volume = cmds(&plan)[0].1["volume"].as_f64().unwrap();
        assert!((volume - 0.501_187).abs() < 1e-5, "{volume}");
        assert_eq!(plan.info["changed"][0]["db"], -6.0);
        // 0 dB is unity; the fader tops at +10 dB; -90 or lower is silence.
        let top = set_track_mix(&song(), &json!({"song": "Uno", "changes": [{"track": "Bass", "db": 10}]})).unwrap();
        assert!((cmds(&top)[0].1["volume"].as_f64().unwrap() - MAX_TRACK_GAIN).abs() < 1e-9);
        assert!(set_track_mix(&song(), &json!({"song": "Uno", "changes": [{"track": "Bass", "db": 12}]})).is_err());
        let off = set_track_mix(&song(), &json!({"song": "Uno", "changes": [{"track": "Bass", "db": -120}]})).unwrap();
        assert_eq!(cmds(&off)[0].1["volume"], 0.0);
    }

    #[test]
    fn a_relative_change_starts_from_the_current_fader() {
        // Guitar sits at gain 0.5 (-6.02 dB); lowering 3 dB lands at -9.02 dB.
        let plan = set_track_mix(&song(), &json!({"song": "Uno", "changes": [{"track": "guitar", "deltaDb": -3}]})).unwrap();
        let db = plan.info["changed"][0]["db"].as_f64().unwrap();
        assert!((db - (-9.03)).abs() < 0.02, "{db}");
    }

    // C2 (planner side): 12 tracks = 12 commands the executor collapses into
    // one undo step (`run_plan`, tested with `collapse_undo_since`).
    #[test]
    fn a_batch_is_planned_whole_or_not_at_all() {
        let song = song();
        let ok = set_track_mix(
            &song,
            &json!({"song": "Uno", "changes": [{"track": "Kick", "db": -3}, {"track": "Snare", "pan": -0.2, "mute": false}]}),
        )
        .unwrap();
        assert_eq!(cmds(&ok).len(), 2);
        // One unknown name, one repeated, one with nothing to change: nothing is planned.
        for bad in [
            json!([{"track": "Kick", "db": -3}, {"track": "Theremin", "db": 1}]),
            json!([{"track": "Kick", "db": -3}, {"track": "kick", "pan": 0.1}]),
            json!([{"track": "Kick"}]),
            json!([{"track": "Kick", "pan": 3}]),
            json!([{"track": "Kick", "db": -3, "deltaDb": 1}]),
        ] {
            assert!(set_track_mix(&song, &json!({"song": "Uno", "changes": bad})).is_err());
        }
    }

    // Track output routing goes through the mix command; audio devices stay out.
    #[test]
    fn output_routing_is_validated_and_devices_stay_out() {
        let route = |track: &str, to: &str| {
            set_track_mix(&song(), &json!({"song": "Uno", "changes": [{"track": track, "audioTo": to}]}))
        };
        let ok = route("Bass", "EXT:2-3").unwrap();
        assert_eq!(cmds(&ok)[0].0, "commit_track_mix_change");
        assert_eq!(cmds(&ok)[0].1["audioTo"], "ext:2-3");
        assert!(route("Bass", "ext:4").is_ok());
        assert!(route("Bass", "monitor").is_ok());
        assert!(route("Kick", "inherit").is_ok());
        for bad in ["ch:3", "ext:1-3", "ext:3-2", "ext:x", "ext:99", "inherit", ""] {
            assert!(route("Bass", bad).is_err(), "{bad}");
        }
        for tool in libretracks_mcp::builtin::builtin_tools().unwrap() {
            for command in &tool.commands {
                assert!(
                    !command.contains("audio_output") && !command.contains("audio_device") && !command.contains("multichannel"),
                    "{} reaches {command}",
                    tool.name
                );
            }
        }
    }

    // C6 (planner side): the report names what is lost; undo is one step.
    #[test]
    fn deleting_a_folder_reports_its_children_and_the_clips_lost() {
        let plan = delete_tracks(&song(), &json!({"song": "Uno", "tracks": ["Batería"]})).unwrap();
        assert_eq!(plan.info["deleted"], json!(["Batería", "Kick", "Snare"]));
        assert_eq!(plan.info["clipsLost"], 3);
        assert_eq!(cmds(&plan)[0].1, json!({"trackIds": ["f1"]}));
        assert!(delete_tracks(&song(), &json!({"song": "Uno", "tracks": ["Nope"]})).is_err());
    }

    // C4
    #[test]
    fn eq_values_out_of_range_are_errors_and_change_nothing() {
        let song = song();
        let band = |extra: Value| {
            let mut b = json!({"kind": "peak", "frequencyHz": 1000, "gainDb": 3, "q": 1});
            for (k, v) in extra.as_object().unwrap() {
                b[k] = v.clone();
            }
            b
        };
        for bad in [
            band(json!({"q": 40})),
            band(json!({"q": 0})),
            band(json!({"frequencyHz": 5})),
            band(json!({"frequencyHz": 30000})),
            band(json!({"gainDb": 25})),
            band(json!({"kind": "wobble"})),
            band(json!({"slope": 18})),
        ] {
            let result = set_track_eq(&song, &json!({"song": "Uno", "track": "Kick", "bands": [bad]}));
            let message = result.err().expect("error").value.to_string();
            assert!(message.contains("Kick"), "{message}");
        }
        let seven = vec![band(json!({})); 7];
        assert!(set_track_eq(&song, &json!({"song": "Uno", "track": "Kick", "bands": seven})).is_err());
        let ok = set_track_eq(&song, &json!({"song": "Uno", "track": "Kick", "bands": [band(json!({}))]})).unwrap();
        assert_eq!(cmds(&ok)[0].0, "commit_track_eq_change");
        assert_eq!(cmds(&ok)[0].1["eq"]["bands"][0]["gainDb"], 3.0);
        // Turning the EQ off keeps the current curve.
        let off = set_track_eq(&song, &json!({"song": "Uno", "track": "Kick", "enabled": false})).unwrap();
        assert_eq!(cmds(&off)[0].1["eq"]["enabled"], false);
    }

    #[test]
    fn a_preset_is_applied_by_name_to_many_tracks_in_one_command() {
        let presets = vec![
            json!({"id": "p1", "name": "Voz brillante", "eq": {"enabled": true, "bands": []}}),
            json!({"id": "p2", "name": "Bajo seco", "eq": {"enabled": true, "bands": []}}),
        ];
        let plan = apply_eq_preset(&song(), &json!({"song": "Uno", "preset": "bajo seco", "tracks": ["Kick", "Bass"]}), &presets).unwrap();
        assert_eq!(cmds(&plan).len(), 1);
        assert_eq!(cmds(&plan)[0].1["changes"].as_array().unwrap().len(), 2);
        assert!(apply_eq_preset(&song(), &json!({"song": "Uno", "preset": "xyz", "tracks": ["Kick"]}), &presets).is_err());
    }

    // C3: the scene stores a RULE (folder name), so tracks added to that
    // folder later are covered; the rule resolves against the model on use.
    #[test]
    fn a_scene_keeps_the_folder_rule_not_the_track_ids() {
        let args = json!({"name": "Batería baja", "rules": [
            {"select": {"folder": "Batería"}, "change": {"relativeDb": -4}},
            {"select": {"nameContains": ["guitar"]}, "except": [{"track": "Bass"}], "change": {"mute": true}},
        ]});
        let plan = upsert_mix_scene(Some(&song()), &args, &[]).unwrap_err();
        // 'track' in except needs the song.
        assert!(plan.value.to_string().contains("'song'"));
        let mut with_song = args.clone();
        with_song["song"] = json!("Uno");
        let plan = upsert_mix_scene(Some(&song()), &with_song, &[]).unwrap();
        let scene = &cmds(&plan)[0].1["scene"];
        assert_eq!(scene["rules"][0]["select"], json!({"type": "folder", "name": "Batería"}));
        assert_eq!(scene["rules"][0]["change"]["volume"], json!({"type": "relativeDb", "value": -4.0}));
        assert_eq!(scene["rules"][1]["except"][0], json!({"type": "track", "trackId": "t4"}));
        // The same name later updates the same scene.
        let again = upsert_mix_scene(Some(&song()), &with_song, &[("scene_x".into(), "batería baja".into())]).unwrap();
        assert_eq!(again.info["updated"], true);
        assert_eq!(cmds(&again)[0].1["scene"]["id"], "scene_x");
        // A rule that changes nothing is refused.
        assert!(upsert_mix_scene(None, &json!({"name": "x", "rules": [{"select": {"activeSong": true}, "change": {}}]}), &[]).is_err());
    }

    #[test]
    fn scenes_are_found_by_name_and_modes_are_checked() {
        let scenes = vec![("a".to_string(), "Intro suave".to_string()), ("b".to_string(), "Coro fuerte".to_string())];
        let plan = trigger_mix_scene(&json!({"scene": "coro fuerte", "mode": "toggle"}), &scenes).unwrap();
        assert_eq!(cmds(&plan)[0].1, json!({"sceneId": "b", "mode": "toggle"}));
        assert!(trigger_mix_scene(&json!({"scene": "Coro fuerte", "mode": "x"}), &scenes).is_err());
        assert!(delete_mix_scene(&json!({"scene": "nada"}), &scenes).is_err());
    }

    #[test]
    fn create_move_rename_and_color_resolve_names() {
        let song = song();
        let created = create_track(&song, &json!({"song": "Uno", "name": "Piano", "parent": "Batería"})).unwrap();
        assert_eq!(cmds(&created)[0].1["parentTrackId"], "f1");
        assert!(create_track(&song, &json!({"song": "Uno", "name": "Piano", "parent": "Bass"})).is_err());
        let renamed = update_track(&song, &json!({"song": "Uno", "track": "Bass", "name": "Bajo", "color": "#3b82f6"})).unwrap();
        assert_eq!(cmds(&renamed).len(), 2);
        assert!(update_track(&song, &json!({"song": "Uno", "track": "Bass", "color": "azul"})).is_err());
        assert!(move_track(&song, &json!({"song": "Uno", "track": "Bass", "after": "Kick", "before": "Snare"})).is_err());
        let moved = move_track(&song, &json!({"song": "Uno", "track": "Bass", "before": "Kick"})).unwrap();
        assert_eq!(cmds(&moved)[0].1["insertBeforeTrackId"], "t1");
        let colored = color_tracks_by_group(&song, &json!({"song": "Uno"})).unwrap();
        assert_eq!(cmds(&colored)[0].1["trackIds"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn live_levels_are_in_db_and_capped() {
        let plan = set_voice_guide(&json!({"db": -12})).unwrap();
        assert!((cmds(&plan)[0].1["volume"].as_f64().unwrap() - 0.251_19).abs() < 1e-4);
        assert!(set_pad(&json!({"db": 30})).is_err());
        assert!(set_metronome(&json!({})).is_err());
        assert_eq!(cmds(&set_metronome(&json!({"enabled": true, "db": 0})).unwrap()).len(), 2);
    }
}
