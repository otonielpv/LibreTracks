//! The tool handler: maps each catalogue tool to what it reads or the command
//! it runs. Reads take a copy of the song under the session lock and release
//! it before computing; edits never write the model here, they go through
//! `exec::run_command` (one path, one undo step).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::future::BoxFuture;
use libretracks_core::model::Song;
use libretracks_core::track_matching::fold_text;
use libretracks_mcp::{CallContext, McpRuntime, Role, ToolHandler, ToolResult};
use serde_json::{json, Value};
use tauri::{AppHandle, Listener, Manager};

use super::exec::run_command;
use super::plans::{self, Plan, Step};
use super::resolve::{resolve_song, ResolveError};
use super::summary;
use crate::infra::settings::AppSettingsStore;
use crate::state::DesktopState;

use libretracks_mcp::MANUAL;

pub struct McpTools {
    pub app: AppHandle,
    pub runtime: Arc<McpRuntime>,
}

impl ToolHandler for McpTools {
    fn call(&self, name: &str, args: Value, ctx: CallContext) -> BoxFuture<'static, ToolResult> {
        let app = self.app.clone();
        let runtime = self.runtime.clone();
        let name = name.to_string();
        Box::pin(async move { dispatch(&app, &runtime, &name, args, ctx.role).await })
    }
}

pub fn resolve_failure(error: ResolveError) -> ToolResult {
    ToolResult::error(error.message())
}

/// A copy of the open song (the session timeline) and its folder.
pub fn load_song(app: &AppHandle) -> Result<(Song, Option<PathBuf>), String> {
    let state = app.state::<DesktopState>();
    let session = state
        .session
        .lock()
        .map_err(|_| "session unavailable".to_string())?;
    let song = session
        .engine
        .song()
        .cloned()
        .ok_or_else(|| "No session is open. Ask the user to open or create one.".to_string())?;
    Ok((song, session.song_dir.clone()))
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn arg_usize(args: &Value, key: &str, default: usize) -> usize {
    args.get(key)
        .and_then(Value::as_u64)
        .map_or(default, |v| v as usize)
}

async fn dispatch(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    name: &str,
    args: Value,
    role: Role,
) -> ToolResult {
    match name {
        "get_app_state" => app_state(app, runtime, role).await,
        "get_session_overview" => {
            let (song, _) = match load_song(app) {
                Ok(v) => v,
                Err(e) => return ToolResult::error(e),
            };
            let snapshot = snapshot(app, role).await;
            let extra = json!({
                "automationCueCount": snapshot.as_ref().and_then(|s| s["automationCues"].as_array()).map(Vec::len),
                "mixSceneCount": snapshot.as_ref().and_then(|s| s["mixScenes"].as_array()).map(Vec::len),
            });
            ToolResult::ok(summary::session_overview(&song, extra))
        }
        "get_song" => {
            let (song, _) = match load_song(app) {
                Ok(v) => v,
                Err(e) => return ToolResult::error(e),
            };
            let region = match resolve_song(&song, arg_str(&args, "song").unwrap_or_default()) {
                Ok(r) => r,
                Err(e) => return resolve_failure(e),
            };
            let include: Vec<String> = args
                .get("include")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            ToolResult::ok(summary::song_detail(
                &song,
                region,
                &include,
                arg_usize(&args, "offset", 0),
                arg_usize(&args, "limit", summary::DEFAULT_PAGE),
            ))
        }
        "get_energy_profile" => {
            let (song, _) = match load_song(app) {
                Ok(v) => v,
                Err(e) => return ToolResult::error(e),
            };
            let region = match resolve_song(&song, arg_str(&args, "song").unwrap_or_default()) {
                Ok(r) => r,
                Err(e) => return resolve_failure(e),
            };
            ToolResult::ok(summary::energy_profile(&song, region, arg_usize(&args, "barsPerValue", 1)))
        }
        "list_library_places" => {
            let places = settings(app).map(|s| s.library_places).unwrap_or_default();
            ToolResult::ok(json!({
                "places": places.iter().map(|p| json!({"path": p, "exists": Path::new(p).is_dir()})).collect::<Vec<_>>(),
            }))
        }
        "search_library" => {
            let places = settings(app).map(|s| s.library_places).unwrap_or_default();
            let query = arg_str(&args, "query").unwrap_or_default().to_string();
            let limit = arg_usize(&args, "limit", 30).clamp(1, 100);
            let found = tauri::async_runtime::spawn_blocking(move || {
                search_places(&places.iter().map(PathBuf::from).collect::<Vec<_>>(), &query, limit)
            })
            .await
            .unwrap_or_default();
            ToolResult::ok(json!({"results": found, "limit": limit}))
        }
        "list_session_templates" => ToolResult::ok(json!({
            "templates": crate::state::list_default_templates(app),
        })),
        "list_song_templates" => {
            let default = settings(app).and_then(|s| s.default_song_template);
            ToolResult::ok(json!({
                "builtin": {"reference": crate::state::BUILTIN_BAND_TEMPLATE, "name": "Band"},
                "none": crate::state::NO_TEMPLATE,
                "templates": crate::state::list_default_templates(app),
                "default": default,
            }))
        }
        "get_manual" => ToolResult::ok(manual(arg_str(&args, "topic"))),
        "get_activity_log" => ToolResult::ok(json!({
            "entries": runtime.activity.recent(arg_usize(&args, "limit", 50).min(200)),
        })),
        other => {
            if let Some(result) = structure_tool(app, role, other, &args).await {
                return result;
            }
            if let Some(result) = mix_tool(app, role, other, &args).await {
                return result;
            }
            if let Some(result) = chart_tool(app, role, other, &args).await {
                return result;
            }
            if let Some(result) = cue_tool(app, runtime, role, other, &args).await {
                return result;
            }
            if let Some(result) = transport_tool(app, role, other, &args).await {
                return result;
            }
            if let Some(result) = super::exports::export_tool(app, runtime, role, other, &args).await {
                return result;
            }
            if let Some(result) = super::cloud::cloud_tool(app, runtime, role, other, &args).await {
                return result;
            }
            match edit_tool(app, runtime, other, &args, role).await {
                Some(result) => result,
                None => ToolResult::error(format!("Tool '{other}' is not implemented yet")),
            }
        }
    }
}

const AUDIO_EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "ogg", "aiff", "aif", "m4a"];

