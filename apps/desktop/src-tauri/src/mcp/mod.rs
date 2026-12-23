//! MCP server inside the app (plan mcp-server, step 02). Off until the user
//! turns it on; loopback only; token in its own file; every command goes
//! through `exec::run_command`.

pub mod bridge;
pub mod charts;
pub mod cloud;
pub mod cues;
pub mod lyrics_timing;
pub mod exec;
pub mod exports;
pub mod musical;
pub mod plans;
pub mod resolve;
pub mod structure;
pub mod tracks;
pub mod summary;
pub mod tools;
pub mod transport;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use libretracks_audio::PlaybackState;
use libretracks_mcp::{
    builtin_tools, router, GuardedHandler, spawn, ActivityEntry, HttpGuard, McpRuntime, McpServer, PathGuard, Role,
    RunningServer, ServerConfig, ToolRegistry, TokenStore, TOOL_SETS,
};
use serde::Serialize;
use tauri::{App, AppHandle, Emitter, Manager};

use crate::infra::settings::{AppSettings, AppSettingsStore};
use crate::state::DesktopState;

const DEFAULT_MCP_PORT: u16 = 3040;

/// Ports tried in order, like the remote: the usual one, neighbours, then
/// whatever the system gives (0).
fn port_candidates() -> impl Iterator<Item = u16> {
    (DEFAULT_MCP_PORT..DEFAULT_MCP_PORT + 10).chain(std::iter::once(0))
}

pub struct McpService {
    pub runtime: Arc<McpRuntime>,
    pub server: Arc<McpServer>,
    running: Mutex<Option<RunningServer>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    pub enabled: bool,
    pub running: bool,
    pub port: Option<u16>,
    pub role: String,
    pub paused: bool,
    pub allow_edit_while_playing: bool,
    /// Every tool set, and the ones the user turned off.
    pub tool_sets: Vec<String>,
    pub disabled_sets: Vec<String>,
    /// Folders the assistant may read, besides the library, the session and
    /// the default session folders.
    pub extra_roots: Vec<String>,
    pub url: Option<String>,
}

/// The sets the assistant sees: all but the ones turned off.
pub fn enabled_sets(disabled: &[String]) -> HashSet<String> {
    TOOL_SETS
        .iter()
        .filter(|set| !disabled.iter().any(|d| d == *set))
        .map(|set| set.to_string())
        .collect()
}

pub fn parse_role(value: &str) -> Role {
    match value {
        "viewer" => Role::Viewer,
        "controller" => Role::Controller,
        _ => Role::Editor,
    }
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Viewer => "viewer",
        Role::Controller => "controller",
        Role::Editor => "editor",
    }
}

/// Where the assistant may touch files: library places, the open session's
/// folder and the extra folders the user added.
fn allowed_roots(app: &AppHandle) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(settings) = app.state::<AppSettingsStore>().current() {
        roots.extend(settings.library_places.iter().map(PathBuf::from));
        roots.extend(settings.mcp_extra_roots.iter().map(PathBuf::from));
    }
    // Where new sessions and templates live by default.
    roots.push(crate::state::create_song_default_directory(app));
    roots.push(crate::state::templates_default_directory(app));
    if let Ok(session) = app.state::<DesktopState>().session.lock() {
        if let Some(dir) = session.song_dir.clone() {
            roots.push(dir);
        }
    }
    roots
}

fn transport_is_playing(app: &AppHandle) -> bool {
    app.state::<DesktopState>()
        .session
        .lock()
        .map(|session| session.engine.playback_state() == PlaybackState::Playing)
        .unwrap_or(false)
}

fn token_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .or_else(|_| app.path().app_data_dir())
        .map_err(|error| error.to_string())?;
    Ok(dir.join("mcp-token"))
}

/// Create the service (server stopped) and start it if the setting says so.
pub fn initialize(app: &App) -> Result<(), String> {
    let handle = app.handle().clone();
    let token = Arc::new(
        TokenStore::load_or_create(token_path(&handle)?).map_err(|error| error.to_string())?,
    );
    let roots_app = handle.clone();
    let playing_app = handle.clone();
    let runtime = McpRuntime::new(
        token,
        PathGuard::new(move || allowed_roots(&roots_app)),
        move || transport_is_playing(&playing_app),
    );
    let events_app = handle.clone();
    runtime.activity.set_observer(move |entry| {
        let _ = events_app.emit("mcp:activity", entry);
    });
    let handler = Arc::new(GuardedHandler::new(
        Arc::new(tools::McpTools {
            app: handle.clone(),
            runtime: runtime.clone(),
        }),
        runtime.clone(),
    ));
    let mut registry = ToolRegistry::new();
    registry
        .add(builtin_tools().map_err(|e| e.to_string())?, handler)
        .map_err(|e| e.to_string())?;
    let server = McpServer::new(registry, ServerConfig::default(), Role::Editor);
    app.manage(bridge::UiBridge::default());
    app.manage(McpService {
        runtime,
        server,
        running: Mutex::new(None),
    });
    apply_settings(&handle);
    Ok(())
}

