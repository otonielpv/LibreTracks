pub mod layouts;

use std::path::PathBuf;

use libretracks_audio::{JumpTrigger, TransitionType};
use libretracks_remote::{
    spawn_remote_server, RemoteCommand, RemoteServerHandle, RemoteServerInfo,
};
use tauri::{App, AppHandle, Emitter, Manager};

use crate::{
    commands::events::emit_transport_lifecycle_event,
    commands::transport::{parse_jump_trigger, parse_transition_type, parse_vamp_mode},
    infra::settings::{save_app_settings, AppSettings, AppSettingsStore},
    session_feed::SessionFeed,
    state::DesktopState,
};

const DEFAULT_REMOTE_PORT: u16 = 3030;

struct RunningRemote {
    handle: RemoteServerHandle,
    tasks: Vec<tauri::async_runtime::JoinHandle<()>>,
}

/// Managed from startup; the server inside comes and goes with the
/// `remote_enabled` setting.
pub struct RemoteServiceState {
    running: std::sync::Mutex<Option<RunningRemote>>,
    /// Port the server had when iOS suspended it in the background, so it
    /// comes back on the same address (the QR a browser already has).
    resume_port: std::sync::Mutex<Option<u16>>,
}

impl RemoteServiceState {
    /// The live server's handle, or `None` while the remote is off.
    pub fn handle(&self) -> Option<RemoteServerHandle> {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|running| running.handle.clone())
    }
}

/// Ports tried in order: the usual one, a few neighbours, then any free port
/// the system hands out (0). The remote shows its own URL and QR, so a phone
/// still finds it on another port.
fn remote_port_candidates() -> impl Iterator<Item = u16> {
    (DEFAULT_REMOTE_PORT..DEFAULT_REMOTE_PORT + 10).chain(std::iter::once(0))
}

/// A bind error worth retrying on another port: taken (10048 on Windows) or
/// forbidden, which is what Windows answers for a port inside a range Hyper-V
/// or WSL reserved (10013).
fn port_unavailable(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
    )
}

pub fn initialize_remote(app: &App) -> Result<(), String> {
    app.manage(RemoteServiceState {
        running: std::sync::Mutex::new(None),
        resume_port: std::sync::Mutex::new(None),
    });
    app.manage(layouts::RemoteLayoutsState::load(app.handle()));
    // The panel's switch is for the current run; at launch only the explicit
    // "start with the app" choice decides.
    let store = app.state::<AppSettingsStore>();
    if let Ok(mut settings) = store.current() {
        if settings.remote_enabled != settings.remote_start_on_launch {
            settings.remote_enabled = settings.remote_start_on_launch;
            let _ = store.set(settings);
        }
    }
    // A remote that fails to start must not stop the app from opening.
    apply_settings(app.handle());
    Ok(())
}

/// Brings the server in line with `remote_enabled`.
pub fn apply_settings(app: &AppHandle) {
    let Some(service) = app.try_state::<RemoteServiceState>() else {
        return;
    };
    let want = app
        .state::<AppSettingsStore>()
        .current()
        .map(|settings| settings.remote_enabled)
        .unwrap_or(true);
    let mut running = service.running.lock().unwrap_or_else(|e| e.into_inner());
    match (want, running.is_some()) {
        (true, false) => {
            let preferred = service
                .resume_port
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            match crate::mcp::block_off_runtime(start_remote(app, preferred)) {
                Ok(started) => {
                    crate::link::keep_awake("remote", true);
                    *running = Some(started);
                }
                Err(error) => crate::infra::error_log::write_error(&format!("remote: {error}")),
            }
        }
        (false, true) => {
            if let Some(stopped) = running.take() {
                stop_remote(app, stopped);
            }
        }
        _ => {}
    }
}

/// iOS freezes an app's sockets in the background and the listener does not
/// survive it. Like the network-session host (`link::lifecycle`), close in
/// order when the app is hidden and reopen on the same port when it is back.
/// Android keeps its foreground service alive and desktop is never suspended.
pub fn visibility_changed(app: &AppHandle, hidden: bool) {
    if !cfg!(target_os = "ios") {
        return;
    }
    let Some(service) = app.try_state::<RemoteServiceState>() else {
        return;
    };
    if hidden {
        let mut running = service.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(stopped) = running.take() {
            *service.resume_port.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(stopped.handle.port());
            stop_remote(app, stopped);
        }
    } else {
        // Starts it again only when the setting is still on and a port is
        // waiting: a remote the user left off stays off.
        let waiting = service
            .resume_port
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();
        if waiting {
            apply_settings(app);
        }
    }
}

