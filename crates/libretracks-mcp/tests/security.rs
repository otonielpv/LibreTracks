use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures::future::BoxFuture;
use libretracks_mcp::{
    router, spawn, summarize_args, CallContext, GuardedHandler, HttpGuard, McpRuntime, McpServer,
    PathGuard, Role, ServerConfig, TokenStore, ToolHandler, ToolRegistry, ToolResult,
};
use serde_json::{json, Value};

// C5
#[test]
fn path_guard_accepts_inside_and_rejects_evasions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("session");
    let outside = dir.path().join("outside");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(root.join("sub").join("a.wav"), b"x").unwrap();
    fs::write(outside.join("secret.txt"), b"x").unwrap();
    let guard = PathGuard::from_roots(vec![root.clone()]);

    // Dentro: existente y todavía por crear.
    assert!(guard.check(root.join("sub").join("a.wav").to_str().unwrap()).is_ok());
    assert!(guard.check(root.join("sub").join("new.wav").to_str().unwrap()).is_ok());

    // Fuera de raíz, `..`, relativa, vacía.
    let denied = guard.check(outside.join("secret.txt").to_str().unwrap()).unwrap_err();
    assert!(denied.contains(root.to_str().unwrap()), "message must name the allowed roots: {denied}");
    let dotdot = format!("{}/sub/../../outside/secret.txt", root.display());
    assert!(guard.check(&dotdot).is_err());
    assert!(guard.check("a.wav").is_err());
    assert!(guard.check("").is_err());
    // El prefijo textual no basta: «session-evil» no es «session».
    let sibling = dir.path().join("session-evil");
    fs::create_dir_all(&sibling).unwrap();
    assert!(guard.check(sibling.to_str().unwrap()).is_err());

    // UNC y rutas de dispositivo.
    assert!(guard.check(r"\\server\share\a.wav").is_err());
    assert!(guard.check(r"\\?\C:\Windows\win.ini").is_err());
    assert!(guard.check("//server/share/a.wav").is_err());

    // Unidad distinta (en Windows) o raíz del sistema.
    #[cfg(windows)]
    {
        assert!(guard.check(r"Z:\nowhere\a.wav").is_err());
        assert!(guard.check(r"C:\Windows\win.ini").is_err());
    }
    #[cfg(unix)]
    assert!(guard.check("/etc/passwd").is_err());

    // Un enlace dentro de la raíz que apunta fuera.
    let link = root.join("escape");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&outside, &link).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&outside, &link).is_ok();
    if made {
        let via = link.join("secret.txt");
        assert!(guard.check(via.to_str().unwrap()).is_err(), "symlink escape");
    }
}

// C7
#[test]
fn token_is_long_persistent_regenerable_and_private_to_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp-token");
    let store = TokenStore::load_or_create(path.clone()).unwrap();
    let first = store.get();
    assert!(first.len() >= 64);
    assert_eq!(fs::read_to_string(&path).unwrap().trim(), first);
    // Se conserva entre arranques.
    assert_eq!(TokenStore::load_or_create(path.clone()).unwrap().get(), first);
    let second = store.regenerate().unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(&path).unwrap().trim(), second);
}

#[test]
fn activity_summary_hides_secrets_and_foreign_paths() {
    let dir = tempfile::tempdir().unwrap();
    let guard = PathGuard::from_roots(vec![dir.path().to_path_buf()]);
    let token = "abcdef0123456789abcdef0123456789".to_string();
    let args = json!({
        "name": "Coro",
        "authorization": "Bearer x",
        "note": format!("leaked {token}"),
        "inside": dir.path().join("a.wav").to_str().unwrap(),
        "outside": if cfg!(windows) { r"C:\Users\someone\secret.txt" } else { "/home/someone/secret.txt" },
    });
    let summary = summarize_args(&args, &guard, std::slice::from_ref(&token));
    assert!(!summary.contains(&token));
    assert!(!summary.contains("Bearer x"));
    assert!(!summary.contains("someone"));
    assert!(summary.contains("Coro"));
    assert!(summary.contains("a.wav"));
}

struct Echo;
impl ToolHandler for Echo {
    fn call(&self, name: &str, _args: Value, _ctx: CallContext) -> BoxFuture<'static, ToolResult> {
        let name = name.to_string();
        Box::pin(async move { ToolResult::ok(json!({"ran": name})) })
    }
}