fn templates(app: &AppHandle) -> Vec<(String, String)> {
    crate::state::list_default_templates(app)
        .into_iter()
        .map(|t| (t.name, t.path))
        .collect()
}

/// The audio files directly inside `folder` (an already-checked path).
fn audio_in_folder(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files.truncate(200);
    files
}

/// Session and set-building tools. `None` = not one of them.
async fn edit_tool(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    name: &str,
    args: &Value,
    role: Role,
) -> Option<ToolResult> {
    let guard = &runtime.paths;
    // Tools that need no song: planned from the arguments alone.
    let song_free = match name {
        "open_session" => Some(plans::open_session(args, guard)),
        "create_session" => Some(plans::create_session(args, &templates(app), guard)),
        "save_session" => Some(Ok(plans::save_session())),
        "undo" => Some(Ok(plans::undo())),
        "redo" => Some(Ok(plans::redo())),
        "create_song" => Some(plans::create_song(args, &templates(app), guard)),
        "import_audio" => Some(plans::import_audio(args, guard)),
        "import_song_package" => {
            let song = load_song(app).ok().map(|(s, _)| s);
            Some(plans::import_song_package(song.as_ref(), args, guard))
        }
        "import_external_project" => {
            let song = load_song(app).ok().map(|(s, _)| s);
            Some(plans::import_external_project(song.as_ref(), args, guard))
        }
        _ => None,
    };
    if let Some(planned) = song_free {
        return Some(match planned {
            Ok(plan) => run_plan(app, role, plan, None).await,
            Err(result) => result,
        });
    }

    let wants_song = matches!(
        name,
        "rename_song"
            | "delete_song"
            | "reorder_songs"
            | "create_medley"
            | "apply_song_arrangement"
            | "save_song_arrangement"
            | "delete_song_arrangement"
            | "import_stems_to_song"
    );
    if !wants_song {
        return None;
    }
    let (song, _) = match load_song(app) {
        Ok(v) => v,
        Err(e) => return Some(ToolResult::error(e)),
    };
    let mut report_for: Option<String> = None;
    let planned = match name {
        "rename_song" => plans::rename_song(&song, args),
        "delete_song" => plans::delete_song(&song, args),
        "reorder_songs" => plans::reorder_songs(&song, args),
        "create_medley" => plans::create_medley(&song, args),
        "apply_song_arrangement" => plans::apply_arrangement(&song, args),
        "save_song_arrangement" => plans::save_arrangement(&song, args),
        "delete_song_arrangement" => plans::delete_arrangement(&song, args),
        _ => {
            // import_stems_to_song: a folder or a list of files, both checked.
            let files: Result<Vec<PathBuf>, ToolResult> = if let Some(folder) = arg_str(args, "folder") {
                guard
                    .check(folder)
                    .map(|p| audio_in_folder(&p))
                    .map_err(ToolResult::error)
            } else {
                args.get("files")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(|p| guard.check(p).map_err(ToolResult::error))
                            .collect()
                    })
                    .unwrap_or_else(|| Err(ToolResult::error("Give either 'folder' or 'files'")))
            };
            match files {
                Ok(files) => {
                    report_for = resolve_song(&song, arg_str(args, "song").unwrap_or_default())
                        .ok()
                        .map(|r| r.id.clone());
                    plans::import_stems(&song, args, files)
                }
                Err(result) => Err(result),
            }
        }
    };
    Some(match planned {
        Ok(plan) => run_plan(app, role, plan, report_for.map(|id| (song, id))).await,
        Err(result) => result,
    })
}

/// Song-structure tools (tempo, meter, key, marks, analysis). `None` = not
/// one of them.
async fn structure_tool(app: &AppHandle, role: Role, name: &str, args: &Value) -> Option<ToolResult> {
    use super::structure as st;
    if !matches!(
        name,
        "set_tempo"
            | "set_tempo_ramp"
            | "set_time_signature"
            | "set_song_key"
            | "transpose_song"
            | "set_key_changes"
            | "set_song_warp"
            | "create_section_marker"
            | "update_section_marker"
            | "delete_section_marker"
            | "move_markers"
            | "set_song_loop"
            | "set_song_master_gain"
            | "analyze_song"
            | "apply_song_analysis"
    ) {
        return None;
    }
    let (song, _) = match load_song(app) {
        Ok(v) => v,
        Err(e) => return Some(ToolResult::error(e)),
    };
    if name == "analyze_song" {
        let (request, info) = match st::analyze_song_request(&song, args) {
            Ok(v) => v,
            Err(result) => return Some(result),
        };
        return Some(match run_command(app, role, "analyze_song", json!({"request": request})).await {
            Ok(result) if result["cancelled"] == true => ToolResult::error("The analysis was cancelled"),
            Ok(result) => ToolResult::ok(st::analysis_proposal(&result, info["song"].as_str().unwrap_or_default())),
            Err(error) => ToolResult::error(error),
        });
    }
    let planned = match name {
        "set_tempo" => st::set_tempo(&song, args),
        "set_tempo_ramp" => st::set_tempo_ramp(&song, args),
        "set_time_signature" => st::set_time_signature(&song, args),
        "set_song_key" => st::set_song_key(&song, args),
        "transpose_song" => st::transpose_song(&song, args),
        "set_key_changes" => st::set_key_changes(&song, args),
        "set_song_warp" => st::set_song_warp(&song, args),
        "create_section_marker" => st::create_section_marker(&song, args),
        "update_section_marker" => st::update_section_marker(&song, args),
        "delete_section_marker" => st::delete_section_marker(&song, args),
        "move_markers" => st::move_markers(&song, args),
        "set_song_loop" => st::set_song_loop(&song, args),
        "set_song_master_gain" => st::set_song_master_gain(&song, args),
        _ => st::apply_song_analysis(&song, args),
    };
    Some(match planned {
        Ok(plan) => run_plan(app, role, plan, None).await,
        Err(result) => result,
    })
}

