use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, RwLock,
    },
    time::{Duration, Instant},
};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    response::{Html, IntoResponse},
    routing::get,
    serve, Json, Router,
};
use futures::{sink::SinkExt, stream::StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    net::TcpListener,
    sync::{broadcast, mpsc, watch},
};
use tower_http::{
    cors::CorsLayer,
    services::{ServeDir, ServeFile},
};

pub mod layouts;

use layouts::LibraryLayout;

const DEFAULT_BIND_IP: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
const METER_FRAME_INTERVAL: Duration = Duration::from_millis(33);

/// The server as seen from one of the networks this device is on.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteNetworkAddress {
    /// The system's name for it («Wi-Fi», «Ethernet»).
    pub network: String,
    pub origin: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServerInfo {
    pub bind_ip: String,
    pub local_ip: String,
    pub hostname: String,
    pub local_hostname_origin: Option<String>,
    pub port: u16,
    /// On the most likely network: the first of `addresses`.
    pub origin: String,
    /// Every network it can be reached through; empty without a network.
    pub addresses: Vec<RemoteNetworkAddress>,
    pub ws_url: String,
}

/// What the public addresses are built from, each time they are asked for.
#[derive(Debug, Clone)]
struct ServerAddress {
    bound: SocketAddr,
    hostname: Arc<RwLock<String>>,
}