const TOOLS: &str = r#"{"tools":[
 {"name":"edit_it","title":"E","description":"w","set":"repertoire","role":"editor",
  "inputSchema":{"type":"object"},
  "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false}},
 {"name":"read_it","title":"R","description":"r","set":"read","role":"viewer",
  "inputSchema":{"type":"object"},
  "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}}
]}"#;

fn guarded(playing: Arc<AtomicBool>) -> (Arc<McpServer>, Arc<McpRuntime>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let token = Arc::new(TokenStore::load_or_create(dir.path().join("t")).unwrap());
    let paths = PathGuard::from_roots(vec![dir.path().to_path_buf()]);
    let runtime = McpRuntime::new(token, paths, move || playing.load(Ordering::SeqCst));
    let mut registry = ToolRegistry::new();
    registry
        .add(
            libretracks_mcp::parse_tool_file(TOOLS).unwrap(),
            Arc::new(GuardedHandler::new(Arc::new(Echo), runtime.clone())),
        )
        .unwrap();
    (
        McpServer::new(registry, ServerConfig::default(), Role::Editor),
        runtime,
        dir,
    )
}

fn call(name: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}})
}

// C4
#[tokio::test]
async fn live_guard_blocks_edits_while_playing_unless_allowed() {
    let playing = Arc::new(AtomicBool::new(true));
    let (server, runtime, _dir) = guarded(playing.clone());

    let blocked = server.handle_message(call("edit_it")).await.unwrap();
    assert_eq!(blocked["result"]["isError"], true);
    assert!(blocked["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Stop playback first"));
    // Lectura sí pasa mientras suena.
    assert_eq!(server.handle_message(call("read_it")).await.unwrap()["result"]["isError"], false);

    runtime.set_allow_edit_while_playing(true);
    assert_eq!(server.handle_message(call("edit_it")).await.unwrap()["result"]["isError"], false);

    runtime.set_allow_edit_while_playing(false);
    playing.store(false, Ordering::SeqCst);
    assert_eq!(server.handle_message(call("edit_it")).await.unwrap()["result"]["isError"], false);
}

// C8
#[tokio::test]
async fn pause_blocks_every_call_and_nothing_runs() {
    let (server, runtime, _dir) = guarded(Arc::new(AtomicBool::new(false)));
    runtime.set_paused(true);
    for name in ["edit_it", "read_it"] {
        let reply = server.handle_message(call(name)).await.unwrap();
        assert_eq!(reply["result"]["isError"], true);
        assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("IA en pausa"));
    }
    runtime.set_paused(false);
    let ok = server.handle_message(call("read_it")).await.unwrap();
    assert_eq!(ok["result"]["structuredContent"]["ran"], "read_it");

    // Todo queda en el registro, también lo bloqueado, sin el token.
    let log = runtime.activity.recent(10);
    assert_eq!(log.len(), 3);
    let dump = serde_json::to_string(&log).unwrap();
    assert!(!dump.contains(&runtime.token.get()));
}

// C6 + C1 (loopback)
#[tokio::test]
async fn server_listens_only_on_loopback_and_closes_on_stop() {
    let (server, runtime, _dir) = guarded(Arc::new(AtomicBool::new(false)));
    let token = runtime.token.clone();
    let app = router(server, HttpGuard::new(move || token.get()));
    let running = spawn(app, [0]).await.unwrap();
    let port = running.port();

    let connect = |p: u16| std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], p)),
        std::time::Duration::from_millis(500),
    );
    assert!(connect(port).is_ok());

    running.stop().await;
    assert!(connect(port).is_err(), "port must be closed after stop");

    // Encender y apagar varias veces no cuelga.
    for _ in 0..3 {
        let (server, runtime, _dir) = guarded(Arc::new(AtomicBool::new(false)));
        let token = runtime.token.clone();
        let running = spawn(router(server, HttpGuard::new(move || token.get())), [0])
            .await
            .unwrap();
        running.stop().await;
    }
}

#[tokio::test]
async fn busy_port_falls_through_to_the_next_candidate() {
    let (server, runtime, _dir) = guarded(Arc::new(AtomicBool::new(false)));
    let token = runtime.token.clone();
    let first = spawn(router(server.clone(), HttpGuard::new({let t = token.clone(); move || t.get()})), [0]).await.unwrap();
    let taken = first.port();
    let second = spawn(router(server, HttpGuard::new(move || token.get())), [taken, 0]).await.unwrap();
    assert_ne!(second.port(), taken);
    first.stop().await;
    second.stop().await;
}
