use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use futures::future::BoxFuture;
use libretracks_mcp::{
    parse_tool_file, router, CallContext, HttpGuard, McpServer, Role, ServerConfig, ToolHandler,
    ToolRegistry, ToolResult,
};
use serde_json::{json, Value};
use tower::ServiceExt;

const TOOLS: &str = r#"{"tools":[
 {"name":"get_thing","title":"Get","description":"read","set":"read","role":"viewer",
  "inputSchema":{"type":"object","properties":{"n":{"type":"integer","minimum":1}},"required":["n"],"additionalProperties":false},
  "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}},
 {"name":"edit_thing","title":"Edit","description":"write","set":"repertoire","role":"editor",
  "inputSchema":{"type":"object","properties":{}},
  "annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false}},
 {"name":"play_thing","title":"Play","description":"ctl","set":"transport","role":"controller",
  "inputSchema":{"type":"object","properties":{}},
  "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true}},
 {"name":"slow_thing","title":"Slow","description":"slow","set":"read","role":"viewer",
  "inputSchema":{"type":"object","properties":{}},
  "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}},
 {"name":"big_thing","title":"Big","description":"big","set":"read","role":"viewer",
  "inputSchema":{"type":"object","properties":{"size":{"type":"integer"}}},
  "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}}
]}"#;

struct Handler {
    calls: Arc<AtomicUsize>,
}

impl ToolHandler for Handler {
    fn call(&self, name: &str, args: Value, ctx: CallContext) -> BoxFuture<'static, ToolResult> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let name = name.to_string();
        Box::pin(async move {
            match name.as_str() {
                "slow_thing" => {
                    ctx.progress.report(0.5, "halfway");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    ToolResult::ok(json!({"done": true}))
                }
                "big_thing" => {
                    let size = args["size"].as_u64().unwrap_or(10) as usize;
                    ToolResult::ok(json!({"blob": "x".repeat(size)}))
                }
                _ => ToolResult::ok(json!({"ok": name})),
            }
        })
    }
}

fn server(role: Role) -> (Arc<McpServer>, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut registry = ToolRegistry::new();
    registry
        .add(
            parse_tool_file(TOOLS).unwrap(),
            Arc::new(Handler { calls: calls.clone() }),
        )
        .unwrap();
    let config = ServerConfig {
        max_response_bytes: 1000,
        job_wait: Duration::from_millis(50),
        ..ServerConfig::default()
    };
    (McpServer::new(registry, config, role), calls)
}

fn req(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
}

fn names(reply: &Value) -> Vec<String> {
    reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

// C1
#[tokio::test]
async fn initialize_negotiates_version_and_returns_instructions() {
    let (s, _) = server(Role::Editor);
    let reply = s
        .handle_message(req("initialize", json!({"protocolVersion":"2025-06-18"})))
        .await
        .unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    assert!(reply["result"]["capabilities"]["tools"].is_object());
    assert_eq!(reply["result"]["serverInfo"]["name"], "libretracks");
    assert!(reply["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("DATA"));

    let bad = s
        .handle_message(req("initialize", json!({"protocolVersion":"1999-01-01"})))
        .await
        .unwrap();
    // An unknown (newer) version is answered with ours, not refused.
    assert_eq!(bad["result"]["protocolVersion"], "2025-06-18");
    let newer = s
        .handle_message(req("initialize", json!({"protocolVersion":"2025-11-25"})))
        .await
        .unwrap();
    assert_eq!(newer["result"]["protocolVersion"], "2025-06-18");
    let older = s
        .handle_message(req("initialize", json!({"protocolVersion":"2025-03-26"})))
        .await
        .unwrap();
    assert_eq!(older["result"]["protocolVersion"], "2025-03-26");
}

// C2
#[tokio::test]
async fn tools_list_hides_tools_above_role_and_disabled_sets() {
    let (s, _) = server(Role::Viewer);
    let list = names(&s.handle_message(req("tools/list", json!({}))).await.unwrap());
    assert!(list.contains(&"get_thing".to_string()));
    assert!(list.contains(&"get_job".to_string()));
    assert!(!list.contains(&"edit_thing".to_string()));
    assert!(!list.contains(&"play_thing".to_string()));

    s.set_role(Role::Controller);
    let list = names(&s.handle_message(req("tools/list", json!({}))).await.unwrap());
    assert!(list.contains(&"play_thing".to_string()));
    assert!(!list.contains(&"edit_thing".to_string()));

    s.set_role(Role::Editor);
    s.set_enabled_sets(Some(HashSet::from(["read".to_string()])));
    let list = names(&s.handle_message(req("tools/list", json!({}))).await.unwrap());
    assert!(list.contains(&"get_thing".to_string()));
    assert!(!list.contains(&"edit_thing".to_string()));
    assert!(!list.contains(&"play_thing".to_string()));

    // Una tool oculta no se puede llamar aunque se conozca su nombre.
    let call = s
        .handle_message(req("tools/call", json!({"name":"edit_thing","arguments":{}})))
        .await
        .unwrap();
    assert_eq!(call["error"]["code"], -32602);
}

// C3
#[tokio::test]
async fn invalid_arguments_report_the_field_and_skip_the_handler() {
    let (s, calls) = server(Role::Editor);
    for args in [json!({}), json!({"n":"two"}), json!({"n":0}), json!({"n":1,"extra":true})] {
        let reply = s
            .handle_message(req("tools/call", json!({"name":"get_thing","arguments":args})))
            .await
            .unwrap();
        assert_eq!(reply["result"]["isError"], true);
        assert!(reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Invalid arguments"));
    }
    let reply = s
        .handle_message(req("tools/call", json!({"name":"get_thing","arguments":{"n":"two"}})))
        .await
        .unwrap();
    assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("'n'"));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let ok = s
        .handle_message(req("tools/call", json!({"name":"get_thing","arguments":{"n":2}})))
        .await
        .unwrap();
    assert_eq!(ok["result"]["isError"], false);
    assert_eq!(ok["result"]["structuredContent"]["ok"], "get_thing");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

// C4
#[tokio::test]
async fn oversized_results_are_cut_with_a_hint() {
    let (s, _) = server(Role::Editor);
    let small = s
        .handle_message(req("tools/call", json!({"name":"big_thing","arguments":{"size":100}})))
        .await
        .unwrap();
    assert_eq!(small["result"]["structuredContent"]["blob"].as_str().unwrap().len(), 100);

    let big = s
        .handle_message(req("tools/call", json!({"name":"big_thing","arguments":{"size":5000}})))
        .await
        .unwrap();
    let text = big["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.len() <= 1000, "cut response must respect the cap, got {}", text.len());
    let notice: Value = serde_json::from_str(text).unwrap();
    assert_eq!(notice["truncated"], true);
    assert!(notice["hint"].as_str().unwrap().contains("limit"));
    assert!(big["result"].get("structuredContent").is_none());
}

// C5
#[tokio::test]
async fn slow_handlers_become_jobs() {
    let (s, _) = server(Role::Editor);
    let reply = s
        .handle_message(req("tools/call", json!({"name":"slow_thing","arguments":{}})))
        .await
        .unwrap();
    let job = reply["result"]["structuredContent"]["jobId"].as_str().unwrap().to_string();
    assert_eq!(reply["result"]["structuredContent"]["state"], "running");

    let status = s
        .handle_message(req("tools/call", json!({"name":"get_job","arguments":{"jobId":job}})))
        .await
        .unwrap();
    assert_eq!(status["result"]["structuredContent"]["state"], "running");

    tokio::time::sleep(Duration::from_millis(400)).await;
    let done = s
        .handle_message(req("tools/call", json!({"name":"get_job","arguments":{"jobId":job}})))
        .await
        .unwrap();
    assert_eq!(done["result"]["structuredContent"]["state"], "done");
    assert_eq!(done["result"]["structuredContent"]["result"]["done"], true);

    let unknown = s
        .handle_message(req("tools/call", json!({"name":"get_job","arguments":{"jobId":"nope"}})))
        .await
        .unwrap();
    assert_eq!(unknown["result"]["isError"], true);
}

// C6
#[tokio::test]
async fn standard_jsonrpc_errors() {
    let (s, _) = server(Role::Editor);
    let unknown = s.handle_message(req("nope/nothing", json!({}))).await.unwrap();
    assert_eq!(unknown["error"]["code"], -32601);

    let batch = s.handle_message(json!([req("ping", json!({}))])).await.unwrap();
    assert_eq!(batch["error"]["code"], -32600);

    let no_version = s.handle_message(json!({"id":3,"method":"ping"})).await.unwrap();
    assert_eq!(no_version["error"]["code"], -32600);

    assert!(s
        .handle_message(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await
        .is_none());

    let (s, _) = server(Role::Editor);
    let app = router(s, HttpGuard::new(|| "secret".into()));
    let response = app
        .oneshot(post("{not json", Some("secret"), None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["error"]["code"], -32700);
}

// C7
#[test]
fn tool_files_are_validated() {
    let base = |patch: &str| {
        format!(
            r#"{{"tools":[{{"name":"a_tool","title":"T","description":"d","set":"read","role":"viewer",
            "inputSchema":{{"type":"object"}},
            "annotations":{{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}}{patch}}}]}}"#
        )
    };
    assert!(parse_tool_file(&base("")).is_ok());

    for (broken, why) in [
        (r#"{"tools":[{"name":"a_tool","title":"T","description":"d","set":"read","role":"viewer","annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}}]}"#, "inputSchema"),
        (r#"{"tools":[{"name":"a_tool","title":"T","description":"d","set":"read","role":"viewer","inputSchema":{"type":"object"}}]}"#, "annotations"),
        (r#"{"tools":[{"name":"a_tool","title":"T","description":"d","set":"read","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}}]}"#, "role"),
        (r#"{"tools":[{"name":"A Tool","title":"T","description":"d","set":"read","role":"viewer","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}}]}"#, "snake_case"),
        (r#"{"tools":[{"name":"a_tool","title":"T","description":"d","set":"bogus","role":"viewer","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}}]}"#, "set"),
    ] {
        let err = parse_tool_file(broken).unwrap_err().to_string();
        assert!(err.contains(why), "expected '{why}' in: {err}");
    }

    let mut registry = ToolRegistry::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let handler = Arc::new(Handler { calls });
    registry
        .add(parse_tool_file(&base("")).unwrap(), handler.clone())
        .unwrap();
    let dup = registry
        .add(parse_tool_file(&base("")).unwrap(), handler)
        .unwrap_err();
    assert!(dup.to_string().contains("duplicate"));
}

fn post(body: &str, token: Option<&str>, origin: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", "127.0.0.1:4321")
        .header("content-type", "application/json");
    if let Some(t) = token {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }
    if let Some(o) = origin {
        builder = builder.header("origin", o);
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

// Seguridad HTTP (la usa el paso 02)
#[tokio::test]
async fn http_requires_token_and_local_origin_and_host() {
    let (s, _) = server(Role::Editor);
    let app = router(s, HttpGuard::new(|| "secret".into()));
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

    let r = app.clone().oneshot(post(ping, None, None)).await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = app.clone().oneshot(post(ping, Some("wrong"), None)).await.unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = app
        .clone()
        .oneshot(post(ping, Some("secret"), Some("https://evil.example")))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let r = app
        .clone()
        .oneshot(post(ping, Some("secret"), Some("null")))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    let mut rebinding = post(ping, Some("secret"), None);
    rebinding
        .headers_mut()
        .insert("host", "evil.example:80".parse().unwrap());
    assert_eq!(app.clone().oneshot(rebinding).await.unwrap().status(), StatusCode::FORBIDDEN);

    let ok = app
        .clone()
        .oneshot(post(ping, Some("secret"), Some("http://localhost:3000")))
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);

    // initialize abre sesión; DELETE la cierra; GET es 405.
    let init = app
        .clone()
        .oneshot(post(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            Some("secret"),
            None,
        ))
        .await
        .unwrap();
    let session = init.headers()["mcp-session-id"].to_str().unwrap().to_string();

    let get = Request::builder()
        .method("GET")
        .uri("/mcp")
        .header("host", "localhost")
        .header("authorization", "Bearer secret")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.clone().oneshot(get).await.unwrap().status(), StatusCode::METHOD_NOT_ALLOWED);

    let delete = |id: &str| {
        Request::builder()
            .method("DELETE")
            .uri("/mcp")
            .header("host", "127.0.0.1")
            .header("authorization", "Bearer secret")
            .header("mcp-session-id", id.to_string())
            .body(Body::empty())
            .unwrap()
    };
    assert_eq!(app.clone().oneshot(delete(&session)).await.unwrap().status(), StatusCode::OK);
    let mut after = post(ping, Some("secret"), None);
    after.headers_mut().insert("mcp-session-id", session.parse().unwrap());
    assert_eq!(app.clone().oneshot(after).await.unwrap().status(), StatusCode::NOT_FOUND);

    // Una notificación devuelve 202 sin cuerpo.
    let n = app
        .oneshot(post(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, Some("secret"), None))
        .await
        .unwrap();
    assert_eq!(n.status(), StatusCode::ACCEPTED);
}

// Plan mcp-server step 11, C4: resources and prompts over the protocol.
#[tokio::test]
async fn resources_and_prompts_are_served_and_unknown_ones_fail_standardly() {
    let (s, _) = server(Role::Viewer);
    let list = s.handle_message(req("resources/list", json!({}))).await.unwrap();
    let uris: Vec<&str> = list["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["uri"].as_str())
        .collect();
    assert!(uris.contains(&"libretracks://manual"));

    let read = s
        .handle_message(req("resources/read", json!({"uri": "libretracks://manual"})))
        .await
        .unwrap();
    assert!(read["result"]["contents"][0]["text"].as_str().unwrap().contains("section"));

    let missing = s
        .handle_message(req("resources/read", json!({"uri": "libretracks://nope"})))
        .await
        .unwrap();
    assert_eq!(missing["error"]["code"], -32002);
    let no_uri = s.handle_message(req("resources/read", json!({}))).await.unwrap();
    assert_eq!(no_uri["error"]["code"], -32602);

    let prompts = s.handle_message(req("prompts/list", json!({}))).await.unwrap();
    assert!(prompts["result"]["prompts"].as_array().unwrap().len() >= 6);
    let got = s
        .handle_message(req(
            "prompts/get",
            json!({"name": "build_sunday_set", "arguments": {"songs": "Gracia sublime"}}),
        ))
        .await
        .unwrap();
    assert!(got["result"]["messages"][0]["content"]["text"].as_str().unwrap().contains("Gracia sublime"));
    let unknown = s.handle_message(req("prompts/get", json!({"name": "nope"}))).await.unwrap();
    assert_eq!(unknown["error"]["code"], -32602);
}
