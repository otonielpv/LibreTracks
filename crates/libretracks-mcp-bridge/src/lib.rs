//! stdio to HTTP bridge for the LibreTracks MCP server (plan mcp-server, D16).
//!
//! Some clients (Claude Desktop without a remote connector) only speak stdio:
//! they write one JSON-RPC message per line and read the answers the same way.
//! The bridge forwards each line to the app that is running (port and token
//! come from two small files the app keeps in its own data folder) and prints
//! the answer. Only JSON-RPC ever goes to stdout; anything else goes to
//! stderr. If the app is not open, every request is answered with a readable
//! error that says what to do, and the bridge keeps running.

use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

/// The app's bundle identifier: its data folder is named after it.
pub const APP_IDENTIFIER: &str = "com.libretracks.desktop";
const SESSION_HEADER: &str = "mcp-session-id";
/// Tool calls can take up to the server's own job wait plus a margin.
const READ_TIMEOUT: Duration = Duration::from_secs(150);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

pub const NOT_RUNNING: &str =
    "LibreTracks is not reachable. Open LibreTracks and turn on the AI assistant in Settings.";
pub const TOKEN_REJECTED: &str =
    "LibreTracks rejected the access token. Copy it again from Settings > AI assistant.";

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
}

/// Where the port and token come from. A trait so tests do not need files.
pub trait EndpointSource {
    fn load(&self) -> Result<Endpoint, String>;
}

/// The two files the app writes: `mcp-port` while the server runs and `mcp-token`.
pub struct FileEndpoint {
    dir: PathBuf,
}

impl FileEndpoint {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// `LIBRETRACKS_MCP_DIR` if set, else the app's local data folder.
    pub fn default_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("LIBRETRACKS_MCP_DIR").filter(|d| !d.is_empty()) {
            return PathBuf::from(dir);
        }
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_IDENTIFIER)
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

impl EndpointSource for FileEndpoint {
    fn load(&self) -> Result<Endpoint, String> {
        let port = read_trimmed(&self.dir.join("mcp-port"))
            .and_then(|p| p.parse::<u16>().ok())
            .ok_or_else(|| NOT_RUNNING.to_string())?;
        let token = read_trimmed(&self.dir.join("mcp-token")).ok_or_else(|| NOT_RUNNING.to_string())?;
        Ok(Endpoint { port, token })
    }
}

#[derive(Debug)]
pub struct HttpReply {
    pub status: u16,
    pub session: Option<String>,
    pub body: String,
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(line_end) = data.windows(2).position(|w| w == b"\r\n") else { break };
        let size = std::str::from_utf8(&data[..line_end])
            .ok()
            .and_then(|s| usize::from_str_radix(s.split(';').next().unwrap_or("").trim(), 16).ok())
            .unwrap_or(0);
        data = &data[line_end + 2..];
        if size == 0 || data.len() < size {
            break;
        }
        out.extend_from_slice(&data[..size]);
        data = data.get(size + 2..).unwrap_or(&[]);
    }
    out
}

/// One POST to the app. Loopback only, so plain HTTP/1.1 over a socket.
pub fn post(endpoint: &Endpoint, session: Option<&str>, body: &str) -> io::Result<HttpReply> {
    let address = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
        endpoint.port,
        endpoint.token,
        body.len()
    );
    if let Some(id) = session {
        request.push_str(&format!("Mcp-Session-Id: {id}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "incomplete HTTP answer"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad HTTP status"))?;
    let mut session = None;
    let mut chunked = false;
    for line in lines {
        let lower = line.to_lowercase();
        if let Some(value) = lower.strip_prefix(&format!("{SESSION_HEADER}:")) {
            // Keep the original case of the value.
            let original = &line[line.len() - value.len()..];
            session = Some(original.trim().to_string());
        } else if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        }
    }
    let body_bytes = &raw[split + 4..];
    let body = if chunked { decode_chunked(body_bytes) } else { body_bytes.to_vec() };
    Ok(HttpReply { status, session, body: String::from_utf8_lossy(&body).to_string() })
}

/// Longest the handshake waits for the app before it is answered locally.
const INITIALIZE_GRACE: Duration = Duration::from_secs(3);

/// The handshake answer used while the app is closed. Echoes the client's
/// protocol version so the client accepts it.
fn offline_initialize(id: &Value, message: &Value) -> String {
    let version = message
        .pointer("/params/protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("2025-03-26");
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": "libretracks", "version": env!("CARGO_PKG_VERSION")}
        }
    })
    .to_string()
}

fn error_line(id: &Value, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": message}}).to_string()
}

