//! Transporte Streamable HTTP (`POST /mcp`) con la guarda de seguridad (D6).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use serde_json::Value;

use crate::server::{parse_error_response, McpServer};

const SESSION_HEADER: &str = "mcp-session-id";

/// Comprobaciones previas a cualquier mensaje: `Host`, `Origin` y token.
#[derive(Clone)]
pub struct HttpGuard {
    token: Arc<dyn Fn() -> String + Send + Sync>,
}

impl HttpGuard {
    /// `token` se consulta en cada petición para que regenerarlo invalide el
    /// anterior sin reiniciar el servidor.
    pub fn new(token: impl Fn() -> String + Send + Sync + 'static) -> Self {
        Self {
            token: Arc::new(token),
        }
    }

    fn check(&self, headers: &HeaderMap) -> Result<(), StatusCode> {
        let host = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .ok_or(StatusCode::FORBIDDEN)?;
        if !is_loopback_authority(host) {
            return Err(StatusCode::FORBIDDEN);
        }
        if let Some(origin) = headers.get(header::ORIGIN) {
            let origin = origin.to_str().map_err(|_| StatusCode::FORBIDDEN)?;
            if !is_loopback_origin(origin) {
                return Err(StatusCode::FORBIDDEN);
            }
        }
        let expected = (self.token)();
        let provided = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or("");
        if expected.is_empty() || !constant_time_eq(provided.as_bytes(), expected.as_bytes()) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        Ok(())
    }
}

/// Comparación en tiempo constante respecto al contenido.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = (a.len() ^ b.len()) as u8;
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= x ^ y;
    }
    diff == 0
}

fn host_part(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        // [::1]:puerto
        return rest.split(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

fn is_loopback_authority(authority: &str) -> bool {
    matches!(host_part(authority), "127.0.0.1" | "localhost" | "::1")
}

fn is_loopback_origin(origin: &str) -> bool {
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false; // incluye "null"
    };
    if scheme != "http" && scheme != "https" {
        return false;
    }
    is_loopback_authority(rest.split('/').next().unwrap_or(""))
}

#[derive(Clone)]
struct HttpState {
    server: Arc<McpServer>,
    guard: HttpGuard,
}

pub fn router(server: Arc<McpServer>, guard: HttpGuard) -> Router {
    Router::new()
        .route("/mcp", post(post_mcp).get(get_mcp).delete(delete_mcp))
        .with_state(HttpState { server, guard })
}

async fn get_mcp(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if let Err(code) = state.guard.check(&headers) {
        return code.into_response();
    }
    // Sin flujo de servidor a cliente (todavía): 405 como pide el protocolo.
    let mut response = StatusCode::METHOD_NOT_ALLOWED.into_response();
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("POST, DELETE"));
    response
}

async fn delete_mcp(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if let Err(code) = state.guard.check(&headers) {
        return code.into_response();
    }
    match headers.get(SESSION_HEADER).and_then(|v| v.to_str().ok()) {
        Some(id) if state.server.close_session(id) => StatusCode::OK.into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn post_mcp(State(state): State<HttpState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(code) = state.guard.check(&headers) {
        return code.into_response();
    }
    if let Some(id) = headers.get(SESSION_HEADER).and_then(|v| v.to_str().ok()) {
        if !state.server.has_session(id) {
            return StatusCode::NOT_FOUND.into_response();
        }
    }
    let message: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return json_response(StatusCode::BAD_REQUEST, &parse_error_response(), None),
    };
    let is_initialize = message.get("method").and_then(Value::as_str) == Some("initialize");
    match state.server.handle_message(message).await {
        None => StatusCode::ACCEPTED.into_response(),
        Some(reply) => {
            let session = (is_initialize && reply.get("result").is_some())
                .then(|| state.server.open_session());
            json_response(StatusCode::OK, &reply, session)
        }
    }
}

fn json_response(status: StatusCode, body: &Value, session: Option<String>) -> Response {
    let mut response = (status, body.to_string()).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Some(id) = session {
        if let Ok(value) = HeaderValue::from_str(&id) {
            response
                .headers_mut()
                .insert(HeaderName::from_static(SESSION_HEADER), value);
        }
    }
    response
}