fn stop_remote(app: &AppHandle, stopped: RunningRemote) {
    crate::link::keep_awake("remote", false);
    crate::link::discovery::stop_web_host();
    stopped.handle.shutdown();
    for task in stopped.tasks {
        task.abort();
    }
    // The engine keeps publishing meters to whatever handle it holds.
    app.state::<DesktopState>().audio.detach_remote_handle();
}

async fn start_remote(app: &AppHandle, preferred: Option<u16>) -> Result<RunningRemote, String> {
    let static_dir = resolve_remote_static_dir(app);
    // A busy 3030 used to abort the whole setup: the app panicked on launch and
    // could not be opened at all. A field log showed seven launches in a row
    // dying like that while a previous LibreTracks, stuck closing, still held
    // the port. Falling back keeps the app usable; only the remote moves.
    let mut last_error = None;
    let mut runtime = None;
    for port in preferred.into_iter().chain(remote_port_candidates()) {
        match spawn_remote_server(port, static_dir.clone()).await {
            Ok(started) => {
                runtime = Some(started);
                break;
            }
            Err(error) if port_unavailable(&error) => {
                last_error = Some(error);
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    let Some(runtime) = runtime else {
        return Err(last_error
            .map(|error| error.to_string())
            .unwrap_or_else(|| "no port available for the remote".into()));
    };
    let bound_port = runtime.handle.port();
    if bound_port != DEFAULT_REMOTE_PORT {
        crate::infra::error_log::write_error(&format!(
            "remote: port {DEFAULT_REMOTE_PORT} unavailable ({}); serving on {bound_port}",
            last_error.map(|error| error.to_string()).unwrap_or_default()
        ));
    }
    let handle = runtime.handle.clone();
    let label = web_host_label(&handle.info().hostname, &device_id(app));
    if crate::link::discovery::announce_web_host(&label, bound_port) {
        handle.set_hostname(&label);
    }

    let desktop_state = app.state::<DesktopState>();
    desktop_state.audio.attach_remote_handle(handle.clone());
    // Straight to this handle: the service lock is held while it starts.
    crate::commands::languages::publish_to_remote(app, &handle);
    layouts::publish_to_remote(app, &handle);

    let tasks = vec![
        tauri::async_runtime::spawn(run_remote_command_bridge(
            app.clone(),
            runtime.command_rx,
            handle.clone(),
        )),
        tauri::async_runtime::spawn(run_remote_sync_forwarder(app.clone(), handle.clone())),
    ];

    Ok(RunningRemote { handle, tasks })
}

fn device_id(app: &AppHandle) -> String {
    app.try_state::<crate::link::LinkState>()
        .and_then(|link| link.config.lock().ok().map(|config| config.device_id.clone()))
        .unwrap_or_default()
}

/// The name this computer answers to as `<label>.local`. It carries the
/// computer's name, or else (macOS and Linux do not give it to a windowed
/// app) a piece of the device id, because two LibreTracks can share a network.
fn web_host_label(hostname: &str, device_id: &str) -> String {
    let clean = |text: &str, max: usize| -> String {
        let kept: String = text
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(max)
            .collect();
        kept.trim_matches('-').to_string()
    };
    // `mac-de-ana.local` → `mac-de-ana`.
    let host = clean(hostname.split('.').next().unwrap_or_default(), 40);
    let suffix = match host.as_str() {
        "" | "localhost" | "libretracks" => clean(device_id, 4),
        _ => host,
    };
    if suffix.is_empty() {
        "libretracks".into()
    } else {
        format!("libretracks-{suffix}")
    }
}

/// The live server's handle, or `None` while the remote is off.
pub fn remote_handle(app: &AppHandle) -> Option<RemoteServerHandle> {
    app.try_state::<RemoteServiceState>()?.handle()
}

/// `None` while the remote is off.
pub fn remote_server_info(app: &AppHandle) -> Option<RemoteServerInfo> {
    app.try_state::<RemoteServiceState>()?
        .handle()
        .map(|handle| handle.info())
}

pub fn set_remote_enabled(app: &AppHandle, enabled: bool) -> Result<Option<RemoteServerInfo>, String> {
    let store = app.state::<AppSettingsStore>();
    let mut settings = store.current().map_err(|error| error.to_string())?;
    settings.remote_enabled = enabled;
    save_app_settings(app, &settings).map_err(|error| error.to_string())?;
    store.set(settings).map_err(|error| error.to_string())?;
    apply_settings(app);
    Ok(remote_server_info(app))
}

pub fn remote_start_on_launch(app: &AppHandle) -> bool {
    app.state::<AppSettingsStore>()
        .current()
        .map(|settings| settings.remote_start_on_launch)
        .unwrap_or(false)
}

pub fn set_remote_start_on_launch(app: &AppHandle, enabled: bool) -> Result<bool, String> {
    let store = app.state::<AppSettingsStore>();
    let mut settings = store.current().map_err(|error| error.to_string())?;
    settings.remote_start_on_launch = enabled;
    save_app_settings(app, &settings).map_err(|error| error.to_string())?;
    store.set(settings).map_err(|error| error.to_string())?;
    Ok(enabled)
}

// Generated by build.rs: the remote's web app, embedded on mobile only.
#[cfg(any(target_os = "android", target_os = "ios"))]
mod embedded {
    include!(concat!(env!("OUT_DIR"), "/remote_dist.rs"));
}

/// Writes the embedded web app to the app cache and returns that folder.
/// Rewritten on every start: it is 1.5 MB and a stale copy after an update
/// would serve the old remote.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn extract_embedded_remote(app: &AppHandle) -> Option<PathBuf> {
    if embedded::REMOTE_DIST.is_empty() {
        return None;
    }
    let root = app.path().app_cache_dir().ok()?.join("remote-dist");
    let _ = std::fs::remove_dir_all(&root);
    for (name, bytes) in embedded::REMOTE_DIST {
        let target = root.join(name);
        std::fs::create_dir_all(target.parent()?).ok()?;
        std::fs::write(&target, bytes).ok()?;
    }
    root.join("index.html").exists().then_some(root)
}

fn resolve_remote_static_dir(app: &AppHandle) -> Option<PathBuf> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        return extract_embedded_remote(app);
    }

    #[cfg(all(not(debug_assertions), not(any(target_os = "android", target_os = "ios"))))]
    {
        if let Ok(resource_dir) = app.path().resource_dir() {
            let remote_dist = resource_dir.join("remote-dist");
            if remote_dist.exists() {
                return Some(remote_dist);
            }
        }
    }

    #[cfg(all(debug_assertions, not(any(target_os = "android", target_os = "ios"))))]
    {
        let _ = app; // unused in dev
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let candidate_roots = [
            std::env::current_dir().ok(),
            Some(manifest_dir.clone()),
            manifest_dir.parent().map(PathBuf::from),
            manifest_dir
                .parent()
                .and_then(|path| path.parent())
                .map(PathBuf::from),
            manifest_dir
                .parent()
                .and_then(|path| path.parent())
                .and_then(|path| path.parent())
                .map(PathBuf::from),
        ];

        for candidate_root in candidate_roots.into_iter().flatten() {
            let direct_dist = candidate_root.join("apps").join("remote").join("dist");
            if direct_dist.join("index.html").exists() {
                return Some(direct_dist);
            }

            let sibling_dist = candidate_root.join("remote").join("dist");
            if sibling_dist.join("index.html").exists() {
                return Some(sibling_dist);
            }
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        None
    }
}

/// Forwards the shared session feed to the remote's clients. The reading
/// itself (session lock, 90 ms, change detection) lives in `session_feed`, so
/// the remote and the network sessions never poll the session twice.
async fn run_remote_sync_forwarder(app: AppHandle, handle: RemoteServerHandle) {
    let mut feed = app.state::<SessionFeed>().subscribe();
    let (mut settings_seq, mut snapshot_seq, mut song_seq) = (0, 0, 0);

    loop {
        let frame = feed.borrow_and_update().clone();
        if frame.settings_seq != settings_seq {
            settings_seq = frame.settings_seq;
            if let Some(settings) = &frame.settings {
                handle.publish_settings(settings.as_ref());
            }
        }
        if frame.snapshot_seq != snapshot_seq {
            snapshot_seq = frame.snapshot_seq;
            if let Some(snapshot) = &frame.snapshot {
                handle.publish_transport_snapshot(snapshot.as_ref());
            }
        }
        if frame.song_seq != song_seq {
            song_seq = frame.song_seq;
            if let Some(song_view) = &frame.song {
                handle.publish_song_view(song_view.as_ref());
            }
        }

        if feed.changed().await.is_err() {
            return;
        }
    }
}

async fn run_remote_command_bridge(
    app: AppHandle,
    mut command_rx: tokio::sync::mpsc::Receiver<RemoteCommand>,
    handle: RemoteServerHandle,
) {
    while let Some(command) = command_rx.recv().await {
        if matches!(&command, RemoteCommand::RequestPadsCatalog) {
            // Fetching the online manifest can take several seconds when the
            // machine is offline. Keep it outside the serialized command
            // bridge so transport commands remain immediate.
            let catalog_app = app.clone();
            let catalog_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(catalog) = crate::commands::pads::get_pads_catalog(catalog_app).await {
                    catalog_handle.publish_pads_catalog(&catalog);
                }
            });
            continue;
        }

        // The layout library has its own file: no session involved either.
        if let RemoteCommand::SaveLayout { id, name, layout } = command {
            // The remote notices by itself: the library never brings its
            // layout back, and it says so.
            if let Err(error) = layouts::save(&app, &id, &name, layout) {
                crate::infra::error_log::write_error(&format!("remote layout not saved: {error}"));
            }
            continue;
        }

        // Video live control (paso 13): no session involved.
        if let RemoteCommand::VideoLiveAction { action } = &command {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if let Ok(action) = action.parse() {
                let _ = crate::video::live::run(&app, action);
            }
            #[cfg(any(target_os = "android", target_os = "ios"))]
            let _ = action;
            continue;
        }

        let state = app.state::<DesktopState>();
        let mut session = match state.session.lock() {
            Ok(session) => session,
            Err(_) => continue,
        };

        let _origin = session.intent_origin_scope(crate::state::IntentOrigin::Remote);
        let snapshot_result = match &command {
            RemoteCommand::Play => session.play(&state.audio),
            RemoteCommand::Pause => session.pause(&state.audio),
            RemoteCommand::Stop => session.stop(&state.audio),
            RemoteCommand::FadeOutStop => {
                let seconds = app
                    .state::<AppSettingsStore>()
                    .current()
                    .map(|settings| settings.fade_out_stop_seconds)
                    .unwrap_or(crate::infra::settings::DEFAULT_FADE_OUT_STOP_SECONDS);
                session.toggle_fade(seconds, &state.audio)
            }
            RemoteCommand::Seek { position_seconds } => {
                session.seek(*position_seconds, &state.audio)
            }
            RemoteCommand::ScheduleMarkerJump {
                target_marker_id,
                trigger,
                bars,
                ..
            } => session.schedule_marker_jump(
                target_marker_id,
                parse_jump_trigger(trigger, *bars).unwrap_or(JumpTrigger::Immediate),
                TransitionType::Instant,
                &state.audio,
            ),
            RemoteCommand::ScheduleRegionJump {
                target_region_id,
                trigger,
                bars,
                transition,
                duration_seconds,
            } => session.schedule_region_jump(
                target_region_id,
                parse_jump_trigger(trigger, *bars).unwrap_or(JumpTrigger::Immediate),
                parse_transition_type(transition.as_deref(), *duration_seconds)
                    .unwrap_or(TransitionType::Instant),
                &state.audio,
            ),
            RemoteCommand::ToggleVamp { mode, bars } => session.toggle_vamp(
                parse_vamp_mode(mode, *bars).unwrap_or(libretracks_audio::VampMode::Section),
                &state.audio,
            ),
            RemoteCommand::CancelMarkerJump => session.cancel_marker_jump(&state.audio),
            RemoteCommand::UpdateTrackMixLive {
                track_id,
                volume,
                pan,
                muted,
                solo,
            } => {
                // Category A bridge: send directly to C++, no model mutation, no undo.
                if state
                    .audio
                    .update_live_track_mix(track_id, *volume, *pan, *muted, *solo, None)
                    .is_err()
                {
                    continue;
                }
                session.snapshot_with_sync(&state.audio)
            }
            RemoteCommand::UpdateTrackEqLive { track_id, eq } => {
                // Como el fader en vivo: directo al motor, sin modelo.
                if state.audio.update_live_track_eq(track_id, eq.as_ref()).is_err() {
                    continue;
                }
                session.snapshot_with_sync(&state.audio)
            }
            RemoteCommand::SetTrackEqAnalyzer { track_id } => {
                let _ = state.audio.set_track_analyzer(track_id.as_deref());
                continue;
            }
            RemoteCommand::CommitTrackEq { track_id, eq } => {
                session.commit_track_eq_model_and_command(track_id, eq.clone(), &state.audio)
            }
            RemoteCommand::UpdateTrack {
                track_id,
                volume,
                pan,
                muted,
                solo,
            } => session.update_track(
                track_id,
                None,
                *volume,
                *pan,
                *muted,
                *solo,
                None,
                &state.audio,
            ),
            RemoteCommand::UpdateRegionTranspose {
                region_id,
                transpose_semitones,
            } => {
                session.update_song_region_transpose(region_id, *transpose_semitones, &state.audio)
            }
            RemoteCommand::UpdateRegionMasterGainLive {
                region_id,
                master_gain,
            } => {
                // Category A bridge: stream straight to C++ during the fader
                // drag, no model mutation, no undo. Commit lands on release.
                if state
                    .audio
                    .update_live_region_master_gain(region_id, *master_gain as f32)
                    .is_err()
                {
                    continue;
                }
                session.snapshot_with_sync(&state.audio)
            }
            RemoteCommand::UpdateRegionMasterGain {
                region_id,
                master_gain,
            } => session.update_song_region_master_gain(region_id, *master_gain, &state.audio),
            RemoteCommand::UpdateTrackTransposeEnabled {
                track_id,
                transpose_enabled,
            } => session.update_track_transpose_enabled(track_id, *transpose_enabled, &state.audio),
            RemoteCommand::UpdateMetronome { enabled, volume } => {
                let settings_store = app.state::<AppSettingsStore>();
                let mut next_settings = match settings_store.current() {
                    Ok(settings) => settings,
                    Err(_) => continue,
                };

                if let Some(enabled) = enabled {
                    next_settings.metronome_enabled = *enabled;
                }

                if let Some(volume) = volume {
                    // Linear gain on the same +20 dB scale the remote's own
                    // fader uses (AUX_FADER_SCALE), not a 0..1 slider position:
                    // clamping to 1.0 here capped the remote's click at 0 dB.
                    next_settings.metronome_volume = volume.clamp(0.0, 10.0);
                }

                let result = session.update_audio_settings(next_settings.clone(), &state.audio);
                let Ok(saved_settings) = result else {
                    continue;
                };

                if settings_store.set(saved_settings.clone()).is_err() {
                    continue;
                }

                if save_app_settings(&app, &saved_settings).is_err() {
                    continue;
                }

                let _ = app.emit("settings:updated", saved_settings.clone());

                handle.publish_settings(&saved_settings);
                session.snapshot_with_sync(&state.audio)
            }
            RemoteCommand::UpdateSettings { settings } => {
                let settings_store = app.state::<AppSettingsStore>();
                let Ok(next_settings) = serde_json::from_value::<AppSettings>(settings.clone())
                else {
                    continue;
                };

                let result = session.update_audio_settings(next_settings.clone(), &state.audio);
                let Ok(saved_settings) = result else {
                    continue;
                };

                if settings_store.set(saved_settings.clone()).is_err() {
                    continue;
                }

                if save_app_settings(&app, &saved_settings).is_err() {
                    continue;
                }

                let _ = app.emit("settings:updated", saved_settings.clone());
                handle.publish_settings(&saved_settings);
                session.snapshot_with_sync(&state.audio)
            }
            RemoteCommand::UpdatePadSettings { settings } => {
                let settings_store = app.state::<AppSettingsStore>();
                let Ok(next_settings) = serde_json::from_value::<AppSettings>(settings.clone())
                else {
                    continue;
                };
                let previous_settings = settings_store.current().ok();
                let key_changed = previous_settings.as_ref().map_or(true, |previous| {
                    previous.pad_id != next_settings.pad_id
                        || previous.pad_key != next_settings.pad_key
                });
                // Enabling the pad must also decode its clip: the realtime path
                // only pushes atomics (never set_clip), so a fresh enable with an
                // unchanged key would otherwise stay silent until the next key
                // change (same bug as the desktop toggle). Treat a
                // disabled→enabled transition as needing a decode too.
                let just_enabled = next_settings.pad_enabled
                    && previous_settings
                        .as_ref()
                        .map_or(true, |previous| !previous.pad_enabled);

                if (key_changed || just_enabled) && !next_settings.pad_id.is_empty() {
                    if let Ok(base) = crate::commands::pads::pads_install_dir(&app) {
                        if let Some(directory) = base.to_str() {
                            let _ = state.audio.load_pad_clip(
                                directory,
                                &next_settings.pad_id,
                                next_settings.pad_key,
                            );
                        }
                    }
                }
                if state.audio.set_pad_config_realtime(&next_settings).is_err() {
                    continue;
                }
                let Ok(saved_settings) = crate::commands::settings::store_panel_settings(
                    &app,
                    &settings_store,
                    &state.audio,
                    &next_settings,
                    AppSettings::copy_pad_from,
                ) else {
                    continue;
                };
                handle.publish_settings(&saved_settings);
                session.snapshot_with_sync(&state.audio)
            }
            RemoteCommand::RequestPadsCatalog
            | RemoteCommand::VideoLiveAction { .. }
            | RemoteCommand::SaveLayout { .. } => {
                unreachable!("handled before session lock")
            }
            RemoteCommand::Ping => continue,
        };

        let Ok(snapshot) = snapshot_result else {
            continue;
        };

        match &command {
            RemoteCommand::Play => emit_transport_lifecycle_event(&app, "play", &snapshot),
            RemoteCommand::Pause => emit_transport_lifecycle_event(&app, "pause", &snapshot),
            RemoteCommand::Stop => emit_transport_lifecycle_event(&app, "stop", &snapshot),
            RemoteCommand::FadeOutStop => emit_transport_lifecycle_event(
                &app,
                crate::commands::transport::fade_toggle_lifecycle_kind(&snapshot),
                &snapshot,
            ),
            RemoteCommand::Seek { .. } => emit_transport_lifecycle_event(&app, "seek", &snapshot),
            RemoteCommand::ToggleVamp { .. } => {
                emit_transport_lifecycle_event(&app, "vamp", &snapshot)
            }
            _ => {}
        }

        handle.publish_transport_snapshot(&snapshot);
        if let Ok(song_view) = session.song_view_with_options(false) {
            handle.publish_song_view(&song_view);
        }
    }
}

