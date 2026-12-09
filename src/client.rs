//! The fleet MCP client: speaks to a member the way the fleet
//! smoke does, and reports what the member actually serves.
//!
//! Session discipline (the fleet's recorded lessons):
//! - `server/discover` opens, for members built discover-first;
//! - otherwise `initialize` at 2026-07-28 with the `_meta`
//!   protocol fields **inside params** (top-level `_meta`
//!   yields empty results). The era guard answers `-32022`
//!   whose data names 2026-07-28 as supported — that is a
//!   *proceeding* session, not a refusal. A `-32022` whose
//!   supported list lacks 2026-07-28 is a true legacy refusal
//!   and is classified as such, never retried around.
//! - every later request also carries the `_meta` fields.
//!
//! Transports: a spawned stdio child, or a unix socket
//! (mesmer's socket-activated shape). Every read is bounded by
//! a timeout; failures are classified, never swallowed.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

pub const MODERN_VERSION: &str = "2026-07-28";

#[derive(Debug, Clone)]
pub struct ToolSurface {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct LiveSurface {
    pub server_name: String,
    pub server_version: String,
    pub protocol_version: String,
    /// discover | initialize
    pub session: String,
    /// stdio | socket-activated
    pub transport: String,
    pub invoked_command: String,
    pub invoked_args: Vec<String>,
    pub socket_path: Option<String>,
    pub tools: Vec<ToolSurface>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientFailure {
    SpawnFailed(String),
    RefusedLegacy { supported: String },
    Timeout(String),
    Closed(String),
    Malformed(String),
    Io(String),
}

impl ClientFailure {
    pub fn kind(&self) -> &'static str {
        match self {
            ClientFailure::SpawnFailed(_) => "spawn-failed",
            ClientFailure::RefusedLegacy { .. } => "refused-legacy",
            ClientFailure::Timeout(_) => "timeout",
            ClientFailure::Closed(_) => "closed",
            ClientFailure::Malformed(_) => "malformed",
            ClientFailure::Io(_) => "io",
        }
    }
    pub fn message(&self) -> String {
        match self {
            ClientFailure::SpawnFailed(m)
            | ClientFailure::Timeout(m)
            | ClientFailure::Closed(m)
            | ClientFailure::Malformed(m)
            | ClientFailure::Io(m) => m.clone(),
            ClientFailure::RefusedLegacy { supported } => {
                format!("server refuses the modern era; supported: {supported}")
            }
        }
    }
}

type ClientResult<T> = Result<T, ClientFailure>;

/// A line-oriented JSON-RPC channel with bounded reads.
struct Channel {
    writer: Box<dyn Write + Send>,
    lines: mpsc::Receiver<String>,
    next_id: i64,
    timeout: Duration,
    _child: Option<Child>,
}

impl Channel {
    fn send(&mut self, frame: &Value) -> ClientResult<()> {
        let mut line =
            serde_json::to_string(frame).map_err(|e| ClientFailure::Io(e.to_string()))?;
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| ClientFailure::Io(format!("write: {e}")))
    }

    fn recv(&self) -> ClientResult<String> {
        self.lines.recv_timeout(self.timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => {
                ClientFailure::Timeout(format!("no response within {:?}", self.timeout))
            }
            mpsc::RecvTimeoutError::Disconnected => {
                ClientFailure::Closed("transport closed".to_string())
            }
        })
    }

    /// One request/response round trip, skipping notifications
    /// and frames for other ids.
    fn rpc(&mut self, method: &str, params: Value) -> ClientResult<Result<Value, Value>> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        loop {
            let line = self.recv()?;
            let frame: Value = serde_json::from_str(&line)
                .map_err(|e| ClientFailure::Malformed(format!("response not JSON: {e}")))?;
            if frame.get("id").and_then(Value::as_i64) != Some(id) {
                continue;
            }
            if let Some(result) = frame.get("result") {
                return Ok(Ok(result.clone()));
            }
            if let Some(error) = frame.get("error") {
                return Ok(Err(error.clone()));
            }
            return Err(ClientFailure::Malformed(
                "response has neither result nor error".to_string(),
            ));
        }
    }

    fn notify(&mut self, method: &str) -> ClientResult<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method}))
    }
}

fn spawn_line_reader<R: std::io::Read + Send + 'static>(read: R) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx.send(line.clone()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    rx
}

fn meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