/// The assistant never runs on mobile, nor as a network guest, nor as the
/// redundancy backup (it would edit a session it does not own).
fn may_run(app: &AppHandle) -> bool {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return false;
    }
    if let Some(link) = app.try_state::<crate::link::LinkState>() {
        if link.guest.lock().map(|g| g.is_some()).unwrap_or(false) {
            return false;
        }
    }
    crate::redundancy::role::get_redundancy_role(app.clone())
        != crate::redundancy::role::RedundancyRole::Backup
}

/// The stdio bridge finds the app through this file (next to the token):
/// present only while the server runs.
fn write_port_file(app: &AppHandle, port: Option<u16>) {
    let Ok(token) = token_path(app) else { return };
    let path = token.with_file_name("mcp-port");
    match port {
        Some(port) => {
            let _ = std::fs::write(&path, port.to_string());
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Tauri commands run on the async runtime, where `block_on` panics ("Cannot
/// start a runtime from within a runtime"). A scratch thread has no runtime
/// context, so it can drive the future and hand the result back.
pub(crate) fn block_off_runtime<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| tauri::async_runtime::block_on(future))
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Bring the running server in line with the settings.
pub fn apply_settings(app: &AppHandle) {
    let Some(service) = app.try_state::<McpService>() else {
        return;
    };
    let settings: AppSettings = app
        .state::<AppSettingsStore>()
        .current()
        .unwrap_or_default();
    service.server.set_role(parse_role(&settings.mcp_role));
    service
        .server
        .set_enabled_sets(Some(enabled_sets(&settings.mcp_disabled_sets)));
    service
        .runtime
        .set_allow_edit_while_playing(settings.mcp_allow_edit_while_playing);

    let want = settings.mcp_enabled && may_run(app);
    // A panic elsewhere must not leave the assistant unusable until restart.
    let mut running = service.running.lock().unwrap_or_else(|e| e.into_inner());
    match (want, running.is_some()) {
        (true, false) => {
            let token = service.runtime.token.clone();
            let guard = HttpGuard::new(move || token.get());
            let routes = router(service.server.clone(), guard);
            match block_off_runtime(spawn(routes, port_candidates())) {
                Ok(server) => {
                    write_port_file(app, Some(server.port()));
                    *running = Some(server);
                }
                Err(error) => crate::infra::error_log::write_error(&format!(
                    "mcp: could not start the server: {error}"
                )),
            }
        }
        (false, true) => {
            if let Some(server) = running.take() {
                write_port_file(app, None);
                block_off_runtime(server.stop());
            }
        }
        _ => {}
    }
}

fn status(app: &AppHandle) -> Result<McpStatus, String> {
    let service = app
        .try_state::<McpService>()
        .ok_or_else(|| "assistant server unavailable".to_string())?;
    let settings = app
        .state::<AppSettingsStore>()
        .current()
        .map_err(|error| error.to_string())?;
    let port = service
        .running
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|server| server.port());
    Ok(McpStatus {
        enabled: settings.mcp_enabled,
        running: port.is_some(),
        port,
        role: role_name(parse_role(&settings.mcp_role)).to_string(),
        paused: service.runtime.is_paused(),
        allow_edit_while_playing: settings.mcp_allow_edit_while_playing,
        tool_sets: TOOL_SETS.iter().map(|s| s.to_string()).collect(),
        disabled_sets: settings.mcp_disabled_sets.clone(),
        extra_roots: settings.mcp_extra_roots.clone(),
        url: port.map(|port| format!("http://127.0.0.1:{port}/mcp")),
    })
}

fn update_settings(
    app: &AppHandle,
    change: impl FnOnce(&mut AppSettings),
) -> Result<(), String> {
    let store = app.state::<AppSettingsStore>();
    let mut settings = store.current().map_err(|error| error.to_string())?;
    change(&mut settings);
    crate::infra::settings::save_app_settings(app, &settings).map_err(|error| error.to_string())?;
    store.set(settings).map_err(|error| error.to_string())?;
    apply_settings(app);
    Ok(())
}

#[tauri::command]
pub fn mcp_status(app: AppHandle) -> Result<McpStatus, String> {
    status(&app)
}

#[tauri::command(async)]
pub fn mcp_set_enabled(app: AppHandle, enabled: bool) -> Result<McpStatus, String> {
    update_settings(&app, |s| s.mcp_enabled = enabled)?;
    status(&app)
}

#[tauri::command(async)]
pub fn mcp_set_role(app: AppHandle, role: String) -> Result<McpStatus, String> {
    let role = role_name(parse_role(&role)).to_string();
    update_settings(&app, |s| s.mcp_role = role)?;
    status(&app)
}

#[tauri::command(async)]
pub fn mcp_set_allow_edit_playing(app: AppHandle, allow: bool) -> Result<McpStatus, String> {
    update_settings(&app, |s| s.mcp_allow_edit_while_playing = allow)?;
    status(&app)
}

#[tauri::command(async)]
pub fn mcp_set_tool_sets(app: AppHandle, disabled: Vec<String>) -> Result<McpStatus, String> {
    if let Some(unknown) = disabled.iter().find(|d| !TOOL_SETS.contains(&d.as_str())) {
        return Err(format!("unknown tool set '{unknown}'"));
    }
    let mut disabled = disabled;
    disabled.sort();
    disabled.dedup();
    update_settings(&app, |s| s.mcp_disabled_sets = disabled)?;
    status(&app)
}

/// Returns the new token once, so the UI can show it for copying. It is
/// never part of `status` nor of the settings.
#[tauri::command(async)]
pub fn mcp_regenerate_token(app: AppHandle) -> Result<String, String> {
    let service = app
        .try_state::<McpService>()
        .ok_or_else(|| "assistant server unavailable".to_string())?;
    service
        .runtime
        .token
        .regenerate()
        .map_err(|error| error.to_string())
}

/// The current token, for the user's own window to copy. Never part of the
/// status or the settings; local, so a network guest cannot ask for it.
#[tauri::command]
pub fn mcp_token(app: AppHandle) -> Result<String, String> {
    let service = app
        .try_state::<McpService>()
        .ok_or_else(|| "assistant server unavailable".to_string())?;
    Ok(service.runtime.token.get())
}

const MAX_EXTRA_ROOTS: usize = 20;

/// Folders as the user typed them: each must be an existing directory,
/// stored in its canonical form, without repeats.
pub fn clean_roots(roots: Vec<String>) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for root in roots {
        let root = root.trim();
        if root.is_empty() {
            continue;
        }
        let path = std::fs::canonicalize(root).map_err(|_| format!("'{root}' is not a folder"))?;
        if !path.is_dir() {
            return Err(format!("'{root}' is not a folder"));
        }
        let text = path.to_string_lossy().to_string();
        if !out.contains(&text) {
            out.push(text);
        }
    }
    if out.len() > MAX_EXTRA_ROOTS {
        return Err(format!("At most {MAX_EXTRA_ROOTS} folders"));
    }
    Ok(out)
}

#[tauri::command(async)]
pub fn mcp_set_extra_roots(app: AppHandle, roots: Vec<String>) -> Result<McpStatus, String> {
    let roots = clean_roots(roots)?;
    update_settings(&app, |s| s.mcp_extra_roots = roots)?;
    status(&app)
}

#[tauri::command]
pub fn mcp_clear_activity(app: AppHandle) {
    if let Some(service) = app.try_state::<McpService>() {
        service.runtime.activity.clear();
    }
}

#[tauri::command]
pub fn mcp_pause(app: AppHandle, paused: bool) -> Result<McpStatus, String> {
    let service = app
        .try_state::<McpService>()
        .ok_or_else(|| "assistant server unavailable".to_string())?;
    service.runtime.set_paused(paused);
    status(&app)
}

#[tauri::command]
pub fn mcp_activity_log(app: AppHandle, limit: Option<usize>) -> Vec<ActivityEntry> {
    app.try_state::<McpService>()
        .map(|service| service.runtime.activity.recent(limit.unwrap_or(100).min(500)))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_not_part_of_the_settings_nor_the_status() {
        let settings = serde_json::to_string(&AppSettings::default()).unwrap().to_lowercase();
        assert!(!settings.contains("token"));
        assert!(settings.contains("mcpenabled"));
        let status = McpStatus {
            enabled: true,
            running: true,
            port: Some(3040),
            role: "editor".into(),
            paused: false,
            allow_edit_while_playing: false,
            tool_sets: vec![],
            disabled_sets: vec![],
            extra_roots: vec![],
            url: Some("http://127.0.0.1:3040/mcp".into()),
        };
        assert!(!serde_json::to_string(&status).unwrap().to_lowercase().contains("token"));
    }

    #[test]
    fn extra_folders_must_exist_and_are_stored_once() {
        let base = std::env::temp_dir().join(format!("lt-roots-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let dir = base.to_string_lossy().to_string();
        let cleaned = clean_roots(vec![dir.clone(), format!("{dir}/"), " ".into()]).unwrap();
        assert_eq!(cleaned.len(), 1);
        assert!(clean_roots(vec![file.to_string_lossy().to_string()]).is_err());
        assert!(clean_roots(vec![format!("{dir}/nope")]).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_assistant_is_off_by_default_and_old_settings_still_load() {
        let defaults = AppSettings::default();
        assert!(!defaults.mcp_enabled);
        assert!(!defaults.mcp_allow_edit_while_playing);
        assert_eq!(defaults.mcp_role, "editor");
        // Transport can start the music of a live set: off until asked for.
        assert_eq!(defaults.mcp_disabled_sets, vec!["transport"]);
        let seen = enabled_sets(&defaults.mcp_disabled_sets);
        assert!(!seen.contains("transport") && seen.contains("read") && seen.contains("cues"));
        assert!(enabled_sets(&[]).contains("transport"));
        let old: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!old.mcp_enabled);
        assert_eq!(old.mcp_disabled_sets, vec!["transport"]);
    }

    // Plan mcp-server step 09, C1 and C4: transport tools need Controller and
    // their set switched on, and the set is off out of the box.
    #[test]
    fn transport_tools_need_controller_and_their_set_on() {
        let tools = builtin_tools().expect("catalogue");
        let seen = |role: Role, disabled: &[String]| -> Vec<String> {
            let sets = enabled_sets(disabled);
            tools
                .iter()
                .filter(|t| t.role <= role && sets.contains(&t.set))
                .map(|t| t.name.clone())
                .collect()
        };
        let moving = ["play", "pause", "stop", "seek", "jump_to_section", "jump_to_song", "cancel_jump", "toggle_vamp"];
        let default_off = seen(Role::Editor, &AppSettings::default().mcp_disabled_sets);
        assert!(moving.iter().all(|n| !default_off.contains(&n.to_string())), "{default_off:?}");
        let viewer = seen(Role::Viewer, &[]);
        assert!(moving.iter().all(|n| !viewer.contains(&n.to_string())));
        assert!(viewer.contains(&"get_transport".to_string()));
        let controller = seen(Role::Controller, &[]);
        assert!(moving.iter().all(|n| controller.contains(&n.to_string())));
        // None of them is an editing tool.
        assert!(tools.iter().filter(|t| t.set == "transport").all(|t| t.role <= Role::Controller));
    }

    /// Every tool names the commands it runs; each one must exist in the
    /// guest table and be allowed for the tool's own role, so a tool can never
    /// promise more than the role it is listed under.
    #[test]
    fn every_tool_points_at_commands_its_role_may_run() {
        let tools = builtin_tools().expect("catalogue");
        assert!(!tools.is_empty());
        for tool in &tools {
            for command in &tool.commands {
                exec::authorize(tool.role, command)
                    .unwrap_or_else(|e| panic!("tool {}: {e}", tool.name));
            }
            if tool.role == Role::Viewer {
                assert!(
                    tool.annotations.read_only_hint,
                    "{} is a viewer tool but not read-only",
                    tool.name
                );
            }
            if !tool.annotations.read_only_hint {
                assert!(tool.role >= Role::Controller, "{} mutates as viewer", tool.name);
            }
        }
    }

    #[test]
    fn roles_parse_and_unknown_falls_to_the_documented_default() {
        assert_eq!(parse_role("viewer"), Role::Viewer);
        assert_eq!(parse_role("controller"), Role::Controller);
        assert_eq!(parse_role("editor"), Role::Editor);
        assert_eq!(parse_role("nonsense"), Role::Editor);
    }
}

#[cfg(test)]
mod runtime_tests {
    use super::block_off_runtime;

    // Regression: switching the assistant on from a command (already inside a
    // runtime) panicked with "Cannot start a runtime from within a runtime".
    #[test]
    fn blocking_works_from_inside_a_runtime() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let value = rt.block_on(async { block_off_runtime(async { 7 }) });
        assert_eq!(value, 7);
    }
}
