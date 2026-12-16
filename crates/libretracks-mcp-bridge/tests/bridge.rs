use std::io::Cursor;
use std::sync::Arc;

use libretracks_mcp::{
    builtin_tools, router, spawn, HttpGuard, McpServer, Role, ServerConfig, ToolRegistry,
};
use libretracks_mcp_bridge::{run, Endpoint, EndpointSource, NOT_RUNNING, TOKEN_REJECTED};
use serde_json::{json, Value};

struct Fixed(Result<Endpoint, String>);
impl EndpointSource for Fixed {
    fn load(&self) -> Result<Endpoint, String> {
        self.0.clone()
    }
}

/// A real server on its own runtime thread; returns its port.
fn start_server() -> u16 {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let registry = ToolRegistry::new();
            let _ = builtin_tools; // catalogue not needed: protocol only
            let server = McpServer::new(registry, ServerConfig::default(), Role::Viewer);
            let app = router(Arc::clone(&server), HttpGuard::new(|| "secret-token-secret-token-secret-0".to_string()));
            let running = spawn(app, [0u16]).await.unwrap();
            tx.send(running.port()).unwrap();
            std::future::pending::<()>().await;
        });
    });
    rx.recv().unwrap()
}

fn lines(out: Vec<u8>) -> Vec<Value> {
    String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).expect(l)).collect()
}

fn feed(input: &[Value], source: &dyn EndpointSource) -> Vec<u8> {
    let text: String = input.iter().map(|v| format!("{v}\n")).collect();
    let mut out = Vec::new();
    run(Cursor::new(text), &mut out, source).unwrap();
    out
}

// C1: requests and answers go round trip, errors included.
#[test]
fn requests_round_trip_including_errors() {
    let port = start_server();
    let source = Fixed(Ok(Endpoint { port, token: "secret-token-secret-token-secret-0".into() }));
    let out = feed(
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"nope"}),
            json!({"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"libretracks://manual"}}),
        ],
        &source,
    );
    let replies = lines(out);
    assert_eq!(replies.len(), 4, "the notification gets no answer");
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "libretracks");
    assert!(replies[1]["result"]["tools"].is_array());
    assert_eq!(replies[2]["error"]["code"], -32601);
    assert!(replies[3]["result"]["contents"][0]["text"].is_string());
}

// C2: no app open -> readable error per request, and the bridge ends normally.
#[test]
fn without_the_app_every_request_gets_a_readable_error() {
    let source = Fixed(Err(NOT_RUNNING.to_string()));
    let replies = lines(feed(
        &[json!({"jsonrpc":"2.0","id":7,"method":"tools/list"}), json!({"jsonrpc":"2.0","method":"ping"})],
        &source,
    ));
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["id"], 7);
    assert!(replies[0]["error"]["message"].as_str().unwrap().contains("Open LibreTracks"));

    // A stale port file (app closed): connection refused gives the same message.
    let dead = Fixed(Ok(Endpoint { port: 1, token: "x".into() }));
    let replies = lines(feed(&[json!({"jsonrpc":"2.0","id":8,"method":"ping"})], &dead));
    assert_eq!(replies[0]["error"]["message"], NOT_RUNNING);
}

// C3: stdout carries JSON-RPC only, one message per line; bad input too.
#[test]
fn stdout_is_only_json_rpc_lines() {
    let port = start_server();
    let source = Fixed(Ok(Endpoint { port, token: "wrong-token-wrong-token-wrong-token".into() }));
    let mut out = Vec::new();
    run(Cursor::new("garbage\n\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n"), &mut out, &source).unwrap();
    let text = String::from_utf8(out).unwrap();
    let parsed: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).expect(l)).collect();
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0]["error"]["code"], -32700);
    assert_eq!(parsed[1]["error"]["message"], TOKEN_REJECTED);
    assert!(parsed.iter().all(|v| v["jsonrpc"] == "2.0"));
}

// The handshake succeeds even with the app closed, so the client does not mark
// the connector as disconnected; real calls still get the readable error.
#[test]
fn initialize_succeeds_while_the_app_is_closed() {
    let source = Fixed(Err(NOT_RUNNING.to_string()));
    let replies = lines(feed(
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        ],
        &source,
    ));
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(replies[0]["error"].is_null());
    assert_eq!(replies[1]["error"]["message"], NOT_RUNNING);
}