/// Fetch a member's live surface over a spawned stdio child.
pub fn fetch_stdio(command: &str, args: &[String], timeout: Duration) -> ClientResult<LiveSurface> {
    let mut child = Command::new(command)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ClientFailure::SpawnFailed(format!("spawn {command}: {e}")))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| ClientFailure::SpawnFailed("no stdin".to_string()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ClientFailure::SpawnFailed("no stdout".to_string()))?;
    let lines = spawn_line_reader(stdout);
    let mut ch = Channel {
        writer: Box::new(stdin),
        lines,
        next_id: 0,
        timeout,
        _child: Some(child),
    };
    let mut surface = run_session(&mut ch)?;
    surface.transport = "stdio".to_string();
    surface.invoked_command = command.to_string();
    surface.invoked_args = args.to_vec();
    Ok(surface)
}

/// Fetch a member's live surface over its unix socket
/// (socket-activated members: the service spawns the server on
/// connect; the protocol on the wire is the same line JSON-RPC).
pub fn fetch_socket(path: &str, timeout: Duration) -> ClientResult<LiveSurface> {
    let stream = std::os::unix::net::UnixStream::connect(path)
        .map_err(|e| ClientFailure::SpawnFailed(format!("connect {path}: {e}")))?;
    let read_half = stream
        .try_clone()
        .map_err(|e| ClientFailure::Io(e.to_string()))?;
    let lines = spawn_line_reader(read_half);
    let mut ch = Channel {
        writer: Box::new(stream),
        lines,
        next_id: 0,
        timeout,
        _child: None,
    };
    let mut surface = run_session(&mut ch)?;
    surface.transport = "socket-activated".to_string();
    surface.socket_path = Some(path.to_string());
    Ok(surface)
}

/// The session itself: discover-first, initialize fallback,
/// then tools/list (paginated, bounded).
fn run_session(ch: &mut Channel) -> ClientResult<LiveSurface> {
    let mut server_name = String::new();
    let mut server_version = String::new();
    let mut session = "discover".to_string();

    let discover = ch.rpc("server/discover", json!({"_meta": meta()}))?;
    match discover {
        Ok(result) => {
            let versions = result
                .get("supportedVersions")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !versions.iter().any(|v| v == MODERN_VERSION) {
                return Err(ClientFailure::RefusedLegacy {
                    supported: versions.join(", "),
                });
            }
            // The modern discover document carries serverInfo
            // inside its _meta; older shapes put it at the top.
            let info = result
                .get("_meta")
                .and_then(|m| m.get("io.modelcontextprotocol/serverInfo"))
                .or_else(|| result.get("serverInfo"));
            if let Some(info) = info {
                server_name = info
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                server_version = info
                    .get("version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
        }
        Err(_) => {
            // Not a discover-first server: the initialize shape.
            session = "initialize".to_string();
            let init = ch.rpc(
                "initialize",
                json!({
                    "protocolVersion": MODERN_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "bespoke", "version": env!("CARGO_PKG_VERSION")},
                    "_meta": meta(),
                }),
            )?;
            match init {
                Ok(result) => {
                    if let Some(info) = result.get("serverInfo") {
                        server_name = info
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        server_version = info
                            .get("version")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                    }
                }
                Err(error) => {
                    let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
                    let supported = error
                        .get("data")
                        .and_then(|d| d.get("supported"))
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    if code == -32022 && supported.iter().any(|v| v == MODERN_VERSION) {
                        // The era guard's designed answer: the
                        // requested version IS supported and the
                        // session proceeds.
                    } else if code == -32022 {
                        return Err(ClientFailure::RefusedLegacy {
                            supported: supported.join(", "),
                        });
                    } else {
                        return Err(ClientFailure::Malformed(format!(
                            "initialize error: {error}"
                        )));
                    }
                }
            }
            let _ = ch.notify("notifications/initialized");
        }
    }

    // tools/list, following cursors for a bounded number of pages.
    let mut tools: Vec<ToolSurface> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..16 {
        let mut params = json!({"_meta": meta()});
        if let Some(c) = &cursor {
            params["cursor"] = json!(c);
        }
        let page = ch
            .rpc("tools/list", params)?
            .map_err(|e| ClientFailure::Malformed(format!("tools/list error: {e}")))?;
        if let Some(list) = page.get("tools").and_then(Value::as_array) {
            for t in list {
                tools.push(ToolSurface {
                    name: t
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    description: t
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                });
            }
        }
        cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    if tools.is_empty() {
        return Err(ClientFailure::Malformed(
            "tools/list answered with no tools".to_string(),
        ));
    }
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(LiveSurface {
        server_name,
        server_version,
        protocol_version: MODERN_VERSION.to_string(),
        session,
        transport: String::new(),
        invoked_command: String::new(),
        invoked_args: Vec::new(),
        socket_path: None,
        tools,
    })
}
