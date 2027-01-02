//! LibreTracks application library.
//!
//! Desktop builds run this through src/main.rs; Android/iOS load it as a
//! shared library through `mobile_entry_point`. On mobile the remote-control
//! server is excluded (see the `remote` module split); the C++ audio engine
//! runs for real through the Oboe/AAudio backend.

mod audio;
mod commands;
mod ableton_tempo;
mod cue_import;
mod external_project;
mod external_project_folder;
mod infra;
mod link;
mod lyrics;
mod mcp;
mod models;
mod platform;
mod redundancy;
mod rhythm;
mod session_feed;
mod state;
mod video;

mod midi;

mod remote;

use tauri::Manager;

use infra::settings::{load_app_settings, AppSettingsStore};
use state::DesktopState;

use commands::engine_v2::EngineV2State;

/// Resolve the directory where the C++ engine's `lt_audio_debug.log` should
/// live in a packaged build: `%LOCALAPPDATA%\LibreTracks` on Windows (where the
/// other diagnostic logs already go), falling back to Tauri's local/roaming app
/// data dir. Mirrors `commands::system::append_debug_log`'s resolution so all
/// logs land in the same folder.
fn resolve_engine_log_dir(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Some(std::path::PathBuf::from(local).join("LibreTracks"));
        }
    }
    app.path()
        .app_local_data_dir()
        .or_else(|_| app.path().app_data_dir())
        .ok()
}

/// El plugin de deep link, o un marcador inerte fuera de movil.
///
/// En escritorio el redirect de OAuth vuelve por el socket de loopback y no hay
/// esquema que registrar. Devolver aqui otro plugin ya registrado (opener, por
/// ejemplo) haria que Tauri lo rechazara por nombre duplicado, asi que el
/// sustituto lleva un nombre propio y no hace nada.
///
/// Devuelve `impl Plugin` y no el tipo concreto: el plugin de deep link lleva
/// su propio tipo de configuracion, cuyo modulo es privado en el crate y no se
/// puede nombrar desde aqui.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn deep_link_plugin<R: tauri::Runtime>() -> impl tauri::plugin::Plugin<R> {
    tauri_plugin_deep_link::init()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn deep_link_plugin<R: tauri::Runtime>() -> impl tauri::plugin::Plugin<R> {
    // `()` explicito: sin plugin real que lo fije, el tipo de configuracion
    // del Builder no se puede inferir.
    tauri::plugin::Builder::<R, ()>::new("libretracks-deep-link-unused").build()
}

/// When this process was started as an ASIO probe child, probe, print and
/// exit; otherwise return at once. `main` calls it before `run`.
pub fn run_probe_child_if_requested() {
    infra::audio_driver_probe::run_probe_child_if_requested();
}

