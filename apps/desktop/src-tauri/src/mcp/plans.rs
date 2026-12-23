//! Edit planning for the assistant: names in, commands out. Pure (no app), so
//! what each tool would run is tested directly. The executor in `tools.rs`
//! only runs the steps through `exec::run_command`.

use libretracks_core::model::{Song, SongRegion, Track};
use libretracks_mcp::{PathGuard, ToolResult};
use serde_json::{json, Value};

use libretracks_core::track_matching::fold_text;

use super::resolve::{original_sections, resolve_original_section, resolve_song, songs_in_order, tracks_of};

#[derive(Debug)]
pub enum Step {
    /// A command that finishes before it returns.
    Command { command: &'static str, args: Value },
    /// A command that starts a background worker and reports through
    /// `project:load-complete`.
    ProjectWork { command: &'static str, args: Value },
    /// Import files to the library, then put the imported assets in the song
    /// starting at `start_seconds` (the song's template names and groups them).
    ImportAndPlace { files: Vec<Value>, start_seconds: f64 },
}

#[derive(Debug)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Facts about what the plan touches, returned to the model.
    pub info: Value,
}

pub type Planned = Result<Plan, ToolResult>;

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

fn songs(args: &Value, key: &str) -> Result<Vec<String>, ToolResult> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ToolResult::error(format!("'{key}' must be a non-empty list of song names")))
}

fn one(command: &'static str, args: Value, info: Value) -> Plan {
    Plan {
        steps: vec![Step::Command { command, args }],
        info,
    }
}

fn song_of<'a>(song: &'a Song, args: &Value) -> Result<&'a SongRegion, ToolResult> {
    resolve_song(song, text(args, "song")?).map_err(|e| ToolResult::error(e.message()))
}

pub fn rename_song(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let name = text(args, "name")?;
    Ok(one(
        "update_song_region",
        json!({
            "regionId": region.id, "name": name,
            "startSeconds": region.start_seconds, "endSeconds": region.end_seconds,
        }),
        json!({"songId": region.id, "previousName": region.name, "name": name}),
    ))
}

pub fn delete_song(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let tracks = tracks_of(song, region).len();
    Ok(one(
        "delete_song_region",
        json!({"regionId": region.id}),
        json!({
            "deleted": {"id": region.id, "name": region.name, "tracks": tracks},
            "undo": "Call undo to restore it.",
        }),
    ))
}

/// The named songs go first in the order given; the rest keep their relative
/// order after them. A name that is ambiguous, unknown or repeated changes
/// nothing.
pub fn reorder_songs(song: &Song, args: &Value) -> Planned {
    let names = songs(args, "order")?;
    let mut wanted: Vec<String> = Vec::new();
    for name in &names {
        let region = resolve_song(song, name).map_err(|e| ToolResult::error(e.message()))?;
        if wanted.contains(&region.id) {
            return fail(format!("'{name}' appears twice in the order"));
        }
        wanted.push(region.id.clone());
    }
    let mut target: Vec<String> = wanted.clone();
    target.extend(
        songs_in_order(song)
            .iter()
            .map(|r| r.id.clone())
            .filter(|id| !wanted.contains(id)),
    );
    let mut current: Vec<String> = songs_in_order(song).iter().map(|r| r.id.clone()).collect();
    let mut steps = Vec::new();
    for (index, id) in target.iter().enumerate() {
        if current[index] != *id {
            let from = current.iter().position(|c| c == id).unwrap_or(index);
            let moved = current.remove(from);
            current.insert(index, moved);
            steps.push(Step::Command {
                command: "reorder_song_region",
                args: json!({"regionId": id, "targetIndex": index}),
            });
        }
    }
    let names_in_order: Vec<&str> = target
        .iter()
        .filter_map(|id| song.regions.iter().find(|r| &r.id == id).map(|r| r.name.as_str()))
        .collect();
    Ok(Plan {
        steps,
        info: json!({"order": names_in_order}),
    })
}

