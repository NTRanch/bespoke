//! The MCP Apps surface's protocol proof (SEP-1865), in the
//! gunsmith pilot's `tests/apps.rs` shape.
//!
//! A scripted client drives the real binary over stdio through
//! two sessions against a fixture fleet:
//! - Session A declares `io.modelcontextprotocol/ui` in its
//!   client capabilities: discover must advertise the extension
//!   back, the dashboard must be listable and readable as a
//!   `ui://` resource with the Apps MIME type, and
//!   `fleet_census` must carry the `_meta.ui.resourceUri` link.
//! - Session B withholds the extension: `fleet_census` must
//!   still return the complete census as ordinary text, byte-
//!   identical to session A's — the App is an enhancement,
//!   never the only path.
//!
//! Plus adversarial reads: an unknown `ui://` URI is a typed
//! refusal, and a read without a URI is refused at the guard.
//! (The markup-breakout case is the unit test in `src/app.rs`.)

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use rmcp::ServerHandler;
use serde_json::{Value, json};

use bespoke::Config;
use bespoke::app;
use bespoke::server::BespokeServer;

const TIMEOUT: Duration = Duration::from_secs(60);

// ---------- fixture fleet ----------

fn fixture_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("bespoke-apps-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn card_json() -> String {
    json!({
        "name": "Alpha",
        "description": "fixture member.",
        "version": "1.2.3",
        "capabilities": {"extensions": [{
            "uri": "https://qompass.ai/extensions/mcp-interface/v1",
            "required": false,
            "params": {
                "implementation": "rmcp",
                "interface": "mcp",
                "invocation": {"command": "/bin/true", "args": [], "transport": "stdio",
                               "protocolEra": "2026-07-28"},
                "tools": [],
            },
        }], "pushNotifications": false, "streaming": false},
        "defaultInputModes": ["application/json"],
        "defaultOutputModes": ["application/json"],
        "skills": [],
        "supportedInterfaces": [{
            "url": "/bin/true",
            "protocolBinding": "https://qompass.ai/extensions/mcp-interface/v1",
            "protocolVersion": "1.0",
        }],
    })
    .to_string()
}

/// One installed member, `alpha`, named in the fixture roster;
/// empty mirror / skills roots so the census is exactly this
/// fixture (plus one fixture skill for the skill census).
fn build_fleet(tag: &str) -> PathBuf {
    let root = fixture_root(tag);
    let alpha = root.join("opt").join("alpha");
    write(&alpha.join("bin").join("alpha"), "#!/bin/sh\n");
    write(&alpha.join("specs").join("agent-card.json"), &card_json());
    write(
        &root.join("bespoke-roster.md"),
        "# ROSTER\n\n## 1. Per-member sections\n\n### alpha — INSTALLED\n",
    );
    write(
        &root
            .join("custom-skills")
            .join("local-alpha")
            .join("SKILL.md"),
        "---\nname: local-alpha\ndescription: fixture skill.\n---\n\n# Alpha\n",
    );
    for dir in [root.join("mirrors"), root.join("state")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    root
}

fn fixture_config(root: &Path) -> Config {
    Config {
        opt_root: root.join("opt"),
        roster_path: root.join("bespoke-roster.md"),
        mirror_root: root.join("mirrors"),
        catalogue_root: root.join("boudoir"),
        skills_roots: vec![root.join("custom-skills")],
        trim_roots: vec![root.to_path_buf()],
        state_dir: root.join("state"),
        home: root.to_path_buf(),
    }
}

// ---------- scripted client ----------

struct Session {
    stdin: std::process::ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: i64,
    _child: Child,
}

fn spawn_server(root: &Path) -> Session {
    let mut child = Command::new(env!("CARGO_BIN_EXE_bespoke"))
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("BESPOKE_OPT_ROOT", root.join("opt"))
        .env("BESPOKE_ROSTER", root.join("bespoke-roster.md"))
        .env("BESPOKE_MIRROR_ROOT", root.join("mirrors"))
        .env("BESPOKE_STATE_DIR", root.join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn bespoke");
    let stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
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
    Session {
        stdin,
        lines: rx,
        next_id: 0,
        _child: child,
    }
}

fn meta(client_capabilities: Value) -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": client_capabilities,
    })
}

impl Session {
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let mut line = serde_json::to_string(&frame).unwrap();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).unwrap();
        self.stdin.flush().unwrap();
        loop {
            let line = self
                .lines
                .recv_timeout(TIMEOUT)
                .unwrap_or_else(|_| panic!("no response to {method} within {TIMEOUT:?}"));
            let frame: Value = serde_json::from_str(&line).expect("response is JSON");
            if frame.get("id").and_then(Value::as_i64) == Some(id) {
                return frame;
            }
        }
    }

    fn discover(&mut self, client_capabilities: Value) -> Value {
        let frame = self.rpc(
            "server/discover",
            json!({"_meta": meta(client_capabilities)}),
        );
        assert!(frame.get("result").is_some(), "discover failed: {frame}");
        frame["result"].clone()
    }

    /// The census call's raw text result (the degradation proof
    /// compares these strings byte for byte).
    fn call_census_text(&mut self, client_capabilities: &Value) -> String {
        let frame = self.rpc(
            "tools/call",
            json!({
                "name": "fleet_census",
                "arguments": {},
                "_meta": meta(client_capabilities.clone()),
            }),
        );
        let result = frame
            .get("result")
            .unwrap_or_else(|| panic!("no result: {frame}"));
        assert_ne!(
            result.get("isError").and_then(Value::as_bool),
            Some(true),
            "fleet_census errored: {frame}"
        );
        result["content"][0]["text"]
            .as_str()
            .expect("text content")
            .to_string()
    }
}