/// When the app was started as the speech-recognition worker (see
/// `commands::speech_worker`), run it and return true: `main` then exits
/// without opening a window.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn run_speech_worker_if_requested() -> bool {
    if std::env::args_os().nth(1).as_deref()
        != Some(std::ffi::OsStr::new(commands::speech_worker::WORKER_ARG))
    {
        return false;
    }
    commands::speech_worker::run_worker();
    true
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Install the error-log panic hook before anything else so panics during
    // plugin init / setup are captured too. Until infra::error_log::init runs (in
    // setup, once app_data_dir resolves) this is a no-op beyond the default
    // hook's stderr output.
    infra::error_log::install_panic_hook();

    // Android: enseñarle a `libretracks-project` a abrir un `content://`.
    //
    // Ese crate resuelve la ruta del audio para analizar ondas y para exportar
    // `.ltpkg` / `.ltset`, y un `content://` no es una ruta: hay que pedirle el
    // descriptor al `ContentResolver`, que necesita la JVM y por tanto sólo lo
    // sabe hacer este crate. De ahí el gancho. Sin él —escritorio, iOS— el
    // crate se comporta exactamente como antes.
    #[cfg(target_os = "android")]
    libretracks_project::set_asset_path_resolver(|stored_path| {
        if !platform::content_uri::is_content_uri(stored_path) {
            return None;
        }
        let local = platform::android_content_uri::local_path_for(stored_path)?;
        // El nombre visible NO puede salir de la ruta local (`/proc/self/fd/7`
        // daría un fichero llamado «7» dentro del paquete exportado): sale del
        // id del documento SAF, que es de donde lo saca el selector.
        let display_name = platform::document_name::document_display_name(
            stored_path.rsplit('/').next().unwrap_or(stored_path),
        );
        Some((local, display_name))
    });
    // Y el camino inverso, para las cachés indexadas por ruta (las ondas): la
    // ruta local es `/proc/self/fd/N` y N cambia en cada arranque, así que la
    // clave tiene que ser el URI o se re-analiza todo al reabrir la sesión.
    #[cfg(target_os = "android")]
    libretracks_project::set_asset_identity_resolver(|resolved| {
        let uri = platform::android_content_uri::uri_for_local_path(resolved)?;
        let name = platform::content_uri::display_name_for_content_uri(&uri)?;
        let stem = std::path::Path::new(&name)
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or(&name)
            .to_string();
        Some((uri, stem))
    });

    // Select the Linux WebKitGTK renderer policy before the webview is created:
    // keep accelerated DMABUF on AMD/Intel and use the compatibility path for
    // affected NVIDIA drivers or an explicit user override. No-op elsewhere.
    platform::linux_webkit::apply_webkit_workarounds();

    // Keep the env flag visible for diagnostics; desktop audio now routes
    // through the C++ engine v2 path by default.
    let _engine_v2_requested = std::env::var("LIBRETRACKS_AUDIO_ENGINE")
        .map(|v| v == "cpp-v2")
        .unwrap_or(false);

    // El hueco donde espera el fichero con el que arranca la app (doble click
    // en un .ltsession y compania). Se declara ANTES que el plugin de instancia
    // unica porque su callback lo consulta, y ese callback puede dispararse en
    // cuanto el plugin esta en pie.
    let builder =
        tauri::Builder::default().manage(commands::open_with::PendingOpenWith::default());

    // Instancia unica, y el primero de todos los plugins como pide el suyo.
    //
    // Dos LibreTracks a la vez nunca han funcionado (el segundo moria en
    // `initialize_remote` sin el puerto 3030; hoy pasaria a otro puerto, pero
    // seguirian peleando por la sesion y el audio). Asi que abrir un
    // fichero con la app ya arrancada tiene que reenviarselo a la que ya corre
    // en lugar de lanzar un proceso condenado.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
        commands::open_with::focus_main_window(app);
        if let Some(file) = commands::open_with::file_from_args(argv) {
            commands::open_with::deliver(app, file);
        }
    }));

    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(deep_link_plugin())
        .manage(DesktopState::default());

    #[cfg(target_os = "ios")]
    let builder = builder.plugin(libretracks_ios_folder_picker::init());

    let builder = builder
        .manage(EngineV2State::new())
        .manage(redundancy::role::RedundancyState::default())
        .manage(redundancy::failover::FailoverState::default())
        .manage(commands::app_close::AppCloseState::default());

    // La X de la ventana pasa por la interfaz para guardar y avisar de que se
    // ha guardado antes de cerrar. Ver commands::app_close.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let builder = builder.on_window_event(commands::app_close::handle_window_event);

    builder
        .setup(|app| {
            // Una sola vez, no por intento de login: on_open_url no se puede
            // desregistrar, asi que instalarlo en cada pulsacion de Conectar
            // acumularia manejadores durante toda la vida del proceso.
            #[cfg(any(target_os = "android", target_os = "ios"))]
            commands::cloud::register_deep_link_handler(app.handle());
            // El QR de la sesion de red escaneado con la camara: si ese
            // enlace es el que lanzo la app, se guarda para la interfaz.
            #[cfg(any(target_os = "android", target_os = "ios"))]
            link::join_link::offer_launch_link(app.handle());

            // Montar/desmontar una microSD o un pendrive por OTG: la Activity
            // recibe el broadcast y avisa aqui, y aqui hace falta con quien
            // hablar para mandarselo a la interfaz.
            #[cfg(target_os = "android")]
            platform::android_storage_events::install(app.handle());

            // Doble click en un .ltsession / .ltset / .ltpkg / .lttemplate:
            // Windows y Linux lo pasan como argumento de arranque. Aqui solo se
            // aparca — la interfaz lo reclama cuando existe. (macOS no usa
            // argumentos para esto: llega como `RunEvent::Opened`, mas abajo.)
            if let Some(file) = commands::open_with::file_from_args(std::env::args()) {
                commands::open_with::deliver(app.handle(), file);
            }

            // Resolve the error-log directory now that app_data_dir is
            // available; degrade gracefully (no logging) if it can't resolve
            // rather than aborting startup.
            if let Ok(app_data_dir) = app.handle().path().app_data_dir() {
                infra::error_log::init(app_data_dir.clone());
                infra::diagnostics::init(&app_data_dir.join("logs"));
                // Desktop only: a phone's OS kills backgrounded apps as a
                // matter of course, which would read as a crash every time.
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                infra::crash_report::install(&app_data_dir);
                // Before the engine's first device scan: ASIO drivers are
                // probed in a child process from here on (Windows).
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                infra::audio_driver_probe::install(&app_data_dir);
            }
            commands::languages::sync_installed(app.handle());
            // A dead WebKit content process leaves a blank window; reload it.
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            platform::web_content_guard::install();
            libretracks_video::diagnostics::set_trace_sink(infra::crash_report::breadcrumb_sink);

            // Point the C++ engine's debug/diagnostic log at a KNOWN, writable
            // path before the engine is first used. Without this, a packaged
            // release falls back to "lt_audio_debug.log" relative to the process
            // CWD (unpredictable, often Program Files / not writable), so the
            // [LT_STARVATION] and other diagnostics couldn't be found in release.
            // Only set it when unset, so the dev scripts' override still wins.
            if std::env::var_os("LIBRETRACKS_AUDIO_DEBUG_LOG").is_none() {
                if let Some(log_dir) = resolve_engine_log_dir(&app.handle()) {
                    let _ = std::fs::create_dir_all(&log_dir);
                    std::env::set_var(
                        "LIBRETRACKS_AUDIO_DEBUG_LOG",
                        log_dir.join("lt_audio_debug.log"),
                    );
                }
            }

            // Mobile debug builds keep field diagnostics available. Packaged
            // release builds leave them opt-in so the engine log contains only
            // actionable failures (starvation, open/decode errors) and cannot
            // grow by one timing snapshot every 500 ms.
            #[cfg(all(any(target_os = "android", target_os = "ios"), debug_assertions))]
            if std::env::var_os("LIBRETRACKS_AUDIO_DIAG").is_none() {
                std::env::set_var("LIBRETRACKS_AUDIO_DIAG", "1");
            }
            #[cfg(all(target_os = "ios", debug_assertions))]
            if std::env::var_os("LIBRETRACKS_AUDIO_DEBUG").is_none() {
                std::env::set_var("LIBRETRACKS_AUDIO_DEBUG", "1");
            }

            let initial_settings = load_app_settings(&app.handle()).unwrap_or_else(|error| {
                eprintln!("[libretracks-settings] failed to load settings: {error}");
                infra::settings::AppSettings::default()
            });
            let runtime_settings =
                infra::settings::runtime_settings_for_startup(initial_settings);

            app.manage(AppSettingsStore::new(runtime_settings.clone()));

            // Apply the decoding-cache preferences to the process env BEFORE the
            // audio engine is first used, so the configured folder / size cap
            // take effect for the very first decode.
            infra::settings::apply_decoding_cache_env(&app.handle(), &runtime_settings);

            // Before the audio device opens: on mobile that runs inline below
            // and takes seconds, while the WebView is already up and asking.
            // A mirror-mode guest calls `link_guest_snapshot` as it boots, and
            // with the state not managed yet that was a panic across the JNI
            // bridge (abort, emulator 2026-10-11). Both only read a config
            // file here. The feed goes first: the remote subscribes to it.
            session_feed::initialize_session_feed(app);
            link::initialize_link(app);
            // Redundancy (step 07, R4): a main that crashed comes back as
            // main with its pilot tone off.
            redundancy::role::resume_at_startup(
                app.handle(),
                infra::crash_report::previous_run_was_unclean(),
            );

            let state = app.state::<DesktopState>();
            state.audio.attach_app_handle(app.handle().clone());
            // Letra en proyección (plan lyrics-sync): worker de envío y
            // ajustes de lyrics.json.
            lyrics::initialize(app.handle());
            // Android: los comandos que llegaron antes esperaban a este punto.
            // Va antes de abrir el audio, que tarda segundos.
            state::command_guard::mark_startup_ready();
            {
                // Cambio de tono preparado: cuando la cola termina, el motor
                // recibe las pistas con el audio recién preparado. La canción
                // se lee al momento (no se guarda una copia vieja) y el lock de
                // la sesión se suelta antes de esperar a las fuentes.
                let handle = app.handle().clone();
                audio::pitch_prerender::set_refresh_hook(Box::new(move || {
                    let state = handle.state::<DesktopState>();
                    let song = match state.session.lock() {
                        Ok(session) => session.engine.song().cloned(),
                        Err(_) => None,
                    };
                    let Some(song) = song else {
                        return;
                    };
                    let _ = state.audio.preload_prerendered_sources(&song);
                    // Con el lock: si hubo una edición mientras se esperaba,
                    // el upsert lleva la canción de ahora, no la copia.
                    let Ok(session) = state.session.lock() else {
                        return;
                    };
                    if let Some(song) = session.engine.song() {
                        if let Err(error) = state.audio.refresh_prerendered_clips(song) {
                            eprintln!("[pitch-prerender] refresh failed: {error}");
                        }
                    }
                }));
            }
            video_setup::start(app.handle(), &state);
            // The worker parks while the song has no MIDI clips, so starting
            // it on every platform costs nothing when unused.
            state.start_midi_runtime();
            // Desktop: abrir el dispositivo de audio tarda segundos (DirectSound
            // 2,5-7 s) y `setup` corre en el hilo del bucle de eventos, DESPUES
            // de crear la ventana: mientras tanto la ventana existe pero nadie
            // la puede pintar y se queda en negro. Va a un hilo; la interfaz
            // carga y enseña su pantalla de carga mientras tanto, y cualquier
            // comando que necesite el motor espera a su cerrojo. Abrirlo fuera
            // del hilo principal ya pasa hoy: `update_audio_settings` es async.
            // Movil: igual que siempre, en linea.
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                let handle = app.handle().clone();
                std::thread::Builder::new()
                    .name("lt-startup-audio".into())
                    .spawn(move || {
                        if let Err(error) = start_audio_and_midi(&handle, runtime_settings) {
                            report_fatal_startup_error(&handle, &error);
                        }
                    })
                    .map_err(std::io::Error::other)?;
            }
            #[cfg(any(target_os = "android", target_os = "ios"))]
            start_audio_and_midi(app.handle(), runtime_settings)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            remote::initialize_remote(app)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            // Assistant (MCP) server: stays off unless the user turned it on.
            // A failure here must never stop the app from opening.
            if let Err(error) = mcp::initialize(app) {
                infra::error_log::write_error(&format!("mcp: {error}"));
            }

            // iPhone con notch: sin esto el WebView pierde los insets laterales
            // y la interfaz deja una franja negra al lado. Ver el modulo.
            #[cfg(target_os = "ios")]
            if let Some(window) = app.get_webview_window("main") {
                platform::ios_webview::stretch_under_safe_area(&window);
                // El plist admite vertical en iPhone para los menús de texto
                // (plan portrait-text-modals); la app arranca y sigue en
                // horizontal hasta que uno de ellos lo pida.
                if let Err(error) = platform::ios_orientation::set_screen_orientation(
                    &window,
                    platform::screen_orientation::ScreenOrientation::Landscape,
                ) {
                    eprintln!("[libretracks] could not lock landscape: {error}");
                }
            }

            Ok(())
        })
        .invoke_handler(state::reference_guard::gate(tauri::generate_handler![
            commands::system::healthcheck,
            commands::system::is_debug_build,
            commands::system::set_screen_orientation,
            commands::store_review::request_store_review,
            commands::app_close::exit_app,
            commands::app_close::cancel_app_close,
            commands::system::get_telemetry_platform,
            mcp::mcp_status,
            mcp::mcp_set_enabled,
            mcp::mcp_set_role,
            mcp::mcp_set_allow_edit_playing,
            mcp::mcp_set_tool_sets,
            mcp::mcp_token,
            mcp::mcp_set_extra_roots,
            mcp::mcp_clear_activity,
            mcp::mcp_regenerate_token,
            mcp::mcp_pause,
            mcp::mcp_activity_log,
            mcp::bridge::mcp_chart_reply,
            link::commands::link_get_settings,
            link::commands::link_save_settings,
            link::commands::link_start_hosting,
            link::commands::link_stop_hosting,
            link::commands::link_host_status,
            link::commands::link_set_guest_role,
            link::commands::link_kick_guest,
            link::commands::link_revoke_trusted,
            link::commands::link_join,
            link::commands::link_leave,
            link::commands::link_guest_snapshot,
            link::commands::link_guest_command,
            link::commands::link_proxy_invoke,
            link::commands::link_start_discovery,
            link::commands::link_stop_discovery,
            link::join_link::link_take_join_link,
            commands::system::get_remote_server_info,
            commands::system::set_remote_enabled,
            commands::system::get_remote_start_on_launch,
            commands::system::set_remote_start_on_launch,
            commands::system::list_remote_layouts,
            commands::system::rename_remote_layout,
            commands::system::delete_remote_layout,
            commands::system::get_remote_firewall_status,
            commands::system::allow_remote_through_firewall,
            commands::system::get_midi_inputs,
            commands::system::get_midi_outputs,
            commands::fonts::list_system_fonts,
            commands::system::get_midi_capabilities,
            commands::system::get_midi_status,
            commands::system::scan_bluetooth_midi,
            commands::system::connect_bluetooth_midi,
            commands::system::pair_bluetooth_midi,
            commands::system::reconnect_bluetooth_midi,
            commands::system::send_midi_test_note,
            midi::control::get_midi_control_diagnostics,
            midi::control::midi_controller_sync,
            midi::control::get_midi_bank,
            midi::feedback::midi_controller_transport,
            midi::feedback::midi_controller_scenes,
            midi::feedback::midi_controller_resend_feedback,
            commands::transport::get_transport_snapshot,
            commands::transport::fade_out_and_stop,
            commands::library_places::list_library_dir,
            commands::library_places::list_library_folder_audio,
            commands::library_places::pick_library_place,
            commands::library_places::forget_library_place,
            commands::settings::get_settings,
            commands::settings::save_settings,
            commands::settings::update_audio_settings,
            commands::settings::set_metronome_enabled_realtime,
            commands::settings::set_metronome_volume_realtime,
            commands::settings::set_voice_guide_volume_realtime,
            commands::settings::set_metronome_sound_realtime,
            commands::settings::set_voice_guide_config_realtime,
            commands::cloud::cloud_staging_dir,
            commands::cloud::cloud_discard_staged,
            commands::cloud::cloud_status,
            commands::cloud::cloud_connect,
            commands::cloud::cloud_pick_drive_files,
            commands::cloud::cloud_disconnect,
            commands::cloud::cloud_quota,
            commands::cloud::cloud_list,
            commands::cloud::cloud_upload,
            commands::cloud::cloud_download,
            commands::cloud::cloud_cancel_transfer,
            commands::cloud::cloud_delete,
            commands::pco::pco_status,
            commands::pco::pco_sign_in,
            commands::pco::pco_sign_out,
            commands::pco::pco_search_songs,
            commands::pco::pco_arrangements,
            commands::pco::pco_arrangement,
            commands::pco::pco_service_types,
            commands::pco::pco_upcoming_plans,
            commands::pco::pco_plan_items,
            commands::pco::pco_match_titles,
            commands::pco::pco_create_arrangement,
            commands::pco::pco_update_arrangement,
            commands::rhythm::get_rhythm_library,
            commands::rhythm::get_rhythm_state,
            commands::rhythm::save_loop_pattern,
            commands::rhythm::delete_loop_pattern,
            commands::rhythm::save_drum_kit,
            commands::rhythm::delete_drum_kit,
            commands::rhythm::save_one_shot_set,
            commands::rhythm::assign_loop_to_song,
            commands::rhythm::clear_song_loop,
            commands::rhythm::loop_toggle,
            commands::rhythm::set_loop_playing,
            commands::rhythm::loop_toggle_row,
            commands::rhythm::loop_set_row,
            commands::rhythm::loop_set_all_rows,
            commands::rhythm::one_shot_down,
            commands::rhythm::one_shot_up,
            commands::rhythm::one_shots_stop_all,
            commands::rhythm::set_loop_config,
            commands::rhythm::set_one_shot_config,
            commands::rhythm::set_active_pattern,
            commands::rhythm::set_one_shot_bank,
            commands::rhythm::import_user_sample,
            commands::rhythm::preview_loop_pattern,
            commands::rhythm::list_rhythm_samples,
            commands::rhythm::get_rhythm_packs_catalog,
            commands::rhythm::download_rhythm_pack,
            commands::rhythm::delete_rhythm_pack,
            commands::languages::get_languages_catalog,
            commands::languages::get_installed_languages,
            commands::languages::download_language,
            commands::languages::delete_language,
            commands::pads::get_pads_catalog,
            commands::pads::download_pad,
            commands::pads::delete_pad,
            commands::pads::set_pad_config_realtime,
            commands::pads::set_pad_volume_realtime,
            commands::pads::load_pad_key,
            commands::pads::create_user_pad,
            commands::pads::rename_user_pad,
            commands::pads::assign_pad_key,
            commands::pads::clear_pad_key,
            commands::settings::get_storage_volumes,
            commands::settings::set_session_storage_volume,
            commands::settings::get_decoding_cache_info,
            commands::settings::set_decoding_cache_dir,
            commands::settings::set_decoding_cache_max_gb,
            commands::settings::purge_decoding_cache,
            commands::open_with::take_pending_open_with_file,
            commands::project::get_song_view,
            commands::project::get_project_load_progress_snapshot,
            commands::library::get_library_assets,
            commands::library::get_library_folders,
            commands::library::get_waveform_summaries,
            commands::library::get_waveform_window,
            commands::library::get_library_waveform_summaries,
            audio::engine::get_audio_output_devices,
            audio::engine::get_blocked_audio_drivers,
            audio::engine::unblock_audio_driver,
            audio::engine::open_audio_driver_panel,
            commands::system::get_audio_debug_snapshot,
            commands::system::get_audio_output_meter,
            commands::system::take_audio_idle_wake,
            commands::system::set_app_hidden,
            commands::system::reopen_audio_output,
            commands::system::get_audio_output_capture,
            commands::system::get_desktop_performance_snapshot,
            commands::system::get_system_resource_snapshot,
            commands::system::get_ownership_diagnostics,
            commands::system::append_debug_log,
            commands::system::set_ui_language,
            commands::system::append_picker_diagnostic,
            commands::system::read_error_log,
            commands::system::append_frontend_error,
            commands::system::take_backend_diagnostics,
            commands::system::report_ui_diagnostic_state,
            commands::system::reveal_error_log,
            commands::system::read_diagnostics_log,
            commands::system::clear_diagnostics_log,
            commands::system::save_diagnostics_log,
            commands::system::fetch_latest_release,
            commands::system::report_ui_render_metric,
            commands::project::start_create_song,
            commands::project::start_create_song_named,
            commands::project::start_create_song_named_at,
            commands::project::pick_session_folder,
            commands::project::start_open_project_from_path,
            commands::project::list_default_sessions,
            commands::demo::open_demo_session,
            commands::demo::is_demo_session,
            commands::project::delete_session_at,
            commands::project::list_session_templates,
            commands::project::start_save_session_as_template,
            commands::project::save_session_as_template_at,
            commands::project::start_create_song_from_template_path,
            commands::project::start_create_song_from_template_named_at,
            commands::project::start_create_song_from_template_file,
            commands::project::import_session_template_from,
            commands::project::pick_and_import_session_template,
            commands::project::start_import_library_assets_from_dialog,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            commands::project::pick_external_project_path,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            commands::project::pick_library_audio_documents,
            commands::project::pick_files_for_import,
            #[cfg(any(target_os = "android", target_os = "ios"))]
            commands::project::import_picked_library_audio,
            commands::project::pick_library_files,
            commands::project::import_audio_files_from_bytes,
            commands::project::import_audio_files_from_paths,
            commands::project::import_staged_audio_files,
            commands::project::export_region_as_package,
            commands::project::export_region_as_package_at,
            commands::project::video_export_payload,
            commands::reference_export::export_reference_package,
            commands::reference_export::export_reference_session,
            commands::reference_export::export_reference_at,
            commands::render::render_song_audio,
            commands::render::render_song_audio_at,
            commands::render::cancel_render_song_audio,
            commands::level_songs::measure_song_loudness,
            commands::level_songs::cancel_measure_song_loudness,
            commands::song_analysis::analyze_song,
            commands::song_analysis::cancel_analyze_song,
            commands::song_analysis::apply_song_analysis,
            commands::speech::speech_model_status,
            commands::speech::download_speech_model,
            commands::project::import_song_package,
            commands::project::export_session_package,
            commands::collect_files::get_collect_files_summary,
            commands::collect_files::start_collect_files_into_session,
            commands::collect_files::cancel_collect_files,
            commands::project::export_session_package_at,
            commands::project::import_session_package_at,
            commands::project::start_import_session_package_from_dialog,
            commands::project::import_external_project,
            commands::project::resolve_missing_file,
            commands::project::relink_missing_from_folder,
            commands::project::remove_missing_file,
            commands::project::get_missing_media,
            commands::library::delete_library_asset,
            commands::library::list_unused_library_assets,
            commands::library::delete_unused_library_assets,
            commands::library::forget_library_assets,
            commands::library::move_library_asset,
            commands::library::create_library_folder,
            commands::library::rename_library_folder,
            commands::library::delete_library_folder,
            commands::project::save_project,
            commands::project::start_save_project_as,
            commands::project::open_project_from_dialog,
            commands::project::start_open_project_from_dialog,
            commands::project::start_pick_and_import_song_from_dialog,
            commands::project::start_import_song_package_from_path,
            commands::project::start_import_external_project_from_path,
            commands::project::pick_and_import_external_project_from_dialog,
            commands::project::pick_and_import_external_project_into_session_from_dialog,
            redundancy::fingerprint::get_session_fingerprint,
            redundancy::role::set_redundancy_role,
            redundancy::role::get_redundancy_role,
            redundancy::role::get_redundancy_status,
            redundancy::role::redundancy_take_command,
            redundancy::role::redundancy_follow_again,
            redundancy::role::redundancy_copy_session,
            redundancy::role::redundancy_cancel_copy,
            redundancy::role::redundancy_adopt_main_timing,
            redundancy::role::redundancy_explain_diffs,
            redundancy::role::redundancy_become_main,
            redundancy::role::accept_redundancy_role_change,
            redundancy::role::dismiss_redundancy_role_change,
            redundancy::pilot::rearm_pilot_tone,
            redundancy::settings::get_redundancy_settings,
            redundancy::settings::save_redundancy_settings,
            redundancy::settings::regenerate_backup_pin,
            redundancy::settings::revoke_trusted_backup,
            redundancy::pilot::set_pilot_tone_armed,
            redundancy::pilot::cut_pilot_tone_for_test,
            commands::transport::play_transport,
            commands::transport::pause_transport,
            commands::transport::stop_transport,
            commands::transport::seek_transport,
            commands::transport::prewarm_timeline_seek,
            commands::transport::schedule_marker_jump,
            commands::transport::schedule_region_jump,
            commands::transport::cancel_marker_jump,
            commands::transport::toggle_vamp,
            commands::timeline::move_clip,
            commands::timeline::move_clip_live,
            commands::timeline::move_clips_batch,
            commands::timeline::move_clips_live_batch,
            commands::timeline::delete_clip,
            commands::timeline::delete_clips,
            commands::timeline::update_clip_window,
            commands::timeline::update_clip_color,
            commands::timeline::update_clip_fades,
            commands::timeline::update_clip_gain,
            commands::timeline::duplicate_clip,
            commands::timeline::duplicate_clips,
            commands::timeline::split_clip,
            commands::timeline::split_clips,
            commands::timeline::undo_action,
            commands::timeline::redo_action,
            commands::timeline::create_section_marker,
            commands::timeline::update_section_marker,
            commands::timeline::delete_section_marker,
            commands::timeline::move_ruler_markers,
            commands::timeline::duplicate_ruler_markers,
            commands::timeline::delete_ruler_markers,
            commands::timeline::create_song_region,
            commands::covers::set_song_region_cover,
            commands::covers::find_song_cover_images,
            commands::timeline::create_empty_song,
            commands::timeline::update_song_region,
            commands::timeline::move_song_region,
            commands::timeline::reorder_song_region,
            commands::timeline::capture_song_structure,
            commands::timeline::save_song_arrangement,
            commands::timeline::delete_song_arrangement,
            commands::timeline::reset_arrangement_block,
            commands::timeline::apply_song_arrangement,
            commands::timeline::discard_song_structure,
            commands::timeline::update_song_region_transpose,
            commands::timeline::update_song_region_warp,
            commands::timeline::set_song_region_tempo,
            commands::timeline::set_song_region_key_changes,
            commands::timeline::update_live_clip_gain,
            commands::timeline::update_live_region_master_gain,
            commands::timeline::update_song_region_master_gain,
            commands::timeline::update_song_region_master_gains,
            commands::timeline::update_song_region_fades,
            commands::timeline::set_song_transition_fade,
            commands::timeline::set_song_crossfade,
            commands::timeline::set_song_junction,
            commands::timeline::set_song_crossfade_shape,
            commands::timeline::update_song_region_voice_guide_count_style,
            commands::timeline::delete_song_region,
            commands::timeline::split_song_region,
            commands::timeline::upsert_midi_clip,
            commands::timeline::delete_midi_clip,
            commands::timeline::move_midi_clip,
            commands::timeline::preview_midi_clip,
            commands::video::create_video_clip,
            commands::video::video_scrub,
            commands::video::update_video_clip,
            commands::video::move_video_clip,
            commands::video::trim_video_clip,
            commands::video::split_video_clips,
            commands::video::duplicate_video_clips,
            commands::video::delete_video_clips,
            commands::video::video_media_status,
            commands::video::import_video_files,
            commands::video::delete_video_asset,
            commands::video::list_video_assets,
            commands::video::request_video_thumbnails,
            commands::video::get_video_thumbnails,
            commands::video::place_video_clips,
            commands::video::video_list_displays,
            commands::video::video_output_status,
            commands::video::video_apply_settings,
            commands::video::video_identify_displays,
            commands::video::video_test_pattern,
            commands::video::video_bring_to_front,
            commands::video::video_sync_stats,
            commands::video::video_calibration,
            commands::video::extract_video_audio,
            commands::video::video_live_action,
            commands::video::video_live_state,
            commands::video::answer_video_import_question,
            commands::video::pick_and_add_videos,
            commands::timeline::set_midi_track_routing,
            commands::timeline::set_midi_track_enabled,
            commands::timeline::set_automation_track_enabled,
            commands::timeline::upsert_automation_cue,
            commands::timeline::delete_automation_cue,
            commands::timeline::add_automation_track,
            commands::timeline::remove_automation_track,
            commands::timeline::set_automation_track_position,
            commands::timeline::upsert_mix_scene,
            commands::timeline::delete_mix_scene,
            commands::timeline::trigger_mix_scene,
            commands::timeline::reorder_mix_scenes,
            commands::timeline::assign_section_marker_digit,
            commands::timeline::set_section_marker_kind,
            commands::timeline::set_section_marker_color,
            commands::timeline::update_song_tempo,
            commands::timeline::update_song_region_key,
            commands::timeline::set_song_region_compact_width,
            commands::charts::set_song_region_chart,
            commands::lyrics::lyrics_create_presentation,
            commands::lyrics::lyrics_get_config,
            commands::lyrics::lyrics_save_config,
            commands::lyrics::lyrics_save_file,
            commands::lyrics::lyrics_save_files,
            commands::lyrics::lyrics_probe,
            commands::lyrics::lyrics_scan,
            commands::lyrics::lyrics_list_presentations,
            commands::lyrics::lyrics_region_report,
            commands::lyrics::lyrics_setlist_report,
            commands::lyrics::lyrics_set_region_lyrics,
            commands::lyrics::lyrics_test_send,
            commands::lyrics::lyrics_set_paused,
            commands::lyrics::lyrics_refresh,
            commands::lyrics::lyrics_status,
            commands::lyrics::lyrics_tutorial_done,
            commands::lyrics::lyrics_section_steps_from_taps,
            commands::lyrics::lyrics_slide_thumbnails,
            commands::lyrics::lyrics_tap_position,
            commands::lyrics::lyrics_set_recording,
            commands::timeline::upsert_song_tempo_marker,
            commands::timeline::delete_song_tempo_marker,
            commands::timeline::set_song_tempo_marker_ramp,
            commands::timeline::insert_song_speed_point,
            commands::timeline::apply_song_changes_at,
            commands::timeline::set_song_click_tempo_at,
            commands::timeline::get_song_sections_preview,
            commands::timeline::create_medley,
            commands::timeline::set_songs_medley,
            commands::timeline::set_song_region_info,
            commands::timeline::delete_song_pitch_change,
            commands::timeline::update_song_pitch_change,
            commands::settings::list_custom_voice_cues,
            commands::settings::open_custom_cues_folder,
            commands::settings::import_custom_voice_cues,
            commands::settings::delete_custom_voice_cue,
            commands::settings::rename_custom_voice_cue,
            commands::settings::preview_custom_voice_cue,
            commands::timeline::set_song_speed_bpm,
            commands::timeline::set_song_speed_ramp,
            commands::timeline::set_song_tempo_marker_speed,
            commands::timeline::move_song_speed_point,
            commands::timeline::update_song_time_signature,
            commands::timeline::upsert_song_time_signature_marker,
            commands::timeline::delete_song_time_signature_marker,
            commands::timeline::create_track,
            commands::project::create_clip,
            commands::project::create_clips_batch,
            commands::project::create_clips_with_auto_tracks,
            commands::project::create_audio_tracks_with_clips,
            commands::timeline::move_clip_to_track,
            commands::timeline::move_track,
            commands::timeline::update_track_mix_realtime,
            commands::timeline::commit_track_mix_change,
            commands::timeline::update_track_eq_realtime,
            commands::timeline::commit_track_eq_change,
            commands::timeline::commit_track_eqs_change,
            commands::timeline::update_song_master_eq_realtime,
            commands::timeline::commit_song_master_eq_change,
            commands::timeline::set_track_eq_analyzer,
            commands::timeline::get_track_eq_spectrum,
            commands::cue_community::cue_community_list,
            commands::cue_community::cue_community_get,
            commands::cue_community::cue_community_install,
            commands::cue_community::cue_community_upload,
            commands::cue_community::cue_community_uploads,
            commands::cue_community::cue_community_report,
            commands::cue_library::list_cue_library,
            commands::cue_library::save_cue_item,
            commands::cue_library::save_cue_pack,
            commands::cue_library::update_cue_item_meta,
            commands::cue_library::duplicate_cue_entry,
            commands::cue_library::delete_cue_entry,
            commands::cue_library::capture_cue_items,
            commands::cue_library::place_cue_items,
            commands::cue_library::preview_cue_pack,
            commands::cue_library::apply_cue_pack,
            commands::cue_library::capture_cue_pack,
            commands::cue_library::read_cue_files,
            commands::cue_library::export_cue_pack,
            commands::cue_library::export_cue_pack_at,
            commands::eq_presets::list_eq_presets,
            commands::eq_presets::save_eq_preset,
            commands::eq_presets::delete_eq_preset,
            commands::timeline::update_track,
            commands::timeline::update_track_color,
            commands::timeline::color_tracks_by_group,
            commands::timeline::sort_tracks_by_group,
            commands::timeline::update_track_transpose_enabled,
            commands::timeline::update_track_mono_downmix,
            commands::timeline::update_track_channel_mode,
            commands::timeline::update_track_guide,
            commands::timeline::split_track_channels,
            commands::timeline::update_track_match_aliases,
            commands::timeline::update_track_collapsed,
            commands::timeline::update_track_height_offset,
            commands::timeline::delete_track,
            commands::timeline::delete_tracks,
            // ── Engine v2 commands (only available with `audio-engine-v2` feature) ──
            commands::engine_v2::engine_v2_initialize,
            commands::engine_v2::engine_v2_shutdown,
            commands::engine_v2::engine_v2_get_version,
            commands::engine_v2::engine_v2_get_snapshot,
            commands::engine_v2::engine_v2_send_command,
            commands::engine_v2::engine_v2_poll_events,
            commands::engine_v2::engine_v2_list_devices,
            commands::engine_v2::engine_v2_get_diagnostics,
            commands::engine_v2::engine_v2_load_session
        ]))
        .build(tauri::generate_context!())
        .expect("failed to run LibreTracks desktop application")
        .run(|app, event| {
            // macOS no pasa el fichero por la linea de ordenes: el Finder se lo
            // manda a la app ya lanzada como `Opened`, tanto si acaba de
            // arrancar como si llevaba horas abierta. `deliver` decide cual de
            // los dos casos es segun la interfaz haya reclamado ya o no.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &event {
                commands::open_with::deliver_opened_urls(app, urls);
            }

            // Save the open session on the way out. Edits only live in memory
            // until an explicit save (see persist_song_update), so without this
            // quitting the app throws away everything since the last Ctrl+S.
            // ExitRequested covers every quit route — window close button, the
            // app menu, and an OS shutdown — in one place; the session-switch
            // case is handled in load_song_from_path instead.
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                save_session_on_exit(app);
            }
            // Exit (not ExitRequested, which can still be cancelled): from
            // here on the process ends on purpose.
            if matches!(event, tauri::RunEvent::Exit) {
                infra::crash_report::mark_clean_exit();
            }
        });
}