/// Track and mix tools. `None` = not one of them.
async fn mix_tool(app: &AppHandle, role: Role, name: &str, args: &Value) -> Option<ToolResult> {
    use super::tracks as tk;
    const NAMES: &[&str] = &[
        "create_track", "update_track", "delete_tracks", "move_track", "set_track_mix", "set_track_eq",
        "apply_eq_preset", "list_eq_presets", "set_track_aliases", "color_tracks_by_group",
        "sort_tracks_by_group", "upsert_mix_scene", "delete_mix_scene", "trigger_mix_scene",
        "set_voice_guide", "set_metronome", "set_pad",
    ];
    if !NAMES.contains(&name) {
        return None;
    }
    // Planned from the arguments alone.
    let alone = match name {
        "sort_tracks_by_group" => Some(Ok(tk::sort_tracks_by_group())),
        "set_voice_guide" => Some(tk::set_voice_guide(args)),
        "set_pad" => Some(tk::set_pad(args)),
        "set_metronome" => Some(tk::set_metronome(args)),
        _ => None,
    };
    if let Some(planned) = alone {
        return Some(match planned {
            Ok(plan) => run_plan(app, role, plan, None).await,
            Err(result) => result,
        });
    }
    if name == "list_eq_presets" {
        return Some(match crate::commands::eq_presets::presets(app) {
            Ok(list) => ToolResult::ok(json!({
                "presets": list.iter().map(|p| json!({
                    "name": p.name, "factory": p.factory, "bands": p.eq.bands.len(),
                })).collect::<Vec<_>>(),
            })),
            Err(error) => ToolResult::error(error),
        });
    }
    // Scenes live in the session's automation state, not in the song.
    let scenes = || async {
        snapshot(app, role).await.map(|s| {
            s["mixScenes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| (x["id"].as_str().unwrap_or_default().to_string(), x["name"].as_str().unwrap_or_default().to_string()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    };
    let planned = match name {
        "upsert_mix_scene" => {
            let song = load_song(app).ok().map(|(s, _)| s);
            let existing = scenes().await.unwrap_or_default();
            tk::upsert_mix_scene(song.as_ref(), args, &existing)
        }
        "delete_mix_scene" => tk::delete_mix_scene(args, &scenes().await.unwrap_or_default()),
        "trigger_mix_scene" => tk::trigger_mix_scene(args, &scenes().await.unwrap_or_default()),
        _ => {
            let (song, _) = match load_song(app) {
                Ok(v) => v,
                Err(e) => return Some(ToolResult::error(e)),
            };
            match name {
                "create_track" => tk::create_track(&song, args),
                "update_track" => tk::update_track(&song, args),
                "delete_tracks" => tk::delete_tracks(&song, args),
                "move_track" => tk::move_track(&song, args),
                "set_track_mix" => tk::set_track_mix(&song, args),
                "set_track_eq" => tk::set_track_eq(&song, args),
                "set_track_aliases" => tk::set_track_aliases(&song, args),
                "color_tracks_by_group" => tk::color_tracks_by_group(&song, args),
                _ => match crate::commands::eq_presets::presets(app) {
                    Ok(list) => {
                        let values: Vec<Value> = list
                            .iter()
                            .map(|p| json!({"id": p.id, "name": p.name, "eq": p.eq}))
                            .collect();
                        tk::apply_eq_preset(&song, args, &values)
                    }
                    Err(error) => return Some(ToolResult::error(error)),
                },
            }
        }
    };
    Some(match planned {
        Ok(plan) => run_plan(app, role, plan, None).await,
        Err(result) => result,
    })
}

/// Lyrics and chords tools. The chart logic runs in the app window
/// (`bridge.rs`); here only names are resolved and the result is saved with
/// `set_song_region_chart`. `None` = not one of them.
async fn chart_tool(app: &AppHandle, role: Role, name: &str, args: &Value) -> Option<ToolResult> {
    use super::bridge::UiBridge;
    use super::charts as ch;
    const NAMES: &[&str] = &[
        "get_song_chart", "set_song_chart", "set_section_lyrics", "transpose_chart", "fit_chart_to_markers",
        "search_planning_center", "import_chart_from_planning_center", "link_lyrics_presentation",
    ];
    if super::lyrics_timing::NAMES.contains(&name) {
        return Some(lyrics_timing_tool(app, role, name, args).await);
    }
    if !NAMES.contains(&name) {
        return None;
    }
    Some(chart_tool_inner(app, role, name, args, app.state::<UiBridge>().inner(), &ch::TEXT_PREVIEW_CHARS).await)
}

/// Manual lyrics programming (pickup, repeats, follow, projection settings).
/// Pure planning in `lyrics_timing.rs`; each tool is one command.
async fn lyrics_timing_tool(app: &AppHandle, role: Role, name: &str, args: &Value) -> ToolResult {
    use super::lyrics_timing as lt;
    let (song, _) = match load_song(app) {
        Ok(v) => v,
        Err(e) => return ToolResult::error(e),
    };
    let planned = match name {
        "get_lyrics_settings" => {
            return match lt::get_lyrics_settings(&song, args) {
                Ok(value) => ToolResult::ok(value),
                Err(result) => result,
            }
        }
        "set_section_timing" => lt::set_section_timing(&song, args),
        "set_lyrics_follow" => lt::set_lyrics_follow(&song, args),
        "set_projection_settings" => lt::set_projection_settings(&song, args),
        "set_section_projection" => lt::set_section_projection(&song, args),
        _ => lt::set_projection_link(&song, args),
    };
    match planned {
        Ok(plan) => run_plan(app, role, plan, None).await,
        Err(result) => result,
    }
}

async fn chart_tool_inner(
    app: &AppHandle,
    role: Role,
    name: &str,
    args: &Value,
    bridge: &super::bridge::UiBridge,
    preview_chars: &usize,
) -> ToolResult {
    use super::charts as ch;
    if name == "search_planning_center" {
        return match pco_ready(app).await {
            Err(result) => result,
            Ok(()) => {
                let query = arg_str(args, "query").unwrap_or_default().trim().to_string();
                if query.is_empty() {
                    return ToolResult::error("Missing required text argument 'query'");
                }
                match crate::commands::pco::pco_search_songs(app.clone(), query, arg_usize(args, "page", 0) as u32).await {
                    Ok(page) => ToolResult::ok(json!({
                        "songs": page.items.iter().map(|s| json!({"id": s.id, "title": s.title, "author": s.author})).collect::<Vec<_>>(),
                        "hasMore": page.has_more,
                        "page": page.page,
                    })),
                    Err(error) => ToolResult::error(error.to_string()),
                }
            }
        };
    }
    let (song, _) = match load_song(app) {
        Ok(v) => v,
        Err(e) => return ToolResult::error(e),
    };
    if name == "link_lyrics_presentation" {
        return match ch::link_lyrics_presentation(&song, args) {
            Ok(plan) => run_plan(app, role, plan, None).await,
            Err(result) => result,
        };
    }
    let region = match ch::song_of(&song, args) {
        Ok(r) => r,
        Err(result) => return result,
    };
    let ask = |op: &'static str, extra: Value| {
        let input = ch::chart_input(&song, region, extra);
        async move { bridge.call(app, op, input).await }
    };
    let save = |chart: Value, info: Value| async move {
        run_plan(app, role, ch::save_chart(region, Some(chart), info), None).await
    };
    match name {
        "get_song_chart" => match ask("parts", json!({})).await {
            Err(e) => ToolResult::error(e),
            Ok(parts) => {
                let chart = region.chart.as_ref();
                let full = chart.map(|c| c.text.clone()).unwrap_or_default();
                let cut = full.chars().count() > *preview_chars;
                ToolResult::ok(json!({
                    "song": region.name,
                    "hasChart": chart.is_some(),
                    "text": if cut { full.chars().take(*preview_chars).collect::<String>() } else { full },
                    "textCut": cut,
                    "sections": parts["sections"],
                    "parts": parts["parts"],
                    "linkedMarks": chart.map(|c| c.links.len()).unwrap_or(0),
                    "source": chart.and_then(|c| c.source.as_ref()).map(|s| json!({"provider": s.provider, "updatedAt": s.updated_at})),
                }))
            }
        },
        "set_song_chart" => {
            let text = match ch::plain_arg(args, "text") {
                Ok(t) => t,
                Err(r) => return r,
            };
            let checked = match bridge.call(app, "validate", json!({"text": text})).await {
                Ok(v) => v,
                Err(e) => return ToolResult::error(e),
            };
            if checked["problems"].as_array().is_some_and(|p| !p.is_empty()) {
                return ch::validation_failure(&checked["problems"]);
            }
            save(
                ch::new_chart(region, &text),
                json!({"song": region.name, "bytes": text.len(), "linked": false,
                       "next": "Call fit_chart_to_markers to link its sections to the song's marks."}),
            )
            .await
        }
        "set_section_lyrics" => {
            let section = match ch::text(args, "section") {
                Ok(s) => s,
                Err(r) => return r,
            };
            let target = match ch::part_target(&song, region, section) {
                Ok(t) => t,
                Err(r) => return r,
            };
            let plain = match ch::plain_arg(args, "lines") {
                Ok(p) => p,
                Err(r) => return r,
            };
            let mut extra = target;
            extra["plain"] = json!(plain);
            match ask("set_part", extra).await {
                Err(e) => ToolResult::error(e),
                Ok(answer) if answer["problems"].as_array().is_some_and(|p| !p.is_empty()) => {
                    ch::validation_failure(&answer["problems"])
                }
                Ok(answer) if answer["changed"] == false => {
                    ToolResult::ok(json!({"song": region.name, "section": section, "unchanged": true}))
                }
                Ok(answer) => {
                    save(
                        answer["chart"].clone(),
                        json!({"song": region.name, "section": section, "lineTimesCleared": answer["clearedTimes"]}),
                    )
                    .await
                }
            }
        }
        "transpose_chart" => {
            let mut extra = json!({"semitones": args.get("semitones")});
            if let Some(flats) = args.get("flats").and_then(Value::as_bool) {
                extra["flats"] = json!(flats);
            }
            match ask("transpose", extra).await {
                Err(e) => ToolResult::error(e),
                Ok(answer) => {
                    save(
                        answer["chart"].clone(),
                        json!({"song": region.name, "semitones": answer["semitones"], "flats": answer["flats"]}),
                    )
                    .await
                }
            }
        }
        "fit_chart_to_markers" => match ask("fit", json!({})).await {
            Err(e) => ToolResult::error(e),
            Ok(answer) if args.get("apply").and_then(Value::as_bool).unwrap_or(false) => {
                save(
                    answer["chart"].clone(),
                    json!({"song": region.name, "applied": true, "report": answer["report"]}),
                )
                .await
            }
            Ok(answer) => ToolResult::ok(json!({
                "song": region.name, "applied": false, "report": answer["report"],
                "next": "Call again with apply: true to link the sections, or fix the chart first.",
            })),
        },
        _ => {
            // import_chart_from_planning_center
            if let Err(result) = pco_ready(app).await {
                return result;
            }
            let Some(song_id) = arg_str(args, "pcoSongId").map(str::to_string) else {
                return ToolResult::error("Missing 'pcoSongId': find it with search_planning_center");
            };
            let list = match crate::commands::pco::pco_arrangements(app.clone(), song_id.clone()).await {
                Ok(l) => l,
                Err(e) => return ToolResult::error(e.to_string()),
            };
            let wanted = arg_str(args, "arrangement").map(|a| a.trim().to_lowercase());
            let pick = match &wanted {
                Some(w) => list.iter().find(|a| a.id == *w || a.name.trim().to_lowercase() == *w),
                None if list.len() == 1 => list.first(),
                None => None,
            };
            let Some(pick) = pick else {
                return ToolResult::ok(json!({
                    "needsChoice": true,
                    "arrangements": list.iter().map(|a| json!({"id": a.id, "name": a.name, "key": a.chord_chart_key, "bpm": a.bpm})).collect::<Vec<_>>(),
                    "next": "Call again with the 'arrangement' you want.",
                }));
            };
            let arrangement = match crate::commands::pco::pco_arrangement(app.clone(), song_id, pick.id.clone()).await {
                Ok(a) => serde_json::to_value(a).unwrap_or(Value::Null),
                Err(e) => return ToolResult::error(e.to_string()),
            };
            let extra = json!({"arrangement": arrangement, "transpose": args.get("transpose").and_then(Value::as_bool).unwrap_or(false)});
            match ask("import_planning_center", extra).await {
                Err(e) => ToolResult::error(e),
                Ok(answer) if args.get("preview").and_then(Value::as_bool).unwrap_or(false) => ToolResult::ok(json!({
                    "song": region.name, "applied": false, "report": answer["report"],
                })),
                Ok(answer) => {
                    save(
                        answer["chart"].clone(),
                        json!({"song": region.name, "imported": pick.name, "report": answer["report"]}),
                    )
                    .await
                }
            }
        }
    }
}

/// Signed in to Planning Center (the user does that, in the app).
async fn pco_ready(app: &AppHandle) -> Result<(), ToolResult> {
    match crate::commands::pco::pco_status(app.clone()).await {
        Ok(status) => super::charts::pco_gate(status.configured, status.state),
        Err(error) => Err(ToolResult::error(error.to_string())),
    }
}

/// Cue tools: MIDI cues, automation cues and the cue library. Everything is
/// placed through the cue-library engine (`place_cue_items`, `apply_cue_pack`),
/// each one undo step. `None` = not one of them.
async fn cue_tool(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    name: &str,
    args: &Value,
) -> Option<ToolResult> {
    const NAMES: &[&str] = &[
        "list_cues", "place_midi_cue", "place_automation_cue", "delete_cues", "move_midi_clip",
        "create_midi_track", "set_midi_track_routing", "set_automation_track", "list_cue_library",
        "apply_cue_pack", "save_cue_pack_from_song", "import_cue_files",
    ];
    if !NAMES.contains(&name) {
        return None;
    }
    Some(cue_tool_inner(app, runtime, role, name, args).await)
}

/// The cue library and its files are the user's own (not reachable from the
/// network), so the assistant calls them directly, like the rest of its tools.
async fn library_value(app: &AppHandle) -> Result<Value, String> {
    let data = crate::commands::cue_library::list_cue_library(app.clone())?;
    serde_json::to_value(data).map_err(|e| e.to_string())
}

async fn read_files(paths: Vec<String>) -> Result<Value, String> {
    let preview = crate::commands::cue_library::read_cue_files(paths)?;
    serde_json::to_value(preview).map_err(|e| e.to_string())
}

async fn save_pack(app: &AppHandle, pack: Value) -> Result<(), String> {
    let pack: libretracks_core::cue_library::CuePack = serde_json::from_value(pack).map_err(|e| e.to_string())?;
    crate::commands::cue_library::save_cue_pack(pack, app.clone()).map(|_| ())
}

fn automation_cues(app: &AppHandle) -> Vec<libretracks_core::automation::AutomationCue> {
    app.state::<DesktopState>()
        .session
        .lock()
        .map(|s| s.automation_cue_list().to_vec())
        .unwrap_or_default()
}

async fn cue_tool_inner(
    app: &AppHandle,
    runtime: &Arc<McpRuntime>,
    role: Role,
    name: &str,
    args: &Value,
) -> ToolResult {
    use super::cues as cu;
    // No song needed: the library and the files.
    match name {
        "list_cue_library" => {
            return match library_value(app).await {
                Err(e) => ToolResult::error(e),
                Ok(data) => ToolResult::ok(json!({
                    "packs": data["packs"].as_array().map(|p| p.iter().map(cu::pack_summary).collect::<Vec<_>>()),
                    "items": data["items"].as_array().map(|i| i.iter().map(|x| {
                        json!({"id": x["id"], "name": x["name"], "group": x["group"], "type": x["body"]["type"]})
                    }).collect::<Vec<_>>()),
                })),
            };
        }
        "import_cue_files" => {
            let paths = match cu::import_paths(args, &runtime.paths) {
                Ok(p) => p,
                Err(result) => return result,
            };
            let preview = match read_files(paths).await {
                Ok(p) => p,
                Err(e) => return ToolResult::error(e),
            };
            let summary = json!({
                "items": preview["items"].as_array().map(|i| i.iter().map(|x| {
                    json!({"id": x["id"], "name": x["name"], "type": x["body"]["type"]})
                }).collect::<Vec<_>>()),
                "rules": preview["rules"].as_array().map_or(0, Vec::len),
                "scenes": preview["scenes"].as_array().map_or(0, Vec::len),
                "warnings": preview["warnings"],
            });
            let Some(pack_name) = arg_str(args, "saveAs").map(str::trim).filter(|n| !n.is_empty()) else {
                return ToolResult::ok(json!({"saved": false, "found": summary,
                    "next": "Call again with saveAs to keep it as a pack in the library."}));
            };
            let pack = json!({
                "format": "libretracks-cues", "version": 1,
                "id": format!("mcp-{}", pack_name.to_lowercase().replace(' ', "-")), "name": pack_name,
                "items": preview["items"], "rules": preview["rules"], "scenes": preview["scenes"],
            });
            return match save_pack(app, pack.clone()).await {
                Ok(_) => ToolResult::ok(json!({"saved": true, "pack": pack_name, "found": summary})),
                Err(e) => ToolResult::error(e),
            };
        }
        "set_automation_track" => {
            return match cu::set_automation_track(args) {
                Ok(plan) => run_plan(app, role, plan, None).await,
                Err(result) => result,
            };
        }
        _ => {}
    }
    let (song, _) = match load_song(app) {
        Ok(v) => v,
        Err(e) => return ToolResult::error(e),
    };
    let planned = match name {
        "create_midi_track" => Some(cu::create_midi_track(&song, args)),
        "set_midi_track_routing" => Some(cu::set_midi_track_routing(&song, args)),
        "move_midi_clip" => Some(cu::move_midi_clip(&song, args)),
        "delete_cues" => {
            let ids: Vec<String> = automation_cues(app).iter().map(|c| c.id.clone()).collect();
            Some(cu::delete_cues(&song, &ids, args))
        }
        _ => None,
    };
    if let Some(planned) = planned {
        return match planned {
            Ok(plan) => run_plan(app, role, plan, None).await,
            Err(result) => result,
        };
    }
    match name {
        "list_cues" => {
            let region = match cu::song_of(&song, args) {
                Ok(r) => r,
                Err(result) => return result,
            };
            let tracks = super::resolve::tracks_of(&song, region);
            let midi: Vec<Value> = song
                .midi_clips
                .iter()
                .filter(|c| tracks.iter().any(|t| t.id == c.track_id))
                .map(|c| {
                    let at = super::musical::At::from_source(&song, c.timeline_start_seconds);
                    json!({"id": c.id, "name": c.name,
                        "track": tracks.iter().find(|t| t.id == c.track_id).map(|t| t.name.clone()),
                        "at": cu::spot_json(&song, region, &cu::Spot { at }), "events": c.events.len()})
                })
                .collect();
            let automation: Vec<Value> = automation_cues(app)
                .iter()
                .filter(|c| c.at_seconds >= region.start_seconds && c.at_seconds < region.end_seconds)
                .map(|c| {
                    let at = super::musical::At::from_source(&song, c.at_seconds);
                    json!({"id": c.id, "name": c.name, "enabled": c.enabled, "actions": c.actions.len(),
                        "at": cu::spot_json(&song, region, &cu::Spot { at })})
                })
                .collect();
            ToolResult::ok(json!({"song": region.name, "midiClips": midi, "automationCues": automation}))
        }
        "place_midi_cue" | "place_automation_cue" => {
            let region = match cu::song_of(&song, args) {
                Ok(r) => r,
                Err(result) => return result,
            };
            let item = if name == "place_midi_cue" {
                cu::midi_item(args)
            } else {
                cu::automation_item(&song, region, args)
            };
            let item = match item {
                Ok(i) => i,
                Err(result) => return result,
            };
            let spots = match cu::positions(&song, region, args) {
                Ok(s) => s,
                Err(result) => return result,
            };
            let places: Vec<Value> = spots.iter().map(|s| cu::spot_json(&song, region, s)).collect();
            if args.get("dryRun").and_then(Value::as_bool).unwrap_or(false) {
                return ToolResult::ok(json!({"dryRun": true, "cue": item.name, "places": places,
                    "note": "Nothing was placed. References (tracks, scenes, sections) are checked when placing."}));
            }
            match run_command(app, role, "place_cue_items", cu::placement_args(&item, &spots, args.get("assignments"))).await {
                Err(e) => ToolResult::error(e),
                Ok(result) => {
                    let outcome = &result["outcome"];
                    if outcome["needsAssignment"].as_array().is_some_and(|n| !n.is_empty()) {
                        return ToolResult::ok(json!({
                            "placed": false, "cue": item.name,
                            "needsAssignment": outcome["needsAssignment"],
                            "next": "Nothing was placed. Create the missing track or scene, fix the name, or pass 'assignments' ({kind, name, choice: an id, or null to leave it out}).",
                        }));
                    }
                    ToolResult::ok(json!({
                        "placed": true, "cue": item.name, "places": places,
                        "midiClipsPlaced": outcome["midiClipsPlaced"], "cuesPlaced": outcome["cuesPlaced"],
                        "tracksCreated": outcome["tracksCreated"], "scenesCreated": outcome["scenesCreated"],
                    }))
                }
            }
        }
        "apply_cue_pack" => {
            let ids = match cu::region_ids(&song, args) {
                Ok(i) => i,
                Err(result) => return result,
            };
            let Some(query) = arg_str(args, "pack") else {
                return ToolResult::error("Missing 'pack': a pack name or id (see list_cue_library)");
            };
            let library = match library_value(app).await {
                Ok(l) => l,
                Err(e) => return ToolResult::error(e),
            };
            let pack = match cu::find_pack(&library, query) {
                Ok(p) => p,
                Err(result) => return result,
            };
            if args.get("dryRun").and_then(Value::as_bool).unwrap_or(false) {
                return match run_command(app, role, "preview_cue_pack", json!({"pack": pack, "regionIds": ids})).await {
                    Ok(preview) => ToolResult::ok(json!({"dryRun": true, "pack": pack["name"], "preview": preview})),
                    Err(e) => ToolResult::error(e),
                };
            }
            let mut call = json!({"pack": pack, "regionIds": ids, "targetTrackId": null});
            if let Some(a) = args.get("assignments").filter(|a| a.is_array()) {
                call["assignments"] = a.clone();
            }
            match run_command(app, role, "apply_cue_pack", call).await {
                Err(e) => ToolResult::error(e),
                Ok(result) => {
                    let pending = result["outcome"]["needsAssignment"].as_array().is_some_and(|n| !n.is_empty());
                    ToolResult::ok(json!({
                        "applied": !pending, "pack": pack["name"], "outcome": result["outcome"],
                        "songsWithoutMatch": result["songsWithoutMatch"],
                        "kept": result["kept"], "replaced": result["replaced"],
                    }))
                }
            }
        }
        _ => {
            // save_cue_pack_from_song
            let region = match cu::song_of(&song, args) {
                Ok(r) => r,
                Err(result) => return result,
            };
            let capture = json!({"regionId": region.id, "clipIds": args.get("clipIds"), "cueIds": args.get("cueIds")});
            let mut pack = match run_command(app, role, "capture_cue_pack", capture).await {
                Ok(p) => p,
                Err(e) => return ToolResult::error(e),
            };
            if args.get("preview").and_then(Value::as_bool).unwrap_or(false) {
                return ToolResult::ok(json!({"saved": false, "pack": cu::pack_summary(&pack), "rules": pack["rules"],
                    "note": "These are the rules inferred from what the song already has."}));
            }
            let Some(pack_name) = arg_str(args, "name").map(str::trim).filter(|n| !n.is_empty()) else {
                return ToolResult::error("Missing 'name' for the new pack (or use preview: true)");
            };
            pack["name"] = json!(pack_name);
            pack["id"] = json!(format!("mcp-{}", pack_name.to_lowercase().replace(' ', "-")));
            match save_pack(app, pack.clone()).await {
                Ok(_) => ToolResult::ok(json!({"saved": true, "pack": cu::pack_summary(&pack)})),
                Err(e) => ToolResult::error(e),
            }
        }
    }
}

/// Transport tools (Controller). `None` = not one of them.
async fn transport_tool(app: &AppHandle, role: Role, name: &str, args: &Value) -> Option<ToolResult> {
    use super::transport as tr;
    const NAMES: &[&str] = &[
        "get_transport", "play", "pause", "stop", "cancel_jump", "seek", "jump_to_section", "jump_to_song",
        "toggle_vamp",
    ];
    if !NAMES.contains(&name) {
        return None;
    }
    if name == "get_transport" {
        let (song, _) = match load_song(app) {
            Ok(v) => v,
            Err(e) => return Some(ToolResult::error(e)),
        };
        return Some(match run_command(app, role, "get_transport_snapshot", json!({})).await {
            Ok(snapshot) => ToolResult::ok(tr::describe(&song, &snapshot)),
            Err(e) => ToolResult::error(e),
        });
    }
    let planned = match tr::simple(name) {
        Some(plan) => Ok(plan),
        None if name == "toggle_vamp" => tr::toggle_vamp(args),
        None => {
            let (song, _) = match load_song(app) {
                Ok(v) => v,
                Err(e) => return Some(ToolResult::error(e)),
            };
            match name {
                "seek" => tr::seek(&song, args),
                "jump_to_section" => tr::jump_to_section(&song, args),
                _ => tr::jump_to_song(&song, args),
            }
        }
    };
    Some(match planned {
        Ok(plan) => run_plan(app, role, plan, None).await,
        Err(result) => result,
    })
}

/// Run the steps of a plan, in order, through `exec::run_command`, and leave
/// one undo step behind however many commands it took (D11).
pub(super) async fn run_plan(
    app: &AppHandle,
    role: Role,
    plan: Plan,
    report: Option<(Song, String)>,
) -> ToolResult {
    let depth = undo_depth(app);
    let mut applied: Vec<&str> = Vec::new();
    let mut extra = json!({});
    let loads_audio = plan.steps.iter().any(|step| matches!(step, Step::ProjectWork { .. }));
    for step in plan.steps {
        let outcome = match step {
            Step::Command { command, args } => {
                applied.push(command);
                run_command(app, role, command, args).await.map(|_| ())
            }
            Step::ProjectWork { command, args } => {
                applied.push(command);
                project_work(app, role, command, args).await
            }
            Step::ImportAndPlace { files, start_seconds } => {
                applied.push("import_audio_files_from_paths");
                match run_command(app, role, "import_audio_files_from_paths", json!({"files": files})).await {
                    Err(e) => Err(e),
                    Ok(imported) => {
                        let paths: Vec<Value> = imported["assets"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|asset| asset["filePath"].as_str())
                                    .map(|p| json!({"filePath": p, "timelineStartSeconds": start_seconds}))
                                    .collect()
                            })
                            .unwrap_or_default();
                        extra["skipped"] = imported["skipped"].clone();
                        if paths.is_empty() {
                            Err("None of the files could be imported".to_string())
                        } else {
                            applied.push("create_clips_with_auto_tracks");
                            run_command(app, role, "create_clips_with_auto_tracks", json!({"requests": paths}))
                                .await
                                .map(|_| ())
                        }
                    }
                }
            }
        };
        if let Err(error) = outcome {
            collapse_undo(app, depth);
            return ToolResult::error(format!("{error} (applied before failing: {applied:?})"));
        }
    }
    collapse_undo(app, depth);
    let mut out = json!({"ok": true, "applied": applied, "result": plan.info, "extra": extra});
    if loads_audio {
        // The session is open and editable, but its audio keeps decoding in
        // the background: say so, or "ok" reads as "everything is loaded".
        let audio = snapshot(app, role).await.map(|s| audio_state(&s)).unwrap_or(Value::Null);
        if audio["ready"] == false {
            out["next"] = json!("The session is open and can be edited now. Its audio is still being prepared: before playing, analyzing or rendering, call get_app_state until audio.ready is true.");
        }
        out["audio"] = audio;
    }
    if let Some((before, region_id)) = report {
        if let Ok((after, _)) = load_song(app) {
            if let Some(region) = after.regions.iter().find(|r| r.id == region_id) {
                out["report"] = plans::new_tracks_report(&before, &after, region);
            }
        }
    }
    ToolResult::ok(out)
}

fn undo_depth(app: &AppHandle) -> Option<usize> {
    app.state::<DesktopState>().session.lock().ok().map(|s| s.undo_depth())
}

fn collapse_undo(app: &AppHandle, depth: Option<usize>) {
    if let (Some(depth), Ok(mut session)) = (depth, app.state::<DesktopState>().session.lock()) {
        session.collapse_undo_since(depth);
    }
}

/// Start a background project command and wait for `project:load-complete`.
async fn project_work(app: &AppHandle, role: Role, command: &str, args: Value) -> Result<(), String> {
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let slot = Arc::new(std::sync::Mutex::new(Some(tx)));
    let listener = {
        let slot = slot.clone();
        app.listen("project:load-complete", move |event| {
            if let Some(tx) = slot.lock().ok().and_then(|mut s| s.take()) {
                let _ = tx.send(event.payload().to_string());
            }
        })
    };
    if let Err(error) = run_command(app, role, command, args).await {
        app.unlisten(listener);
        return Err(error);
    }
    let waited = tokio::time::timeout(std::time::Duration::from_secs(600), rx).await;
    app.unlisten(listener);
    match waited {
        Ok(Ok(payload)) => match serde_json::from_str::<Value>(&payload) {
            Ok(v) if !v["error"].is_null() => Err(v["error"].as_str().unwrap_or("the operation failed").to_string()),
            _ => Ok(()),
        },
        _ => Err("Timed out waiting for the operation to finish".to_string()),
    }
}

fn settings(app: &AppHandle) -> Option<crate::infra::settings::AppSettings> {
    app.state::<AppSettingsStore>().current().ok()
}

async fn snapshot(app: &AppHandle, role: Role) -> Option<Value> {
    run_command(app, role, "get_transport_snapshot", Value::Null)
        .await
        .ok()
}

/// How far the open session's audio is (the app's "Preparing audio" notice).
fn audio_state(snapshot: &Value) -> Value {
    let sources = &snapshot["sources"];
    json!({
        "ready": sources["sourcesReady"],
        "percent": sources["sourcesProgressPercent"].as_f64().map(|p| p.round()),
        "files": sources["sourcesTotal"],
        "filesReady": sources["sourcesReadyCount"],
        "filesFailed": sources["sourcesFailedCount"],
    })
}

async fn app_state(app: &AppHandle, runtime: &Arc<McpRuntime>, role: Role) -> ToolResult {
    let snap = snapshot(app, role).await;
    let song_dir = load_song(app).ok().and_then(|(_, dir)| dir);
    ToolResult::ok(json!({
        "app": {"name": "LibreTracks", "version": env!("CARGO_PKG_VERSION")},
        "sessionOpen": song_dir.is_some(),
        "sessionName": song_dir.as_deref().and_then(Path::file_name).and_then(|n| n.to_str()),
        "playbackState": snap.as_ref().and_then(|s| s["playbackState"].as_str()),
        "positionSeconds": snap.as_ref().and_then(|s| s["positionSeconds"].as_f64()),
        "audio": snap.as_ref().map(audio_state),
        "assistantRole": role,
        "paused": runtime.is_paused(),
    }))
}

/// The manual split by `## topic`; no topic lists them.
pub fn manual(topic: Option<&str>) -> Value {
    let mut sections: Vec<(String, String)> = Vec::new();
    for line in MANUAL.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            sections.push((title.trim().to_string(), String::new()));
        } else if let Some((_, body)) = sections.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    match topic.map(|t| fold_text(t.trim())).filter(|t| !t.is_empty()) {
        None => json!({"topics": sections.iter().map(|(t, _)| t).collect::<Vec<_>>()}),
        Some(wanted) => match sections.iter().find(|(t, _)| fold_text(t) == wanted) {
            Some((title, body)) => json!({"topic": title, "text": body.trim()}),
            None => json!({
                "error": "unknown topic",
                "topics": sections.iter().map(|(t, _)| t).collect::<Vec<_>>(),
            }),
        },
    }
}