pub fn create_medley(song: &Song, args: &Value) -> Planned {
    let names = songs(args, "songs")?;
    if names.len() < 2 {
        return fail("A medley needs at least two songs");
    }
    let mut parts = Vec::new();
    for name in &names {
        let region = resolve_song(song, name).map_err(|e| ToolResult::error(e.message()))?;
        parts.push(json!({"regionId": region.id}));
    }
    let name = text(args, "name")?;
    let mut plan = json!({
        "name": name, "songs": parts,
        "closeGaps": args.get("closeGaps").and_then(Value::as_bool).unwrap_or(true),
    });
    if let Some(bpm) = args.get("targetBpm").and_then(Value::as_f64) {
        plan["targetBpm"] = json!(bpm);
    }
    Ok(one(
        "create_medley",
        json!({"plan": plan}),
        json!({"medley": name, "songs": names}),
    ))
}

/// `arrangement` = the name of a saved arrangement, or `original`/empty to go
/// back to the original structure.
pub fn apply_arrangement(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let wanted = args.get("arrangement").and_then(Value::as_str).map(str::trim);
    let id = match wanted {
        None | Some("") => None,
        Some(w) if w.eq_ignore_ascii_case("original") => None,
        Some(w) => {
            let structure = region
                .structure
                .as_ref()
                .ok_or_else(|| ToolResult::error(format!("'{}' has no saved arrangements", region.name)))?;
            let hit = structure
                .arrangements
                .iter()
                .find(|a| a.id == w || a.name.eq_ignore_ascii_case(w))
                .ok_or_else(|| {
                    let names: Vec<&str> = structure.arrangements.iter().map(|a| a.name.as_str()).collect();
                    ToolResult::error(format!("No arrangement named '{w}'. Available: {names:?}"))
                })?;
            Some(hit.id.clone())
        }
    };
    Ok(one(
        "apply_song_arrangement",
        json!({"regionId": region.id, "arrangementId": id}),
        json!({"song": region.name, "arrangement": wanted.unwrap_or("original")}),
    ))
}

/// Create or update an arrangement: `sections` are the original's sections in
/// the order they should play, repeats allowed. The same `name` updates that
/// arrangement (its edited blocks keep their content when the block stays in
/// the same place). `apply: true` also writes it to the timeline.
pub fn save_arrangement(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let name = text(args, "name")?;
    if name.eq_ignore_ascii_case("original") {
        return fail("'original' is the song as it was; pick another name for the arrangement");
    }
    let wanted: Vec<&str> = args
        .get("sections")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ToolResult::error("'sections' must be a non-empty list of section names"))?;
    let available = original_sections(song, region);
    if available.is_empty() {
        return fail(format!(
            "'{}' has no section marks to arrange; create them first (create_section_marker)",
            region.name
        ));
    }
    let mut ids = Vec::new();
    for query in &wanted {
        ids.push(resolve_original_section(&available, query).map_err(ToolResult::error)?);
    }

    let saved: &[libretracks_core::model::Arrangement] =
        region.structure.as_ref().map_or(&[], |s| s.arrangements.as_slice());
    let existing = saved.iter().find(|a| a.name.trim().eq_ignore_ascii_case(name));
    let arrangement_id = match existing {
        Some(a) => a.id.clone(),
        None => {
            let slug: String = fold_text(name)
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '-' })
                .collect::<String>()
                .trim_matches('-')
                .to_string();
            let base = format!("mcp-{slug}");
            let mut candidate = base.clone();
            let mut n = 2;
            while saved.iter().any(|a| a.id == candidate) {
                candidate = format!("{base}-{n}");
                n += 1;
            }
            candidate
        }
    };
    let old_blocks = existing.map(|a| a.blocks.as_slice()).unwrap_or(&[]);
    let mut used: Vec<String> = Vec::new();
    let mut blocks = Vec::new();
    for (index, section) in ids.iter().enumerate() {
        let kept = old_blocks
            .get(index)
            .filter(|b| &b.section_marker_id == section && !used.contains(&b.id))
            .map(|b| b.id.clone());
        let id = kept.unwrap_or_else(|| {
            let mut n = index + 1;
            loop {
                let candidate = format!("{arrangement_id}-b{n}");
                if !used.contains(&candidate) && !old_blocks.iter().any(|b| b.id == candidate) {
                    break candidate;
                }
                n += 1;
            }
        });
        used.push(id.clone());
        blocks.push(json!({"id": id, "sectionMarkerId": section}));
    }
    let apply = args.get("apply").and_then(Value::as_bool).unwrap_or(false);
    Ok(one(
        "save_song_arrangement",
        json!({
            "regionId": region.id,
            "arrangement": {"id": arrangement_id, "name": name, "blocks": blocks},
            "apply": apply,
        }),
        json!({
            "song": region.name, "arrangement": name, "updated": existing.is_some(),
            "sections": wanted, "applied": apply,
            "next": (!apply).then_some("Not applied yet: call apply_song_arrangement to hear it on the timeline."),
        }),
    ))
}