/// Abre el dispositivo de audio con los ajustes guardados y levanta el MIDI.
/// Es lo lento del arranque: en escritorio corre en un hilo propio (ver la
/// llamada en `setup`). Un error aqui es fatal en escritorio.
fn start_audio_and_midi(
    app: &tauri::AppHandle,
    runtime_settings: infra::settings::AppSettings,
) -> Result<(), String> {
    let state = app.state::<DesktopState>();
    let initial_device = runtime_settings.selected_output_device_id.clone();
    let apply_result = state.audio.apply_settings(runtime_settings);
    // Desktop: a failure to apply the initial audio settings is fatal.
    // Mobile: tolerate an unavailable output so Android can recover its
    // route and the first iOS smoke build can boot with the no-link engine.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    apply_result.map_err(|error| error.to_string())?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if let Err(error) = apply_result {
        eprintln!(
            "[libretracks-audio] mobile: initial audio settings not applied: {error}"
        );
    }
    // If apply_settings nulled out the saved output device (because
    // the device couldn't be opened — see apply_settings_with_stream_rebuild
    // in audio/engine.rs), persist the cleaned-up settings to disk so
    // the next launch doesn't hit the same failure and we don't keep
    // showing a stale device name to the user.
    if let Ok(after) = state.audio.current_settings() {
        if initial_device.is_some() && after.selected_output_device_id.is_none() {
            if let Err(e) = infra::settings::save_app_settings(app, &after) {
                if audio::engine::audio_debug_logging_enabled() {
                    eprintln!(
                        "[libretracks-settings] could not persist cleaned-up \
                         audio settings after fallback to default device: {e}"
                    );
                }
            }
            // Also update the in-memory AppSettingsStore so commands
            // that read it (e.g. get_settings) reflect the fallback.
            let store = app.state::<AppSettingsStore>();
            let _ = store.set(after.clone());
            // On desktop the UI may already be up and showing the saved
            // device (audio starts on its own thread): tell it about the
            // fallback, the same way save_settings does.
            let _ = tauri::Emitter::emit(app, "settings:updated", after);
        }
    }
    // Virtual ports and the iOS network session first, so a saved
    // selection of "LibreTracks In"/"Out" finds its port below.
    // Loops de batería y one shots: patrones, loops de canción y muestras
    // de la biblioteca (la configuración ya la mandó apply_settings).
    if let Err(error) = state.audio.sync_rhythm() {
        eprintln!("[libretracks-rhythm] initial sync failed: {error}");
    }
    if let Ok(settings) = state.audio.current_settings() {
        midi::apply_platform_settings(&settings);
    }
    state
        .midi
        .restart(
            app.clone(),
            state.audio.command_sender(),
            state
                .audio
                .current_settings()
                .ok()
                .and_then(|settings| settings.selected_midi_device),
        )
        .unwrap_or_else(|error| {
            if audio::engine::audio_debug_logging_enabled() {
                eprintln!("[libretracks-midi] startup warning: {error}");
            }
        });
    // Reopen the output port too, so a saved show device is live before
    // the user presses play. A missing device is a warning, never fatal.
    state
        .midi_output
        .restart(
            state
                .audio
                .current_settings()
                .ok()
                .and_then(|settings| settings.selected_midi_output_device),
        )
        .unwrap_or_else(|error| {
            if audio::engine::audio_debug_logging_enabled() {
                eprintln!("[libretracks-midi] output startup warning: {error}");
            }
        });
    // Hot-plug: reopen selected MIDI ports when their device comes
    // back (plan mobile-midi, paso 04).
    midi::watch::init(app);
    // Android: BLE MIDI pedals are only published while held open.
    midi::bluetooth::reopen_remembered(app);
    Ok(())
}