impl ServerAddress {
    fn info(&self) -> RemoteServerInfo {
        let lan = libretracks_core::lan::local_addresses();
        let local_ip = lan
            .first()
            .map_or(Ipv4Addr::LOCALHOST, |address| address.ip)
            .to_string();
        let hostname = self
            .hostname
            .read()
            .map(|hostname| hostname.clone())
            .unwrap_or_default();
        let port = self.bound.port();
        RemoteServerInfo {
            bind_ip: self.bound.ip().to_string(),
            local_hostname_origin: (!hostname.is_empty())
                .then(|| format!("http://{hostname}.local:{port}")),
            hostname,
            port,
            origin: format!("http://{local_ip}:{port}"),
            addresses: lan
                .into_iter()
                .map(|address| RemoteNetworkAddress {
                    network: address.interface,
                    origin: format!("http://{}:{port}", address.ip),
                })
                .collect(),
            ws_url: format!("ws://{local_ip}:{port}/ws"),
            local_ip,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemoteServerHandle {
    address: ServerAddress,
    events_tx: broadcast::Sender<ServerEvent>,
    command_tx: mpsc::Sender<RemoteCommand>,
    cache: Arc<RwLock<RemoteStateCache>>,
    last_meter_emit_at: Arc<RwLock<Option<Instant>>>,
    shutdown_tx: watch::Sender<bool>,
}

#[derive(Debug)]
pub struct RemoteServerRuntime {
    pub handle: RemoteServerHandle,
    pub command_rx: mpsc::Receiver<RemoteCommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTrackMixUpdate {
    pub track_id: String,
    pub volume: Option<f64>,
    pub pan: Option<f64>,
    pub muted: Option<bool>,
    pub solo: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RemoteCommand {
    Play,
    Pause,
    Stop,
    /// «Fade out y parar»: fade the song out and stop (again = stop now).
    FadeOutStop,
    Seek {
        position_seconds: f64,
    },
    ScheduleMarkerJump {
        target_marker_id: String,
        trigger: String,
        bars: Option<u32>,
        transition: Option<String>,
        duration_seconds: Option<f64>,
    },
    ScheduleRegionJump {
        target_region_id: String,
        trigger: String,
        bars: Option<u32>,
        transition: Option<String>,
        duration_seconds: Option<f64>,
    },
    ToggleVamp {
        mode: String,
        bars: Option<u32>,
    },
    CancelMarkerJump,
    UpdateTrackMixLive {
        track_id: String,
        volume: Option<f64>,
        pan: Option<f64>,
        muted: Option<bool>,
        solo: Option<bool>,
    },
    UpdateTrack {
        track_id: String,
        volume: Option<f64>,
        pan: Option<f64>,
        muted: Option<bool>,
        solo: Option<bool>,
    },
    /// Arrastre del EQ en el remote (plan track-eq-2, E7): solo motor, sin
    /// modelo ni deshacer. `eq: null` lo quita.
    UpdateTrackEqLive {
        track_id: String,
        #[serde(default)]
        eq: Option<libretracks_core::TrackEq>,
    },
    /// RTA del editor de EQ del remote: qué pista analiza el anfitrión
    /// (`None` = apagado). La última que lo pide gana.
    SetTrackEqAnalyzer {
        #[serde(default)]
        track_id: Option<String>,
    },
    /// Confirmar el EQ al soltar: modelo + un paso de deshacer + motor.
    CommitTrackEq {
        track_id: String,
        #[serde(default)]
        eq: Option<libretracks_core::TrackEq>,
    },
    UpdateRegionTranspose {
        region_id: String,
        transpose_semitones: i32,
    },
    /// Realtime master-gain stream during a fader drag on the remote. Bridge
    /// only: forwarded straight to the engine, no model mutation or undo entry.
    UpdateRegionMasterGainLive {
        region_id: String,
        master_gain: f64,
    },
    /// Committed master gain for a song region (fader release on the remote).
    /// Mutates the model and persists, mirroring the desktop master fader.
    UpdateRegionMasterGain {
        region_id: String,
        master_gain: f64,
    },
    UpdateTrackTransposeEnabled {
        track_id: String,
        transpose_enabled: bool,
    },
    UpdateMetronome {
        enabled: Option<bool>,
        volume: Option<f64>,
    },
    UpdateSettings {
        settings: Value,
    },
    /// Pad changes use a dedicated path so selecting a key also asks the audio
    /// engine to load that key's clip, rather than merely persisting settings.
    UpdatePadSettings {
        settings: Value,
    },
    /// Save a layout in LibreTracks' library, new or replacing the one with
    /// that id. The new library reaches every browser as a `layouts` event.
    SaveLayout {
        id: String,
        name: String,
        layout: Value,
    },
    /// Ask Desktop to publish the ambient-pad catalog to connected remotes.
    RequestPadsCatalog,
    /// Video live control (paso 13): `black`, `fadeBlack`, `idle`, `output`.
    VideoLiveAction {
        action: String,
    },
    Ping,
}

#[derive(Debug, Clone)]
enum ServerEvent {
    Snapshot(Value),
    SongView(Value),
    Settings(Value),
    PadsCatalog(Value),
    Meters(Vec<u8>),
    /// Redundancy (step 17): where the backup's remote is, and whether it
    /// took over.
    Redundancy(Value),
    /// The layout library (see [`layouts`]).
    Layouts(Value),
}

#[derive(Debug, Clone, Default)]
struct RemoteStateCache {
    latest_snapshot: Option<Value>,
    latest_song_view: Option<Value>,
    latest_settings: Option<Value>,
    latest_pads_catalog: Option<Value>,
    latest_redundancy: Option<Value>,
    /// The layout library, also served at `/api/layouts`.
    layouts: Option<Value>,
    /// Downloaded languages, served at `/api/languages`.
    languages: Option<Value>,
}

#[derive(Debug, Clone)]
struct AppState {
    events_tx: broadcast::Sender<ServerEvent>,
    command_tx: mpsc::Sender<RemoteCommand>,
    cache: Arc<RwLock<RemoteStateCache>>,
    connection_count: Arc<AtomicU64>,
    address: ServerAddress,
    shutdown_rx: watch::Receiver<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HealthResponse {
    ok: bool,
    clients: u64,
    ws_url: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboundEnvelope<'a> {
    event: &'a str,
    payload: Value,
}

pub async fn spawn_remote_server(
    port: u16,
    static_dir: Option<PathBuf>,
) -> Result<RemoteServerRuntime, io::Error> {
    let hostname = resolve_hostname().unwrap_or_else(|| "libretracks".to_string());
    let bind_addr = SocketAddr::new(DEFAULT_BIND_IP, port);
    let listener = TcpListener::bind(bind_addr).await?;
    let bound_addr = listener.local_addr()?;
    let address = ServerAddress {
        bound: bound_addr,
        hostname: Arc::new(RwLock::new(hostname)),
    };

    let (events_tx, _) = broadcast::channel(256);
    let (command_tx, command_rx) = mpsc::channel(256);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let cache = Arc::new(RwLock::new(RemoteStateCache::default()));
    let connection_count = Arc::new(AtomicU64::new(0));
    let last_meter_emit_at = Arc::new(RwLock::new(None));

    let handle = RemoteServerHandle {
        address: address.clone(),
        events_tx: events_tx.clone(),
        command_tx: command_tx.clone(),
        cache: cache.clone(),
        last_meter_emit_at,
        shutdown_tx,
    };

    let state = AppState {
        events_tx,
        command_tx,
        cache,
        connection_count,
        address,
        shutdown_rx: shutdown_rx.clone(),
    };
    let app = build_router(state, static_dir);

    tokio::spawn(async move {
        let mut stop = shutdown_rx;
        let stopped = async move {
            let _ = stop.wait_for(|stopped| *stopped).await;
        };
        if let Err(error) = serve(listener, app)
            .tcp_nodelay(true)
            .with_graceful_shutdown(stopped)
            .await
        {
            eprintln!("[libretracks-remote] server error: {error}");
        }
    });

    Ok(RemoteServerRuntime { handle, command_rx })
}

impl RemoteServerHandle {
    /// Stops the server: the listener closes (the port is free again) and
    /// every open websocket is dropped. Idempotent.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub fn port(&self) -> u16 {
        self.address.bound.port()
    }

    /// Where to find the server right now: the network may have come up or
    /// changed since it started.
    pub fn info(&self) -> RemoteServerInfo {
        self.address.info()
    }

    /// The `<hostname>.local` the app is answering for on the network,
    /// instead of the system's own name.
    pub fn set_hostname(&self, hostname: &str) {
        if let Ok(mut current) = self.address.hostname.write() {
            *current = hostname.to_string();
        }
    }

    pub fn command_sender(&self) -> &mpsc::Sender<RemoteCommand> {
        &self.command_tx
    }

    pub fn publish_transport_snapshot<T: Serialize>(&self, snapshot: &T) {
        if let Ok(value) = serde_json::to_value(snapshot) {
            if let Ok(mut cache) = self.cache.write() {
                cache.latest_snapshot = Some(value.clone());
            }
            let _ = self.events_tx.send(ServerEvent::Snapshot(value));
        }
    }

    pub fn publish_song_view<T: Serialize>(&self, song_view: &T) {
        if let Ok(value) = serde_json::to_value(song_view) {
            if let Ok(mut cache) = self.cache.write() {
                cache.latest_song_view = Some(value.clone());
            }
            let _ = self.events_tx.send(ServerEvent::SongView(value));
        }
    }

    pub fn publish_settings<T: Serialize>(&self, settings: &T) {
        if let Ok(value) = serde_json::to_value(settings) {
            if let Ok(mut cache) = self.cache.write() {
                cache.latest_settings = Some(value.clone());
            }
            let _ = self.events_tx.send(ServerEvent::Settings(value));
        }
    }

    pub fn publish_pads_catalog<T: Serialize>(&self, catalog: &T) {
        if let Ok(value) = serde_json::to_value(catalog) {
            if let Ok(mut cache) = self.cache.write() {
                cache.latest_pads_catalog = Some(value.clone());
            }
            let _ = self.events_tx.send(ServerEvent::PadsCatalog(value));
        }
    }

    /// The languages downloaded in the app, for browsers that open from now on:
    /// `{ languages: [{ code, remote, eq }], voices: [code] }`.
    pub fn publish_languages(&self, languages: &Value) {
        if let Ok(mut cache) = self.cache.write() {
            cache.languages = Some(languages.clone());
        }
    }

    /// The layout library: to the browsers connected now, and to those that
    /// open later.
    pub fn publish_layouts(&self, layouts: &[LibraryLayout]) {
        let value = json!({ "layouts": layouts });
        if let Ok(mut cache) = self.cache.write() {
            cache.layouts = Some(value.clone());
        }
        let _ = self.events_tx.send(ServerEvent::Layouts(value));
    }

    /// Redundancy (step 17): `{ backupRemoteUrl, handover }`. Cached, so a
    /// browser that connects later learns where the backup is too.
    pub fn publish_redundancy<T: Serialize>(&self, info: &T) {
        if let Ok(value) = serde_json::to_value(info) {
            if let Ok(mut cache) = self.cache.write() {
                cache.latest_redundancy = Some(value.clone());
            }
            let _ = self.events_tx.send(ServerEvent::Redundancy(value));
        }
    }

    /// RTA del editor de EQ (plan track-eq-2, paso 07): `{ trackId, bands }`.
    /// Ya llega a ritmo de medidores y solo cuando cambia: sin limitar aquí.
    pub fn publish_eq_spectrum<T: Serialize>(&self, spectrum: &T) {
        let Ok(payload) = serde_json::to_vec(&json!({
            "event": "eqSpectrum",
            "payload": spectrum
        })) else {
            return;
        };
        let _ = self.events_tx.send(ServerEvent::Meters(payload));
    }

    pub fn publish_meters<T: Serialize>(&self, meters: &T) {
        let Ok(mut guard) = self.last_meter_emit_at.write() else {
            return;
        };
        let now = Instant::now();
        if let Some(last_emit_at) = *guard {
            if now.duration_since(last_emit_at) < METER_FRAME_INTERVAL {
                return;
            }
        }
        *guard = Some(now);

        let Ok(payload) = serde_json::to_vec(&json!({
            "event": "meters",
            "payload": meters
        })) else {
            return;
        };

        let _ = self.events_tx.send(ServerEvent::Meters(payload));
    }
}

fn build_router(state: AppState, static_dir: Option<PathBuf>) -> Router {
    let mut router = Router::new()
        .route(
            "/api/health",
            get({
                let state = state.clone();
                move || async move {
                    Json(HealthResponse {
                        ok: true,
                        clients: state.connection_count.load(Ordering::Relaxed),
                        ws_url: state.address.info().ws_url,
                    })
                }
            }),
        )
        .route(
            "/api/languages",
            get(|State(state): State<AppState>| async move {
                let languages = state.cache.read().ok().and_then(|cache| cache.languages.clone());
                Json(languages.unwrap_or_else(|| json!({ "languages": [], "voices": [] })))
            }),
        )
        .route(
            "/api/layouts",
            get(|State(state): State<AppState>| async move {
                let layouts = state.cache.read().ok().and_then(|cache| cache.layouts.clone());
                Json(layouts.unwrap_or_else(|| json!({ "layouts": [] })))
            }),
        )
        .route("/ws", get(handle_ws_upgrade))
        .with_state(state)
        .layer(CorsLayer::permissive());

    if let Some(static_dir) = static_dir {
        let index_path = static_dir.join("index.html");
        if index_path.exists() {
            router = router
                .route_service("/", ServeFile::new(index_path.clone()))
                .route_service("/index.html", ServeFile::new(index_path.clone()))
                .route_service(
                    "/manifest.json",
                    ServeFile::new(static_dir.join("manifest.json")),
                )
                .nest_service("/assets", ServeDir::new(static_dir.join("assets")))
                // Without this route the page's own fonts got the HTML below
                // and every device fell back to its system font.
                .nest_service("/fonts", ServeDir::new(static_dir.join("fonts")))
                .fallback_service(ServeFile::new(index_path));
        }
    }

    router.fallback(|| async {
        Html(
            "<!doctype html><html><body style=\"font-family: sans-serif; background:#131313; color:#e5e2e1; padding:2rem\">LibreTracks Remote server is running.</body></html>",
        )
    })
}

async fn handle_ws_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: AppState) {
    state.connection_count.fetch_add(1, Ordering::Relaxed);
    let (mut sender, mut receiver) = socket.split();
    let mut events_rx = state.events_tx.subscribe();

    let (latest_snapshot, latest_song_view, latest_settings, latest_pads_catalog, latest_redundancy, latest_layouts) =
        if let Ok(cache) = state.cache.read() {
            (
                cache.latest_snapshot.clone(),
                cache.latest_song_view.clone(),
                cache.latest_settings.clone(),
                cache.latest_pads_catalog.clone(),
                cache.latest_redundancy.clone(),
                cache.layouts.clone(),
            )
        } else {
            (None, None, None, None, None, None)
        };

    if let Some(redundancy) = latest_redundancy {
        let _ = sender
            .send(Message::Text(
                serde_json::to_string(&OutboundEnvelope {
                    event: "redundancy",
                    payload: redundancy,
                })
                .unwrap_or_default(),
            ))
            .await;
    }

    if let Some(layouts) = latest_layouts {
        let _ = sender
            .send(Message::Text(
                serde_json::to_string(&OutboundEnvelope {
                    event: "layouts",
                    payload: layouts,
                })
                .unwrap_or_default(),
            ))
            .await;
    }

    if let Some(snapshot) = latest_snapshot {
        let _ = sender
            .send(Message::Text(
                serde_json::to_string(&OutboundEnvelope {
                    event: "transportSnapshot",
                    payload: snapshot,
                })
                .unwrap_or_default(),
            ))
            .await;
    }
    if let Some(song_view) = latest_song_view {
        let _ = sender
            .send(Message::Text(
                serde_json::to_string(&OutboundEnvelope {
                    event: "songView",
                    payload: song_view,
                })
                .unwrap_or_default(),
            ))
            .await;
    }
    if let Some(settings) = latest_settings {
        let _ = sender
            .send(Message::Text(
                serde_json::to_string(&OutboundEnvelope {
                    event: "settings",
                    payload: settings,
                })
                .unwrap_or_default(),
            ))
            .await;
    }
    if let Some(catalog) = latest_pads_catalog {
        let _ = sender
            .send(Message::Text(
                serde_json::to_string(&OutboundEnvelope {
                    event: "padsCatalog",
                    payload: catalog,
                })
                .unwrap_or_default(),
            ))
            .await;
    }

    let write_task = tokio::spawn(async move {
        loop {
            match events_rx.recv().await {
                Ok(ServerEvent::Snapshot(payload)) => {
                    let _ = sender
                        .send(Message::Text(
                            serde_json::to_string(&OutboundEnvelope {
                                event: "transportSnapshot",
                                payload,
                            })
                            .unwrap_or_default(),
                        ))
                        .await;
                }
                Ok(ServerEvent::SongView(payload)) => {
                    let _ = sender
                        .send(Message::Text(
                            serde_json::to_string(&OutboundEnvelope {
                                event: "songView",
                                payload,
                            })
                            .unwrap_or_default(),
                        ))
                        .await;
                }
                Ok(ServerEvent::Settings(payload)) => {
                    let _ = sender
                        .send(Message::Text(
                            serde_json::to_string(&OutboundEnvelope {
                                event: "settings",
                                payload,
                            })
                            .unwrap_or_default(),
                        ))
                        .await;
                }
                Ok(ServerEvent::Redundancy(payload)) => {
                    let _ = sender
                        .send(Message::Text(
                            serde_json::to_string(&OutboundEnvelope {
                                event: "redundancy",
                                payload,
                            })
                            .unwrap_or_default(),
                        ))
                        .await;
                }
                Ok(ServerEvent::Layouts(payload)) => {
                    let _ = sender
                        .send(Message::Text(
                            serde_json::to_string(&OutboundEnvelope {
                                event: "layouts",
                                payload,
                            })
                            .unwrap_or_default(),
                        ))
                        .await;
                }
                Ok(ServerEvent::PadsCatalog(payload)) => {
                    let _ = sender
                        .send(Message::Text(
                            serde_json::to_string(&OutboundEnvelope {
                                event: "padsCatalog",
                                payload,
                            })
                            .unwrap_or_default(),
                        ))
                        .await;
                }
                Ok(ServerEvent::Meters(payload)) => {
                    if sender.send(Message::Binary(payload.into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut shutdown_rx = state.shutdown_rx.clone();
    loop {
        let message = tokio::select! {
            incoming = receiver.next() => match incoming {
                Some(Ok(message)) => message,
                _ => break,
            },
            _ = shutdown_rx.wait_for(|stopped| *stopped) => break,
        };
        match message {
            Message::Text(text) => {
                if let Ok(command) = serde_json::from_str::<RemoteCommand>(&text) {
                    let _ = state.command_tx.send(command).await;
                }
            }
            Message::Binary(bytes) => {
                if let Ok(text) = String::from_utf8(bytes.to_vec()) {
                    if let Ok(command) = serde_json::from_str::<RemoteCommand>(&text) {
                        let _ = state.command_tx.send(command).await;
                    }
                }
            }
            Message::Close(_) => break,
            Message::Ping(payload) => {
                let _ = state.command_tx.send(RemoteCommand::Ping).await;
                let _ = state.events_tx.send(ServerEvent::Meters(
                    json!({ "event": "pong", "payload": payload })
                        .to_string()
                        .into_bytes(),
                ));
            }
            Message::Pong(_) => {}
        }
    }

    write_task.abort();
    state.connection_count.fetch_sub(1, Ordering::Relaxed);
}

fn resolve_hostname() -> Option<String> {
    let raw_value = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())?;
    let hostname = raw_value.trim().trim_matches('.').to_lowercase();
    if hostname.is_empty() {
        None
    } else {
        Some(hostname)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_hostname_url_follows_the_announced_name() {
        let runtime = spawn_remote_server(0, None).await.expect("server");
        runtime.handle.set_hostname("libretracks-pc");
        let info = runtime.handle.info();
        assert_eq!(info.port, runtime.handle.port());
        assert_eq!(
            info.local_hostname_origin,
            Some(format!("http://libretracks-pc.local:{}", info.port))
        );
        assert_eq!(info.origin, format!("http://{}:{}", info.local_ip, info.port));
    }

    #[tokio::test]
    async fn downloaded_languages_are_served_over_http() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let runtime = spawn_remote_server(0, None).await.expect("server");
        let port = runtime.handle.port();
        let get = || async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let request = "GET /api/languages HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut body = String::new();
            stream.read_to_string(&mut body).await.unwrap();
            body
        };
        assert!(get().await.contains(r#""languages":[]"#));
        runtime.handle.publish_languages(&json!({ "languages": [{ "code": "uk" }], "voices": [] }));
        assert!(get().await.contains(r#""code":"uk""#));
    }

    #[tokio::test]
    async fn the_fonts_of_the_web_app_are_served() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = std::env::temp_dir().join(format!("lt-remote-fonts-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("fonts")).unwrap();
        std::fs::write(dir.join("index.html"), "<html>").unwrap();
        std::fs::write(dir.join("fonts/inter.woff2"), "a font").unwrap();
        let runtime = spawn_remote_server(0, Some(dir)).await.expect("server");
        let address = ("127.0.0.1", runtime.handle.port());
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let request = "GET /fonts/inter.woff2 HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(answer.ends_with("a font"), "{answer}");
    }

    /// Redundancy step 17 C1: a browser that connects after the backup's
    /// remote was published still learns it (from the cache).
    #[tokio::test]
    async fn a_late_client_gets_the_backup_remote_from_the_cache() {
        use futures_util::StreamExt;
        let runtime = spawn_remote_server(0, None).await.expect("server");
        runtime.handle.publish_redundancy(&serde_json::json!({
            "backupRemoteUrl": "http://10.0.0.2:3030",
            "handover": false
        }));
        let url = format!("ws://127.0.0.1:{}/ws", runtime.handle.port());
        let (mut socket, _) = tokio_tungstenite::connect_async(url).await.expect("connect");
        let message = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let message = socket.next().await.expect("open").expect("message");
                if let tokio_tungstenite::tungstenite::Message::Text(text) = message {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    if value["event"] == "redundancy" {
                        return value;
                    }
                }
            }
        })
        .await
        .expect("redundancy event");
        assert_eq!(message["payload"]["backupRemoteUrl"], "http://10.0.0.2:3030");
        assert_eq!(message["payload"]["handover"], false);
    }

    #[tokio::test]
    async fn the_layout_library_reaches_late_and_connected_clients() {
        use futures_util::StreamExt;
        let entry = |id: &str| LibraryLayout {
            id: id.into(),
            name: "Voz".into(),
            updated_at: 1,
            layout: json!({ "tabs": [{}] }),
        };
        let runtime = spawn_remote_server(0, None).await.expect("server");
        runtime.handle.publish_layouts(&[entry("singer")]);
        let url = format!("ws://127.0.0.1:{}/ws", runtime.handle.port());
        let (mut socket, _) = tokio_tungstenite::connect_async(url).await.expect("connect");
        let mut next = async || {
            let message = tokio::time::timeout(Duration::from_secs(5), socket.next()).await;
            let message = message.expect("in time").expect("open").expect("message");
            serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap()
        };
        let first = next().await;
        assert_eq!(first["event"], "layouts");
        assert_eq!(first["payload"]["layouts"][0]["id"], "singer");
        assert_eq!(first["payload"]["layouts"][0]["updatedAt"], 1);
        runtime.handle.publish_layouts(&[entry("singer"), entry("drums")]);
        assert_eq!(next().await["payload"]["layouts"][1]["id"], "drums");
    }

    #[test]
    fn parses_a_layout_save() {
        let command = parse(r#"{"cmd":"saveLayout","id":"a1","name":"Voz","layout":{"tabs":[]}}"#);
        assert!(matches!(command, RemoteCommand::SaveLayout { id, name, .. } if id == "a1" && name == "Voz"));
    }

    // The RemoteCommand enum is the wire contract between the web remote and
    // the desktop. These tests pin the `cmd`-tagged, camelCase JSON shape so a
    // field rename can't silently break the remote control.

    fn parse(json: &str) -> RemoteCommand {
        serde_json::from_str(json).expect("valid RemoteCommand json")
    }

    #[test]
    fn parses_simple_transport_commands() {
        assert!(matches!(parse(r#"{"cmd":"play"}"#), RemoteCommand::Play));
        assert!(matches!(parse(r#"{"cmd":"pause"}"#), RemoteCommand::Pause));
        assert!(matches!(parse(r#"{"cmd":"stop"}"#), RemoteCommand::Stop));
        assert!(matches!(
            parse(r#"{"cmd":"fadeOutStop"}"#),
            RemoteCommand::FadeOutStop
        ));
        assert!(matches!(parse(r#"{"cmd":"ping"}"#), RemoteCommand::Ping));
        assert!(matches!(
            parse(r#"{"cmd":"requestPadsCatalog"}"#),
            RemoteCommand::RequestPadsCatalog
        ));
        assert!(matches!(
            parse(r#"{"cmd":"cancelMarkerJump"}"#),
            RemoteCommand::CancelMarkerJump
        ));
    }

    #[test]
    fn parses_seek_with_camelcase_field() {
        match parse(r#"{"cmd":"seek","positionSeconds":12.5}"#) {
            RemoteCommand::Seek { position_seconds } => {
                assert_eq!(position_seconds, 12.5)
            }
            other => panic!("expected seek, got {other:?}"),
        }
    }

    #[test]
    fn parses_schedule_marker_jump_with_optional_fields() {
        match parse(r#"{"cmd":"scheduleMarkerJump","targetMarkerId":"m1","trigger":"immediate"}"#) {
            RemoteCommand::ScheduleMarkerJump {
                target_marker_id,
                trigger,
                bars,
                transition,
                duration_seconds,
            } => {
                assert_eq!(target_marker_id, "m1");
                assert_eq!(trigger, "immediate");
                assert!(bars.is_none());
                assert!(transition.is_none());
                assert!(duration_seconds.is_none());
            }
            other => panic!("expected scheduleMarkerJump, got {other:?}"),
        }
    }

    #[test]
    fn parses_toggle_vamp_and_region_transpose() {
        match parse(r#"{"cmd":"toggleVamp","mode":"bars","bars":8}"#) {
            RemoteCommand::ToggleVamp { mode, bars } => {
                assert_eq!(mode, "bars");
                assert_eq!(bars, Some(8));
            }
            other => panic!("expected toggleVamp, got {other:?}"),
        }

        match parse(r#"{"cmd":"updateRegionTranspose","regionId":"r1","transposeSemitones":-5}"#) {
            RemoteCommand::UpdateRegionTranspose {
                region_id,
                transpose_semitones,
            } => {
                assert_eq!(region_id, "r1");
                assert_eq!(transpose_semitones, -5);
            }
            other => panic!("expected updateRegionTranspose, got {other:?}"),
        }

        match parse(r#"{"cmd":"updateRegionMasterGainLive","regionId":"r1","masterGain":0.5}"#) {
            RemoteCommand::UpdateRegionMasterGainLive {
                region_id,
                master_gain,
            } => {
                assert_eq!(region_id, "r1");
                assert_eq!(master_gain, 0.5);
            }
            other => panic!("expected updateRegionMasterGainLive, got {other:?}"),
        }

        match parse(r#"{"cmd":"updateRegionMasterGain","regionId":"r1","masterGain":1.25}"#) {
            RemoteCommand::UpdateRegionMasterGain {
                region_id,
                master_gain,
            } => {
                assert_eq!(region_id, "r1");
                assert_eq!(master_gain, 1.25);
            }
            other => panic!("expected updateRegionMasterGain, got {other:?}"),
        }
    }

    #[test]
    fn parses_the_eq_commands_of_the_remote() {
        let eq = r#"{"enabled":true,"bands":[{"enabled":true,"kind":"peak","frequencyHz":800.0,"gainDb":4.0,"q":1.0,"slope":12}]}"#;
        match parse(&format!(r#"{{"cmd":"updateTrackEqLive","trackId":"t1","eq":{eq}}}"#)) {
            RemoteCommand::UpdateTrackEqLive { track_id, eq } => {
                assert_eq!(track_id, "t1");
                assert_eq!(eq.unwrap().bands[0].gain_db, 4.0);
            }
            other => panic!("expected updateTrackEqLive, got {other:?}"),
        }
        match parse(r#"{"cmd":"commitTrackEq","trackId":"t2","eq":null}"#) {
            RemoteCommand::CommitTrackEq { track_id, eq } => {
                assert_eq!(track_id, "t2");
                assert!(eq.is_none());
            }
            other => panic!("expected commitTrackEq, got {other:?}"),
        }
        match parse(r#"{"cmd":"setTrackEqAnalyzer","trackId":"t9"}"#) {
            RemoteCommand::SetTrackEqAnalyzer { track_id } => assert_eq!(track_id.as_deref(), Some("t9")),
            other => panic!("expected setTrackEqAnalyzer, got {other:?}"),
        }
        assert!(matches!(
            parse(r#"{"cmd":"setTrackEqAnalyzer","trackId":null}"#),
            RemoteCommand::SetTrackEqAnalyzer { track_id: None }
        ));
        // Sin clave eq = quitarlo, como en el escritorio.
        assert!(matches!(
            parse(r#"{"cmd":"commitTrackEq","trackId":"t3"}"#),
            RemoteCommand::CommitTrackEq { eq: None, .. }
        ));
        // Y la vuelta: lo que manda el remote (camelCase) es lo que se lee.
        let json = serde_json::to_value(RemoteCommand::CommitTrackEq {
            track_id: "t".into(),
            eq: Some(libretracks_core::TrackEq::default()),
        })
        .unwrap();
        assert_eq!(json["cmd"], "commitTrackEq");
        assert_eq!(json["trackId"], "t");
        assert_eq!(json["eq"]["bands"][1]["frequencyHz"], 100.0);
    }

    #[test]
    fn parses_live_track_mix_update_with_partial_fields() {
        match parse(r#"{"cmd":"updateTrackMixLive","trackId":"t1","volume":0.8,"muted":true}"#) {
            RemoteCommand::UpdateTrackMixLive {
                track_id,
                volume,
                pan,
                muted,
                solo,
            } => {
                assert_eq!(track_id, "t1");
                assert_eq!(volume, Some(0.8));
                assert!(pan.is_none());
                assert_eq!(muted, Some(true));
                assert!(solo.is_none());
            }
            other => panic!("expected updateTrackMixLive, got {other:?}"),
        }
    }

    #[test]
    fn parses_update_settings_with_arbitrary_payload() {
        match parse(r#"{"cmd":"videoLiveAction","action":"black"}"#) {
            RemoteCommand::VideoLiveAction { action } => assert_eq!(action, "black"),
            other => panic!("unexpected command: {other:?}"),
        }
        match parse(r#"{"cmd":"updateSettings","settings":{"metronomeEnabled":true}}"#) {
            RemoteCommand::UpdateSettings { settings } => {
                assert_eq!(settings["metronomeEnabled"], serde_json::json!(true));
            }
            other => panic!("expected updateSettings, got {other:?}"),
        }
    }

    #[test]
    fn parses_update_pad_settings() {
        match parse(r#"{"cmd":"updatePadSettings","settings":{"padKey":7}}"#) {
            RemoteCommand::UpdatePadSettings { settings } => {
                assert_eq!(settings["padKey"], serde_json::json!(7));
            }
            other => panic!("expected updatePadSettings, got {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_command() {
        assert!(serde_json::from_str::<RemoteCommand>(r#"{"cmd":"frobnicate"}"#).is_err());
    }

    #[test]
    fn rejects_missing_required_field() {
        // seek without positionSeconds is invalid.
        assert!(serde_json::from_str::<RemoteCommand>(r#"{"cmd":"seek"}"#).is_err());
    }
}
