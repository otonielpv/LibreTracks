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
use tauri::{AppHandle, Manager};

use super::exec::run_command;
use super::resolve::{resolve_song, ResolveError};
use super::summary;
use crate::infra::settings::AppSettingsStore;
use crate::state::DesktopState;

const MANUAL: &str = include_str!("manual.md");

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
        other => ToolResult::error(format!("Tool '{other}' is not implemented yet")),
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

async fn app_state(app: &AppHandle, runtime: &Arc<McpRuntime>, role: Role) -> ToolResult {
    let snap = snapshot(app, role).await;
    let song_dir = load_song(app).ok().and_then(|(_, dir)| dir);
    ToolResult::ok(json!({
        "app": {"name": "LibreTracks", "version": env!("CARGO_PKG_VERSION")},
        "sessionOpen": song_dir.is_some(),
        "sessionName": song_dir.as_deref().and_then(Path::file_name).and_then(|n| n.to_str()),
        "playbackState": snap.as_ref().and_then(|s| s["playbackState"].as_str()),
        "positionSeconds": snap.as_ref().and_then(|s| s["positionSeconds"].as_f64()),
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