/// El arranque del audio fallo en su hilo: ya no hay un `setup` al que
/// devolverle el error, asi que se dice en un dialogo y se cierra, en vez de
/// dejar una ventana viva sin motor.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn report_fatal_startup_error(app: &tauri::AppHandle, error: &str) {
    eprintln!("[libretracks-audio] startup failed: {error}");
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("LibreTracks")
        .set_description(format!(
            "No se pudo iniciar el audio / Could not start audio:

{error}"
        ))
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
    app.exit(1);
}

/// Best-effort flush of the loaded session during app shutdown.
///
/// Never blocks the quit: if another operation still holds the session lock we
/// give up rather than hanging the exit on it (the alternative is an app that
/// won't close). `try_lock` also keeps us safe from the case where the quit was
/// triggered from inside a command that already holds the lock.
fn save_session_on_exit(app: &tauri::AppHandle) {
    // Clone the Arc so the guard doesn't borrow from the `State` temporary, and
    // bind the Result before matching: its Err variant carries a guard, so as a
    // match scrutinee it would outlive the handle it borrows from.
    let session_handle = std::sync::Arc::clone(&app.state::<DesktopState>().session);
    let locked = session_handle.try_lock();
    match locked {
        Ok(mut session) => session.save_current_session_before_close(),
        Err(_) => {
            eprintln!("[libretracks-session] session busy at exit; skipping the autosave");
        }
    }
}