/// How long the real bridge waits for the app to come back (a restart, a port
/// change) before telling the client it is not reachable.
pub const RESTART_GRACE: Duration = Duration::from_secs(20);
const RETRY_EVERY: Duration = Duration::from_millis(500);

/// Load the endpoint and POST, retrying until `grace` has passed while the app
/// is not there. The port is read again on every attempt, so a restart that
/// lands on another port is followed. Err carries the text for the client.
fn forward(
    source: &dyn EndpointSource,
    session: Option<&str>,
    line: &str,
    grace: Duration,
) -> Result<HttpReply, String> {
    let deadline = std::time::Instant::now() + grace;
    loop {
        let failure = match source.load() {
            Ok(endpoint) => match post(&endpoint, session, line) {
                Ok(reply) => return Ok(reply),
                Err(error) => {
                    eprintln!("libretracks-mcp-bridge: {error}");
                    NOT_RUNNING.to_string()
                }
            },
            Err(text) => text,
        };
        if std::time::Instant::now() >= deadline {
            return Err(failure);
        }
        std::thread::sleep(RETRY_EVERY);
    }
}

/// Read messages from `input`, forward them, write answers to `output`.
/// Returns when the input ends. Does not wait for a missing app.
pub fn run(input: impl BufRead, output: impl Write, source: &dyn EndpointSource) -> io::Result<()> {
    run_with_grace(input, output, source, Duration::ZERO)
}

pub fn run_with_grace(
    input: impl BufRead,
    mut output: impl Write,
    source: &dyn EndpointSource,
    grace: Duration,
) -> io::Result<()> {
    let mut session: Option<String> = None;
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                let reply = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}});
                writeln!(output, "{reply}")?;
                output.flush()?;
                continue;
            }
        };
        let id = message.get("id").cloned();
        let is_initialize = message.get("method").and_then(Value::as_str) == Some("initialize");
        // A notification has no id: nothing is answered, whatever happens.
        let fail = |text: &str, output: &mut dyn Write| -> io::Result<()> {
            if let Some(id) = &id {
                writeln!(output, "{}", error_line(id, text))?;
                output.flush()?;
            }
            Ok(())
        };

        // `initialize` must never fail: a client marks the whole connector as
        // disconnected (and asks the user to reconnect it) if the handshake
        // errors, and it only connects once at startup, usually before the app
        // is open. Wait briefly for the app, then answer the handshake locally;
        // the real tools are reachable as soon as the app is up.
        let first_grace = if is_initialize { grace.min(INITIALIZE_GRACE) } else { grace };
        let mut reply = match forward(source, session.as_deref(), &line, first_grace) {
            Ok(r) => r,
            Err(_) if is_initialize => {
                if let Some(id) = &id {
                    writeln!(output, "{}", offline_initialize(id, &message))?;
                    output.flush()?;
                }
                continue;
            }
            Err(text) => {
                fail(&text, &mut output)?;
                continue;
            }
        };
        // The app was restarted: its sessions are gone but it accepts requests
        // without one, so drop ours and repeat the call instead of failing it.
        if reply.status == 404 && session.is_some() {
            session = None;
            reply = match forward(source, None, &line, grace) {
                Ok(r) => r,
                Err(text) => {
                    fail(&text, &mut output)?;
                    continue;
                }
            };
        }
        match reply.status {
            200 => {
                if is_initialize {
                    session = reply.session.clone().or(session);
                }
                // One line per message: re-serialize so a pretty body cannot break framing.
                match serde_json::from_str::<Value>(&reply.body) {
                    Ok(value) => {
                        writeln!(output, "{value}")?;
                        output.flush()?;
                    }
                    Err(_) => fail("LibreTracks sent an answer that is not JSON", &mut output)?,
                }
            }
            202 => {}
            401 => fail(TOKEN_REJECTED, &mut output)?,
            other => fail(&format!("LibreTracks answered HTTP {other}"), &mut output)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn chunked_bodies_are_decoded() {
        let body = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(body), b"hello world");
        assert_eq!(decode_chunked(b""), b"");
    }

    #[test]
    fn the_file_source_needs_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = FileEndpoint::new(dir.path().to_path_buf());
        assert_eq!(source.load().unwrap_err(), NOT_RUNNING);
        std::fs::write(dir.path().join("mcp-token"), "tok\n").unwrap();
        assert!(source.load().is_err());
        std::fs::write(dir.path().join("mcp-port"), "3040\n").unwrap();
        assert_eq!(source.load().unwrap(), Endpoint { port: 3040, token: "tok".into() });
        std::fs::write(dir.path().join("mcp-port"), "not a port").unwrap();
        assert!(source.load().is_err());
    }
}