/// Delete a saved arrangement by name. If it is the applied one the song goes
/// back to its original first (the command does it, in the same undo step).
pub fn delete_arrangement(song: &Song, args: &Value) -> Planned {
    let region = song_of(song, args)?;
    let wanted = text(args, "arrangement")?;
    let structure = region
        .structure
        .as_ref()
        .ok_or_else(|| ToolResult::error(format!("'{}' has no saved arrangements", region.name)))?;
    let hit = structure
        .arrangements
        .iter()
        .find(|a| a.id == wanted || a.name.trim().eq_ignore_ascii_case(wanted))
        .ok_or_else(|| {
            let names: Vec<&str> = structure.arrangements.iter().map(|a| a.name.as_str()).collect();
            ToolResult::error(format!("No arrangement named '{wanted}'. Available: {names:?}"))
        })?;
    Ok(one(
        "delete_song_arrangement",
        json!({"regionId": region.id, "arrangementId": hit.id}),
        json!({
            "song": region.name, "deleted": hit.name,
            "wasApplied": structure.applied_arrangement_id.as_deref() == Some(hit.id.as_str()),
            "undo": "Call undo to restore it.",
        }),
    ))
}

pub fn undo() -> Plan {
    one("undo_action", Value::Null, json!({}))
}

pub fn redo() -> Plan {
    one("redo_action", Value::Null, json!({}))
}

pub fn save_session() -> Plan {
    one("save_project", Value::Null, json!({"saved": true}))
}

/// `template` is a song-template name (as listed), `none`, `builtin:band` or
/// a path inside the allowed folders.
fn template_reference(
    template: Option<&str>,
    known: &[(String, String)],
    guard: &PathGuard,
) -> Result<Option<String>, ToolResult> {
    let Some(raw) = template.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if raw == "none" || raw == "builtin:band" {
        return Ok(Some(raw.to_string()));
    }
    if let Some((_, path)) = known.iter().find(|(name, path)| name.eq_ignore_ascii_case(raw) || path == raw) {
        return Ok(Some(path.clone()));
    }
    guard
        .check(raw)
        .map(|p| Some(p.to_string_lossy().to_string()))
        .map_err(ToolResult::error)
}

pub fn create_song(args: &Value, templates: &[(String, String)], guard: &PathGuard) -> Planned {
    let name = text(args, "name")?;
    let template = template_reference(args.get("template").and_then(Value::as_str), templates, guard)?;
    Ok(one(
        "create_empty_song",
        json!({"name": name, "template": template}),
        json!({"name": name, "template": template}),
    ))
}

pub fn open_session(args: &Value, guard: &PathGuard) -> Planned {
    let path = guard.check(text(args, "path")?).map_err(ToolResult::error)?;
    Ok(Plan {
        steps: vec![Step::ProjectWork {
            command: "start_open_project_from_path",
            args: json!({"songFile": path.to_string_lossy()}),
        }],
        info: json!({"opened": path.to_string_lossy()}),
    })
}