/// Wiring of the video services to the Tauri app: where the bundled libmpv
/// lives (desktop), the thumbnail worker's events, the output and the sync
/// runtime (every platform since plan video-mobile, paso 03).
mod video_setup {
    use std::sync::Arc;

    use tauri::{AppHandle, Emitter, Manager};

    use crate::state::DesktopState;
    use crate::video::thumbnail_queue::ThumbnailWorkerDeps;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    use libretracks_video::output::OutputCommand;

    #[derive(Clone, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct ThumbnailsReady {
        file_path: String,
    }

    pub fn start(app: &AppHandle, state: &DesktopState) {
        // Referenced videos on Android are `content://` documents: their
        // thumbnails are stamped through the open descriptor, not a stat.
        #[cfg(target_os = "android")]
        libretracks_video::thumbs::set_freshness_hook(
            crate::platform::android_content_uri::content_freshness,
        );
        if let Ok(resource_dir) = app.path().resource_dir() {
            state.video.set_resource_dir(resource_dir);
        }
        start_output(app, state);
        start_thumbnails(app, state);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn strip_maker(state: &DesktopState) -> crate::video::thumbnail_queue::StripMaker {
        let video = Arc::clone(&state.video);
        crate::video::thumbnail_queue::libmpv_strip_maker(Box::new(move || video.libmpv()))
    }

    /// Phone (plan video-mobile, paso 07): the system's decoders, pausing
    /// while the transport runs with a loaded audio engine.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn strip_maker(state: &DesktopState) -> crate::video::thumbnail_queue::StripMaker {
        let audio = Arc::clone(&state.audio);
        let clock = state
            .session
            .lock()
            .ok()
            .map(|session| session.transport_clock_mirror());
        crate::video::thumbnail_queue::native_strip_maker(
            Arc::new(crate::video::SystemProbe(Arc::clone(&state.video))),
            Box::new(|| Box::new(crate::video::native_media::NativeFrameExtractor)),
            Box::new(move || {
                let running = clock
                    .as_ref()
                    .and_then(|clock| clock.lock().ok().map(|clock| clock.running()))
                    .unwrap_or(false);
                let load = audio
                    .engine_snapshot()
                    .map(|engine| engine.cpu.callback_load_percent)
                    .unwrap_or(0.0);
                crate::video::thumbnail_queue::thumbnails_should_wait(running, load)
            }),
        )
    }

    fn start_thumbnails(app: &AppHandle, state: &DesktopState) {
        let emitter = app.clone();
        state.video.thumbnails.start(ThumbnailWorkerDeps {
            make_strip: strip_maker(state),
            cache_root: Box::new(crate::state::decoding_cache_root),
            on_ready: Box::new(move |job| {
                let _ = emitter.emit(
                    "video:thumbnails-ready",
                    ThumbnailsReady {
                        file_path: job.key.clone(),
                    },
                );
            }),
        });
    }

    /// The output thread, the saved settings, and a watcher that feeds it the
    /// connected monitors every 2 s (a projector unplugged and plugged back is
    /// found again by itself) and tells the UI when its state changes.
    fn start_output(app: &AppHandle, state: &DesktopState) {
        // macOS: the output panel is AppKit, so it is built on the main
        // thread, which Tauri owns (paso 15).
        #[cfg(target_os = "macos")]
        {
            let handle = app.clone();
            state.video.set_main_thread(Arc::new(move |job| {
                let _ = handle.run_on_main_thread(job);
            }));
        }
        state.video.start_output();
        let settings = app
            .try_state::<crate::infra::settings::AppSettingsStore>()
            .and_then(|store| store.current().ok())
            .map(|settings| settings.video_output)
            .unwrap_or_default();
        // On a phone the native side pushes its external displays itself;
        // the settings tab and the wizard hear about them as `video:displays`.
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let emitter = app.clone();
            crate::video::native_events::set_displays_listener(Box::new(move |displays| {
                let _ = emitter.emit(
                    "video:displays",
                    crate::commands::video::mobile_display_options(displays.to_vec()),
                );
            }));
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let (monitors, app_monitor) = crate::video::displays::connected_monitors(app);
            state.video.send(OutputCommand::Displays {
                monitors,
                app_monitor,
            });
        }
        state.video.set_settings(settings);

        // The sync runtime: reads the published transport clock, try_locks the
        // session for the timeline, and drives the output.
        if let Ok(session) = state.session.lock() {
            let clock = session.transport_clock_mirror();
            drop(session);
            state.video.runtime.start(
                Box::new(crate::video::runtime::SessionInputs::new(
                    clock,
                    Arc::clone(&state.session),
                    Arc::clone(&state.audio),
                )),
                Box::new(crate::video::runtime::SystemOutput(Arc::clone(&state.video))),
            );
        }

        let video = Arc::clone(&state.video);
        let app = app.clone();
        let _ = std::thread::Builder::new()
            .name("lt-video-watch".into())
            .spawn(move || {
                let mut last_state = None;
                let mut seen_user_changes = 0;
                let mut tick: u32 = 0;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    tick = tick.wrapping_add(1);
                    #[cfg(not(any(target_os = "android", target_os = "ios")))]
                    if tick % 8 == 0 {
                        let (monitors, app_monitor) =
                            crate::video::displays::connected_monitors(&app);
                        video.send(OutputCommand::Displays {
                            monitors,
                            app_monitor,
                        });
                    }
                    let status = video.output_status();
                    // A double-click on the output switched fullscreen ⇄
                    // window, or its window was closed (= output off): save
                    // it like a change made in Settings.
                    if status.user_changes != seen_user_changes {
                        seen_user_changes = status.user_changes;
                        let mut settings = video.settings();
                        if settings.mode != status.mode || settings.enabled != status.enabled {
                            settings.mode = status.mode;
                            settings.enabled = status.enabled;
                            let _ = crate::commands::video::persist_and_apply_output_settings(
                                &app, settings,
                            );
                            let _ = app.emit("video:live-state", crate::video::live::state_dto(&app));
                        }
                    }
                    let key = (
                        status.state.clone(),
                        status.shares_app_display,
                        status.monitor_name.clone(),
                        status.mode,
                        status.players_note.clone(),
                    );
                    if last_state.as_ref() != Some(&key) {
                        last_state = Some(key);
                        let _ = app.emit("video:output-status", status);
                        // Ready again (or gone): the runtime reloads at once.
                        video.runtime.notify();
                    }
                }
            });
    }
}