/// Files whose name holds every word of `query`, found under the library
/// places. Bounded in depth and in entries visited so a huge disk cannot hang
/// the call.
pub fn search_places(places: &[PathBuf], query: &str, limit: usize) -> Vec<Value> {
    const EXTENSIONS: &[&str] = &[
        "wav", "mp3", "flac", "ogg", "aiff", "aif", "m4a", "ltpkg", "mp4", "mov", "mkv", "webm",
    ];
    let words: Vec<String> = fold_text(query)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let mut out = Vec::new();
    let mut budget = 20_000usize;
    let mut stack: Vec<(PathBuf, usize)> = places.iter().cloned().map(|p| (p, 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 || out.len() >= limit {
                return out;
            }
            budget -= 1;
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if depth < 6 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            let folded = fold_text(&name);
            if EXTENSIONS.contains(&ext.as_str()) && words.iter().all(|w| folded.contains(w.as_str())) {
                out.push(json!({"name": name, "path": path.to_string_lossy(), "type": ext}));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn manual_lists_topics_and_returns_one() {
        let all = manual(None);
        let topics: Vec<&str> = all["topics"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(topics.contains(&"naming") && topics.contains(&"sections"));
        let one = manual(Some("  Naming "));
        assert!(one["text"].as_str().unwrap().contains("Chorus 2"));
        assert_eq!(manual(Some("nope"))["error"], "unknown topic");
    }

    // Built from the real type, so renaming a field there fails here.
    #[test]
    fn the_audio_state_says_what_is_still_loading() {
        let sources = crate::models::SourceReadinessSummary {
            sources_total: 39,
            sources_ready_count: 10,
            sources_loading_count: 29,
            sources_progress_percent: 25.6,
            ..Default::default()
        };
        let audio = audio_state(&json!({"sources": sources}));
        assert_eq!(
            audio,
            json!({"ready": false, "percent": 26.0, "files": 39, "filesReady": 10, "filesFailed": 0})
        );
    }

    #[test]
    fn library_search_matches_words_and_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("Way Maker").join("stems")).unwrap();
        fs::write(dir.path().join("Way Maker").join("stems").join("Bajo.wav"), b"x").unwrap();
        fs::write(dir.path().join("Way Maker").join("notes.txt"), b"x").unwrap();
        fs::write(dir.path().join("Otra.mp3"), b"x").unwrap();
        let found = search_places(&[dir.path().to_path_buf()], "bajo", 10);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["name"], "Bajo.wav");
        // Only importable kinds, never the text file.
        assert!(search_places(&[dir.path().to_path_buf()], "notes", 10).is_empty());
        assert_eq!(search_places(&[dir.path().to_path_buf()], "", 1).len(), 1);
        assert!(search_places(&[dir.path().join("missing")], "bajo", 5).is_empty());
    }
}