pub fn create_session(
    args: &Value,
    templates: &[(String, String)],
    guard: &PathGuard,
) -> Planned {
    let name = text(args, "name")?;
    let parent = match args.get("parentFolder").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
        Some(p) => Some(guard.check(p).map_err(ToolResult::error)?.to_string_lossy().to_string()),
        None => None,
    };
    let template = template_reference(args.get("template").and_then(Value::as_str), templates, guard)?;
    let step = match template.filter(|t| t != "none" && t != "builtin:band") {
        Some(path) => Step::ProjectWork {
            command: "start_create_song_from_template_named_at",
            args: json!({"templatePath": path, "name": name, "parentDir": parent}),
        },
        None => Step::ProjectWork {
            command: "start_create_song_named_at",
            args: json!({"name": name, "parentDir": parent}),
        },
    };
    Ok(Plan {
        steps: vec![step],
        info: json!({"session": name}),
    })
}

pub fn import_external_project(song: Option<&Song>, args: &Value, guard: &PathGuard) -> Planned {
    let path = guard.check(text(args, "path")?).map_err(ToolResult::error)?;
    // By default the project lands after the last song.
    let at = args
        .get("insertAtSeconds")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| song.map_or(0.0, |s| s.regions.iter().map(|r| r.end_seconds).fold(0.0, f64::max)));
    Ok(Plan {
        steps: vec![Step::ProjectWork {
            command: "start_import_external_project_from_path",
            args: json!({"projectPath": path.to_string_lossy(), "insertAtSeconds": at}),
        }],
        info: json!({"project": path.to_string_lossy(), "insertAtSeconds": at}),
    })
}

pub fn import_song_package(song: Option<&Song>, args: &Value, guard: &PathGuard) -> Planned {
    let path = guard.check(text(args, "path")?).map_err(ToolResult::error)?;
    Ok(import_package_at(song, args, &path))
}

/// Import a package from a path already known to be allowed: at
/// `insertAtSeconds`, or after the last song.
pub fn import_package_at(song: Option<&Song>, args: &Value, path: &std::path::Path) -> Plan {
    let at = args
        .get("insertAtSeconds")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| song.map_or(0.0, |s| s.regions.iter().map(|r| r.end_seconds).fold(0.0, f64::max)));
    one(
        "import_song_package",
        json!({"packagePath": path.to_string_lossy(), "insertAtSeconds": at}),
        json!({"package": path.to_string_lossy(), "insertAtSeconds": at}),
    )
}

pub fn export_song_package(song: &Song, args: &Value, guard: &PathGuard) -> Planned {
    let region = song_of(song, args)?;
    let path = guard.check(text(args, "path")?).map_err(ToolResult::error)?;
    Ok(one(
        "export_region_as_package_at",
        json!({
            "regionId": region.id, "writePath": path.to_string_lossy(),
            "includeAudio": args.get("includeAudio").and_then(Value::as_bool).unwrap_or(true),
            "includeVideo": false,
        }),
        json!({"song": region.name, "package": path.to_string_lossy()}),
    ))
}

fn file_entry(path: &std::path::Path) -> Value {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    json!({"fileName": name, "sourcePath": path.to_string_lossy()})
}

/// Audio files to the session library (no song involved).
pub fn import_audio(args: &Value, guard: &PathGuard) -> Planned {
    let files = checked_files(args, guard)?;
    let entries: Vec<Value> = files.iter().map(|p| file_entry(p)).collect();
    let count = entries.len();
    Ok(one(
        "import_audio_files_from_paths",
        json!({"files": entries}),
        json!({"files": count}),
    ))
}

fn checked_files(args: &Value, guard: &PathGuard) -> Result<Vec<std::path::PathBuf>, ToolResult> {
    let raw: Vec<&str> = args
        .get("files")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if raw.is_empty() {
        return fail("'files' must list at least one audio file path");
    }
    raw.iter()
        .map(|p| guard.check(p).map_err(ToolResult::error))
        .collect()
}