// ---------- validation half ----------

#[test]
fn capabilities_advertise_the_apps_extension() {
    let root = build_fleet("caps");
    let server = BespokeServer::new(fixture_config(&root));
    let info = server.get_info();
    let caps = &info.capabilities;
    assert!(caps.tools.is_some(), "tools capability kept");
    assert!(caps.resources.is_some(), "resources capability added");
    let extensions = caps.extensions.as_ref().expect("extensions advertised");
    let ui = extensions
        .get(app::UI_EXTENSION_ID)
        .expect("Apps extension advertised");
    assert_eq!(ui["mimeTypes"], json!([app::APP_MIME_TYPE]));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dashboard_renders_the_fixture_fleet() {
    let root = build_fleet("render");
    let html = app::render_dashboard(&fixture_config(&root)).expect("render");
    assert!(html.contains("Fleet census"), "page title present");
    assert!(html.contains("\"name\":\"alpha\""), "member in payload");
    assert!(
        html.contains("\"skill_count\":1"),
        "skill census counts in payload"
    );
    assert!(
        !html.contains("src=\"http"),
        "no external resources: the CSP promise is kept by construction"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn apps_session_negotiates_fetches_and_falls_back() {
    let root = build_fleet("proto");
    let ui_caps = json!({
        "io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]}
    });

    // Session A — the client declares the Apps extension.
    let mut a = spawn_server(&root);
    let discovered = a.discover(ui_caps.clone());
    let extensions = &discovered["capabilities"]["extensions"];
    assert_eq!(
        extensions["io.modelcontextprotocol/ui"]["mimeTypes"],
        json!(["text/html;profile=mcp-app"]),
        "discover advertises the Apps extension: {discovered}"
    );
    assert!(
        discovered["capabilities"]["resources"].is_object(),
        "resources capability advertised"
    );

    let frame = a.rpc("resources/list", json!({"_meta": meta(ui_caps.clone())}));
    let resources = frame["result"]["resources"]
        .as_array()
        .expect("resources array");
    assert_eq!(resources.len(), 1, "exactly the dashboard resource");
    let resource = &resources[0];
    assert_eq!(resource["uri"], app::DASHBOARD_URI);
    assert_eq!(resource["mimeType"], app::APP_MIME_TYPE);
    assert_eq!(
        resource["_meta"]["ui"]["csp"]["connectDomains"],
        json!([]),
        "resource _meta.ui carries the no-external-origins CSP"
    );

    let frame = a.rpc(
        "resources/read",
        json!({"uri": app::DASHBOARD_URI, "_meta": meta(ui_caps.clone())}),
    );
    let contents = frame["result"]["contents"]
        .as_array()
        .expect("contents array");
    assert_eq!(contents.len(), 1);
    assert_eq!(contents[0]["mimeType"], app::APP_MIME_TYPE);
    let html = contents[0]["text"].as_str().expect("html text");
    assert!(
        html.contains("\"name\":\"alpha\""),
        "dashboard is live data"
    );
    assert!(html.contains("id=\"census-data\""), "payload block present");

    let frame = a.rpc("tools/list", json!({"_meta": meta(ui_caps.clone())}));
    let tools = frame["result"]["tools"].as_array().expect("tools array");
    let census_tool = tools
        .iter()
        .find(|t| t["name"] == "fleet_census")
        .expect("fleet_census served");
    assert_eq!(
        census_tool["_meta"]["ui"]["resourceUri"],
        app::DASHBOARD_URI,
        "the tool links its App resource"
    );

    let text_a = a.call_census_text(&ui_caps);
    let census_a: Value = serde_json::from_str(&text_a).expect("census text is JSON");
    assert_eq!(census_a["member_count"], 1);
    assert_eq!(census_a["members"][0]["name"], "alpha");
    drop(a);

    // Session B — the client withholds the extension entirely.
    let mut b = spawn_server(&root);
    b.discover(json!({}));
    let text_b = b.call_census_text(&json!({}));
    assert_eq!(
        text_a, text_b,
        "the text census is byte-identical with and without the extension"
    );
    drop(b);
    let _ = std::fs::remove_dir_all(&root);
}

// ---------- adversarial half ----------

#[test]
fn unknown_resource_read_is_a_typed_refusal() {
    let root = build_fleet("refusal");
    let mut s = spawn_server(&root);
    s.discover(json!({}));
    let frame = s.rpc(
        "resources/read",
        json!({"uri": "ui://bespoke/nope", "_meta": meta(json!({}))}),
    );
    let error = frame.get("error").expect("error frame");
    assert_eq!(error["code"], -32602, "invalid params: {frame}");
    assert!(
        error["message"]
            .as_str()
            .unwrap_or("")
            .contains("unknown resource"),
        "message names the refusal: {frame}"
    );
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn read_without_uri_is_refused_at_the_guard() {
    let root = build_fleet("guard");
    let mut s = spawn_server(&root);
    s.discover(json!({}));
    let frame = s.rpc("resources/read", json!({"_meta": meta(json!({}))}));
    let error = frame.get("error").expect("error frame");
    assert_eq!(error["code"], -32602, "guard params error: {frame}");
    assert_eq!(error["message"], "resources/read requires a uri");
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}