#[cfg(test)]
mod port_fallback_tests {
    use super::*;

    #[test]
    fn the_web_host_label_is_a_valid_name_of_its_own() {
        assert_eq!(web_host_label("desktop-0g16jjs", "ab12"), "libretracks-desktop-0g16jjs");
        assert_eq!(web_host_label("Mac de Ana.local", "ab12"), "libretracks-mac-de-ana");
        assert_eq!(web_host_label("libretracks", "AB12cd"), "libretracks-ab12");
        assert_eq!(web_host_label("", ""), "libretracks");
    }

    #[test]
    fn tries_the_usual_port_first_then_neighbours_then_any() {
        let ports: Vec<u16> = remote_port_candidates().collect();
        assert_eq!(ports.first(), Some(&DEFAULT_REMOTE_PORT));
        assert_eq!(ports.last(), Some(&0));
        assert_eq!(ports.len(), 11);
    }

    #[test]
    fn a_taken_port_is_retried_but_other_errors_are_not() {
        // A real "address in use", the error the field log showed (10048).
        let squatter = std::net::TcpListener::bind(("0.0.0.0", 0)).expect("squatter");
        let port = squatter.local_addr().expect("addr").port();
        let taken = std::net::TcpListener::bind(("0.0.0.0", port)).expect_err("port is taken");
        assert!(port_unavailable(&taken), "{taken:?}");

        let other = std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad address");
        assert!(!port_unavailable(&other));
    }
}