/// Stems into a song: imported, then dropped at the song's start so the song
/// template names, groups and colours the new tracks.
pub fn import_stems(song: &Song, args: &Value, files: Vec<std::path::PathBuf>) -> Planned {
    let region = song_of(song, args)?;
    if files.is_empty() {
        return fail("No audio files found to import");
    }
    Ok(Plan {
        steps: vec![Step::ImportAndPlace {
            files: files.iter().map(|p| file_entry(p)).collect(),
            start_seconds: region.start_seconds,
        }],
        info: json!({"song": region.name, "files": files.len()}),
    })
}

/// What a stem import added, by diffing the tracks before and after: which
/// track came out of which place in the template.
pub fn new_tracks_report(before: &Song, after: &Song, region: &SongRegion) -> Value {
    let existing: Vec<&str> = before.tracks.iter().map(|t| t.id.as_str()).collect();
    let added: Vec<&Track> = tracks_of(after, region)
        .into_iter()
        .filter(|t| !existing.contains(&t.id.as_str()))
        .collect();
    let rows: Vec<Value> = added
        .iter()
        .map(|t| {
            let clip = after.clips.iter().find(|c| c.track_id == t.id);
            let folder = t
                .parent_track_id
                .as_ref()
                .and_then(|p| after.tracks.iter().find(|x| &x.id == p))
                .map(|p| p.name.clone());
            json!({
                "trackId": t.id,
                "track": t.name,
                "folder": folder,
                "color": t.color,
                "file": clip.map(|c| c.file_path.rsplit(['/', '\\']).next().unwrap_or("").to_string()),
            })
        })
        .collect();
    json!({"newTracks": rows, "count": rows.len()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn song() -> Song {
        let mut s: Song = serde_json::from_value(json!({
            "id": "s", "title": "T", "artist": null, "key": null, "bpm": 120.0,
            "durationSeconds": 400.0, "tracks": [], "clips": [], "sectionMarkers": []
        }))
        .unwrap();
        s.regions = ["Alfa", "Beta", "Gamma", "Delta"]
            .iter()
            .enumerate()
            .map(|(i, n)| {
                serde_json::from_value(json!({
                    "id": format!("r{i}"), "name": n,
                    "startSeconds": i as f64 * 100.0, "endSeconds": i as f64 * 100.0 + 100.0
                }))
                .unwrap()
            })
            .collect();
        s
    }

    fn commands(plan: &Plan) -> Vec<(String, Value)> {
        plan.steps
            .iter()
            .filter_map(|s| match s {
                Step::Command { command, args } => Some((command.to_string(), args.clone())),
                _ => None,
            })
            .collect()
    }

    fn apply_moves(mut order: Vec<&str>, moves: &[(String, Value)]) -> Vec<String> {
        for (_, args) in moves {
            let id = args["regionId"].as_str().unwrap();
            let to = args["targetIndex"].as_u64().unwrap() as usize;
            let from = order.iter().position(|x| *x == id).unwrap();
            let item = order.remove(from);
            order.insert(to.min(order.len()), item);
        }
        order.into_iter().map(str::to_string).collect()
    }

    // C4
    #[test]
    fn reorder_by_names_produces_the_asked_order() {
        let s = song();
        let plan = reorder_songs(&s, &json!({"order": ["Delta", "gamma"]})).unwrap();
        let moves = commands(&plan);
        assert_eq!(apply_moves(vec!["r0", "r1", "r2", "r3"], &moves), ["r3", "r2", "r0", "r1"]);
        assert_eq!(plan.info["order"], json!(["Delta", "Gamma", "Alfa", "Beta"]));
        // Already in that order: nothing to do.
        let none = reorder_songs(&s, &json!({"order": ["Alfa", "Beta"]})).unwrap();
        assert!(none.steps.is_empty());
        // A full reversal needs at most n-1 moves.
        let rev = reorder_songs(&s, &json!({"order": ["4", "3", "2", "1"]})).unwrap();
        assert!(commands(&rev).len() <= 3);
        assert_eq!(apply_moves(vec!["r0", "r1", "r2", "r3"], &commands(&rev)), ["r3", "r2", "r1", "r0"]);
    }

    #[test]
    fn reorder_with_an_ambiguous_or_unknown_name_changes_nothing() {
        let mut s = song();
        s.regions[0].name = "Alfa uno".into();
        s.regions[1].name = "Alfa dos".into();
        let err = match reorder_songs(&s, &json!({"order": ["Alfa", "Delta"]})) {
            Err(e) => e,
            Ok(_) => panic!("must not plan"),
        };
        assert!(err.is_error);
        assert!(err.value.as_str().unwrap().contains("ambiguous"));
        assert!(reorder_songs(&s, &json!({"order": ["Nope"]})).is_err());
        assert!(reorder_songs(&s, &json!({"order": ["Delta", "delta"]})).is_err());
    }

    #[test]
    fn rename_delete_medley_and_arrangement_plan_one_command_each() {
        let s = song();
        let rename = rename_song(&s, &json!({"song": "2", "name": "Nueva"})).unwrap();
        let steps = commands(&rename);
        assert_eq!(steps[0].0, "update_song_region");
        assert_eq!(steps[0].1["regionId"], "r1");
        assert_eq!(steps[0].1["startSeconds"], 100.0);
        assert_eq!(steps[0].1["endSeconds"], 200.0);

        let del = delete_song(&s, &json!({"song": "Gamma"})).unwrap();
        assert_eq!(del.info["deleted"]["name"], "Gamma");
        assert_eq!(commands(&del)[0].0, "delete_song_region");

        let medley = create_medley(&s, &json!({"songs": ["Alfa", "Beta"], "name": "M"})).unwrap();
        let args = &commands(&medley)[0].1;
        assert_eq!(args["plan"]["songs"][1]["regionId"], "r1");
        assert_eq!(args["plan"]["closeGaps"], true);
        assert!(create_medley(&s, &json!({"songs": ["Alfa"], "name": "M"})).is_err());

        let original = apply_arrangement(&s, &json!({"song": "Alfa"})).unwrap();
        assert!(commands(&original)[0].1["arrangementId"].is_null());
        assert!(apply_arrangement(&s, &json!({"song": "Alfa", "arrangement": "X"})).is_err());
    }

    fn song_with_sections() -> Song {
        let mut s = song();
        s.section_markers = [("verso", "Verso", "verse", 0.0), ("coro", "Coro", "chorus", 30.0), ("puente", "Puente", "bridge", 60.0)]
            .iter()
            .map(|(id, name, kind, at)| {
                serde_json::from_value(json!({
                    "id": id, "name": name, "kind": kind, "startSeconds": at, "digit": null
                }))
                .unwrap()
            })
            .collect();
        s
    }

    fn block_sections(args: &Value) -> Vec<String> {
        args["arrangement"]["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["sectionMarkerId"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn save_arrangement_maps_section_names_to_blocks_without_applying() {
        let s = song_with_sections();
        let plan = save_arrangement(
            &s,
            &json!({"song": "Alfa", "name": "Corto", "sections": ["verso", "Coro", "coro", "Puente"]}),
        )
        .unwrap();
        let steps = commands(&plan);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].0, "save_song_arrangement");
        assert_eq!(steps[0].1["regionId"], "r0");
        assert_eq!(steps[0].1["apply"], false);
        assert_eq!(steps[0].1["arrangement"]["id"], "mcp-corto");
        assert_eq!(block_sections(&steps[0].1), ["verso", "coro", "coro", "puente"]);
        let ids: Vec<&str> = steps[0].1["arrangement"]["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["id"].as_str().unwrap())
            .collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 4, "every block needs its own id: {ids:?}");

        let applied = save_arrangement(
            &s,
            &json!({"song": "Alfa", "name": "Corto", "sections": ["Verso"], "apply": true}),
        )
        .unwrap();
        assert_eq!(commands(&applied)[0].1["apply"], true);
    }

    #[test]
    fn save_arrangement_refuses_what_it_cannot_place() {
        let s = song_with_sections();
        for args in [
            json!({"song": "Alfa", "name": "X", "sections": ["Solo"]}),
            json!({"song": "Alfa", "name": "X", "sections": []}),
            json!({"song": "Alfa", "name": "Original", "sections": ["Verso"]}),
            json!({"song": "Alfa", "sections": ["Verso"]}),
            // Beta has no section marks at all.
            json!({"song": "Beta", "name": "X", "sections": ["Verso"]}),
        ] {
            assert!(save_arrangement(&s, &args).is_err(), "{args}");
        }
        let mut twins = song_with_sections();
        twins.section_markers[2].name = "Coro".into();
        let err = match save_arrangement(&twins, &json!({"song": "Alfa", "name": "X", "sections": ["Coro"]})) {
            Err(e) => e,
            Ok(_) => panic!("ambiguous name must not plan"),
        };
        assert!(err.value.as_str().unwrap().contains("ambiguous"));
        // The id disambiguates.
        assert!(save_arrangement(&twins, &json!({"song": "Alfa", "name": "X", "sections": ["puente"]})).is_ok());
    }

    #[test]
    fn updating_by_name_keeps_the_ids_of_blocks_that_stay_in_place_and_delete_finds_it() {
        use libretracks_core::model::{Arrangement, ArrangementBlock, OriginalSection, OriginalSnapshot, SongStructure};
        let mut s = song_with_sections();
        let block = |id: &str, section: &str| ArrangementBlock {
            id: id.into(),
            section_marker_id: section.into(),
            content: None,
        };
        let section = |id: &str, a: f64, b: f64| OriginalSection {
            marker_id: id.into(),
            start_seconds: a,
            end_seconds: b,
        };
        s.regions[0].structure = Some(SongStructure {
            original: OriginalSnapshot {
                section_markers: s.section_markers.clone(),
                ..Default::default()
            },
            sections: vec![section("verso", 0.0, 30.0), section("coro", 30.0, 60.0), section("puente", 60.0, 100.0)],
            arrangements: vec![Arrangement {
                id: "dom".into(),
                name: "Domingo".into(),
                blocks: vec![block("b1", "verso"), block("b2", "coro")],
            }],
            applied_arrangement_id: Some("dom".into()),
        });
        // The timeline now shows an arranged copy: sections still come from the original.
        s.section_markers.clear();

        let plan = save_arrangement(
            &s,
            &json!({"song": "Alfa", "name": "domingo", "sections": ["Verso", "Puente", "Coro"]}),
        )
        .unwrap();
        let args = &commands(&plan)[0].1;
        assert_eq!(args["arrangement"]["id"], "dom");
        assert_eq!(plan.info["updated"], true);
        assert_eq!(args["arrangement"]["blocks"][0]["id"], "b1");
        assert_ne!(args["arrangement"]["blocks"][1]["id"], "b2", "b2 held another section");
        assert_eq!(block_sections(args), ["verso", "puente", "coro"]);

        let del = delete_arrangement(&s, &json!({"song": "Alfa", "arrangement": "DOMINGO"})).unwrap();
        assert_eq!(commands(&del)[0].0, "delete_song_arrangement");
        assert_eq!(commands(&del)[0].1["arrangementId"], "dom");
        assert_eq!(del.info["wasApplied"], true);
        assert!(delete_arrangement(&s, &json!({"song": "Alfa", "arrangement": "Nope"})).is_err());
        assert!(delete_arrangement(&s, &json!({"song": "Beta", "arrangement": "Domingo"})).is_err());
    }

    // C1
    #[test]
    fn paths_outside_the_roots_are_refused_naming_the_roots() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib");
        let outside = dir.path().join("elsewhere");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(root.join("a.wav"), b"x").unwrap();
        fs::write(outside.join("b.wav"), b"x").unwrap();
        let guard = PathGuard::from_roots(vec![root.clone()]);

        let ok = import_audio(&json!({"files": [root.join("a.wav").to_str().unwrap()]}), &guard).unwrap();
        assert_eq!(commands(&ok)[0].0, "import_audio_files_from_paths");
        assert_eq!(commands(&ok)[0].1["files"][0]["fileName"], "a.wav");

        let bad = match import_audio(
            &json!({"files": [root.join("a.wav").to_str().unwrap(), outside.join("b.wav").to_str().unwrap()]}),
            &guard,
        ) {
            Err(e) => e,
            Ok(_) => panic!("outside file must be refused"),
        };
        let message = bad.value.as_str().unwrap();
        assert!(message.contains(root.to_str().unwrap()), "{message}");

        for result in [
            open_session(&json!({"path": outside.join("s.ltsession").to_str().unwrap()}), &guard),
            import_external_project(None, &json!({"path": "C:/Windows/x.als"}), &guard),
            import_song_package(None, &json!({"path": outside.join("x.ltpkg").to_str().unwrap()}), &guard),
            create_session(&json!({"name": "n", "parentFolder": outside.to_str().unwrap()}), &[], &guard),
        ] {
            assert!(result.is_err());
        }
        // The song template path obeys the same guard; a known name needs none.
        let known = vec![("Banda".to_string(), "C:/templates/banda.lttemplate".to_string())];
        let by_name = create_song(&json!({"name": "X", "template": "banda"}), &known, &guard).unwrap();
        assert_eq!(commands(&by_name)[0].1["template"], "C:/templates/banda.lttemplate");
        assert!(create_song(&json!({"name": "X", "template": outside.join("t.lttemplate").to_str().unwrap()}), &known, &guard).is_err());
    }

    // C2 (the report; the naming itself is `organise_stem_drop`, already tested)
    #[test]
    fn the_stem_report_says_which_track_came_from_which_file() {
        let before = song();
        let mut after = song();
        let region = after.regions[0].clone();
        for (i, (name, file)) in [("Kick", "Kick.wav"), ("Bass", "Bass.wav")].iter().enumerate() {
            let mut t: Track = serde_json::from_value(json!({
                "id": format!("t{i}"), "name": name, "kind": "audio", "parentTrackId": null,
                "volume": 1.0, "pan": 0.0, "muted": false, "solo": false
            }))
            .unwrap();
            t.color = Some("#ff0000".into());
            after.tracks.push(t);
            after.clips.push(
                serde_json::from_value(json!({
                    "id": format!("c{i}"), "trackId": format!("t{i}"), "filePath": format!("D:/stems/{file}"),
                    "timelineStartSeconds": 0.0, "sourceStartSeconds": 0.0, "durationSeconds": 10.0,
                    "gain": 1.0, "fadeInSeconds": null, "fadeOutSeconds": null
                }))
                .unwrap(),
            );
        }
        let report = new_tracks_report(&before, &after, &region);
        assert_eq!(report["count"], 2);
        assert_eq!(report["newTracks"][0]["track"], "Kick");
        assert_eq!(report["newTracks"][0]["file"], "Kick.wav");
        assert_eq!(report["newTracks"][1]["color"], "#ff0000");
    }

    #[test]
    fn import_stems_places_at_the_start_of_the_song() {
        let s = song();
        let plan = import_stems(&s, &json!({"song": "Gamma"}), vec!["D:/a/Kick.wav".into()]).unwrap();
        match &plan.steps[0] {
            Step::ImportAndPlace { start_seconds, files } => {
                assert_eq!(*start_seconds, 200.0);
                assert_eq!(files[0]["fileName"], "Kick.wav");
            }
            _ => panic!("expected ImportAndPlace"),
        }
        assert!(import_stems(&s, &json!({"song": "Gamma"}), vec![]).is_err());
    }
}
