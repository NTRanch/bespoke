//! The scripted-client proof for the Events extension adoption
//! (SEP-3415, poll mode only), spoken to the real binary over
//! stdio with the fleet session discipline (`server/discover`
//! opens; every request carries the `_meta` protocol fields
//! inside params; events requests additionally declare the
//! extension in their per-request client capabilities).
//!
//! The scenario, against a one-member fixture fleet:
//! subscribe (bootstrap poll) → change the member's card so its
//! verdict flips to disagreeing → poll the event back on both
//! event types → poll again and get nothing (no event is
//! fabricated for a no-change census) → restore the card →
//! resume from the ORIGINAL cursor and receive the whole
//! backlog in order → the error shapes (unknown type, bad
//! cursor) and the member filter behave as specified.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(30);

fn fixture_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("bespoke-events-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Bespoke's card shape (the battery's `card_json` form).
fn card_json(version: &str) -> String {
    json!({
        "name": "Alpha",
        "description": "alpha fixture member.",
        "version": version,
        "capabilities": {"extensions": [{
            "uri": "https://qompass.ai/extensions/mcp-interface/v1",
            "required": false,
            "description": "fixture",
            "params": {
                "implementation": "rmcp",
                "interface": "mcp",
                "invocation": {
                    "command": "/bin/true",
                    "args": [],
                    "transport": "stdio",
                    "protocolEra": "2026-07-28",
                },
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

const ROSTER: &str = "# ROSTER\n\n## 1. Per-member sections\n\n\
### alpha — INSTALLED\n";

struct Fixture {
    root: PathBuf,
    card_path: PathBuf,
}

fn fixture() -> Fixture {
    let root = fixture_root("proof");
    let opt = root.join("opt");
    // The bin lands before the card so the card is the newer
    // file (an older card would read stale-suspect, by design).
    write(&opt.join("alpha").join("bin").join("alpha"), "#!/bin/sh\n");
    let card_path = opt.join("alpha").join("specs").join("agent-card.json");
    write(&card_path, &card_json("1.0.0"));
    write(
        &opt.join("alpha").join("specs").join("server.json"),
        &json!({"name": "io.github.NTRanch/alpha", "version": "1.0.0"}).to_string(),
    );
    write(&root.join("bespoke-roster.md"), ROSTER);
    std::fs::create_dir_all(root.join("custom-skills")).unwrap();
    std::fs::create_dir_all(root.join("mirrors")).unwrap();
    std::fs::create_dir_all(root.join("boudoir")).unwrap();
    std::fs::create_dir_all(root.join("state")).unwrap();
    Fixture { root, card_path }
}

/// A line-oriented JSON-RPC channel to the spawned server.
struct Channel {
    writer: std::process::ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: i64,
    child: Child,
}

impl Channel {
    fn spawn(fx: &Fixture) -> Channel {
        let bin = env!("CARGO_BIN_EXE_bespoke");
        let mut child = Command::new(bin)
            // Never the operator's live config file.
            .env("XDG_CONFIG_HOME", fx.root.join("xdg-config"))
            .arg("--opt-root")
            .arg(fx.root.join("opt"))
            .arg("--roster")
            .arg(fx.root.join("bespoke-roster.md"))
            .arg("--state-dir")
            .arg(fx.root.join("state"))
            .arg("--skills-root")
            .arg(fx.root.join("custom-skills"))
            .arg("--mirror-root")
            .arg(fx.root.join("mirrors"))
            .arg("--catalogue-root")
            .arg(fx.root.join("boudoir"))
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn bespoke");
        let writer = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        if tx.send(line.clone()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Channel {
            writer,
            lines: rx,
            next_id: 0,
            child,
        }
    }

    fn rpc(&mut self, method: &str, mut params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        if !params.is_object() {
            params = json!({});
        }
        params["_meta"] = if method.starts_with("events/") {
            json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {
                    "extensions": {"io.modelcontextprotocol/events": {}},
                },
            })
        } else {
            json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
            })
        };
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let mut line = frame.to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes()).unwrap();
        self.writer.flush().unwrap();
        let deadline = std::time::Instant::now() + TIMEOUT;
        loop {
            let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
                panic!("timeout waiting for {method} response");
            };
            let text = self
                .lines
                .recv_timeout(remaining)
                .unwrap_or_else(|_| panic!("channel closed waiting for {method}"));
            let Ok(v) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            if v.get("id").and_then(Value::as_i64) == Some(id) {
                return v;
            }
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn poll(ch: &mut Channel, name: &str, cursor: Value) -> Value {
    ch.rpc("events/poll", json!({"name": name, "cursor": cursor}))
}

#[test]
fn events_poll_mode_end_to_end() {
    let fx = fixture();
    let mut ch = Channel::spawn(&fx);

    // 1. Discover advertises the extension with empty settings.
    let discover = ch.rpc("server/discover", json!({}));
    let extensions = &discover["result"]["capabilities"]["extensions"];
    assert_eq!(
        extensions["io.modelcontextprotocol/events"],
        json!({}),
        "discover must advertise the events extension: {discover}"
    );

    // 2. events/list names the two types, poll delivery only.
    let list = ch.rpc("events/list", json!({}));
    assert_eq!(list["result"]["resultType"], "complete");
    let types = list["result"]["events"].as_array().unwrap();
    let names: Vec<&str> = types.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, ["fleet.census.changed", "fleet.drift.transition"]);
    for t in types {
        assert_eq!(t["delivery"], json!(["poll"]), "{t}");
    }

    // 3. Bootstrap polls: no events, fresh cursors at the head.
    let boot = poll(&mut ch, "fleet.census.changed", Value::Null);
    assert_eq!(boot["result"]["events"], json!([]), "{boot}");
    assert_eq!(boot["result"]["truncated"], false);
    assert_eq!(boot["result"]["hasMore"], false);
    assert_eq!(boot["result"]["nextPollMs"], 30000);
    let census_cursor = boot["result"]["cursor"].as_str().unwrap().to_string();
    assert!(census_cursor.starts_with("bsev1:"), "{census_cursor}");
    let boot = poll(&mut ch, "fleet.drift.transition", Value::Null);
    let drift_cursor = boot["result"]["cursor"].as_str().unwrap().to_string();

    // 4. A no-change census fabricates nothing.
    let again = poll(&mut ch, "fleet.census.changed", json!(census_cursor));
    assert_eq!(again["result"]["events"], json!([]), "{again}");
    assert_eq!(again["result"]["cursor"], json!(census_cursor));

    // 5. Flip the card verdict: card version no longer matches
    // server.json — the census card state becomes `disagreeing`.
    write(&fx.card_path, &card_json("1.0.1"));

    // 6. The census class delivers the verdict change.
    let got = poll(&mut ch, "fleet.census.changed", json!(census_cursor));
    let events = got["result"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{got}");
    let ev = &events[0];
    assert_eq!(ev["name"], "fleet.census.changed");
    assert_eq!(ev["data"]["member"], "alpha");
    assert_eq!(ev["data"]["change"], "card_verdict");
    assert_eq!(ev["data"]["from"], "present");
    assert_eq!(ev["data"]["to"], "disagreeing");
    assert!(
        ev["eventId"]
            .as_str()
            .is_some_and(|s| s.starts_with("bsev-"))
    );
    assert!(ev["timestamp"].as_str().is_some_and(|s| s.ends_with('Z')));
    let census_cursor2 = got["result"]["cursor"].as_str().unwrap().to_string();
    assert_ne!(census_cursor2, census_cursor);

    // 7. The drift class delivers the finding's entry.
    let got = poll(&mut ch, "fleet.drift.transition", json!(drift_cursor));
    let events = got["result"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{got}");
    assert_eq!(events[0]["data"]["transition"], "entered");
    assert_eq!(events[0]["data"]["kind"], "card");
    assert_eq!(events[0]["data"]["member"], "alpha");

    // 8. Drained: polling from the new cursor yields nothing.
    let got = poll(&mut ch, "fleet.census.changed", json!(census_cursor2));
    assert_eq!(got["result"]["events"], json!([]), "{got}");

    // 9. Restore the card; resume from the ORIGINAL cursor and
    // receive the whole backlog in order (verdict flipped to
    // disagreeing, then back to present).
    write(&fx.card_path, &card_json("1.0.0"));
    let got = poll(&mut ch, "fleet.census.changed", json!(census_cursor));
    let events = got["result"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 2, "{got}");
    assert_eq!(events[0]["data"]["to"], "disagreeing");
    assert_eq!(events[1]["data"]["to"], "present");
    assert_ne!(events[0]["eventId"], events[1]["eventId"]);
    let head_cursor = got["result"]["cursor"].as_str().unwrap().to_string();

    // 10. The member filter narrows delivery: alpha's backlog is
    // invisible to a beta subscription, and its cursor advances.
    let got = ch.rpc(
        "events/poll",
        json!({
            "name": "fleet.census.changed",
            "arguments": {"member": "beta"},
            "cursor": census_cursor,
        }),
    );
    assert_eq!(got["result"]["events"], json!([]), "{got}");
    assert_eq!(got["result"]["cursor"], json!(head_cursor));

    // 11. Error shapes: unknown type → NotFound -32023 with the
    // kind discriminator; a foreign cursor → InvalidParams.
    let err = poll(&mut ch, "nope", Value::Null);
    assert_eq!(err["error"]["code"], -32023, "{err}");
    assert_eq!(err["error"]["data"]["kind"], "event");
    let err = poll(&mut ch, "fleet.census.changed", json!("bogus"));
    assert_eq!(err["error"]["code"], -32602, "{err}");
    // The twin's cursor is foreign here too.
    let err = poll(&mut ch, "fleet.census.changed", json!("gsev1:0"));
    assert_eq!(err["error"]["code"], -32602, "{err}");

    // 12. Push and webhook are not offered: the methods do not
    // exist on this server.
    let err = ch.rpc("events/stream", json!({"name": "fleet.census.changed"}));
    assert_eq!(err["error"]["code"], -32601, "{err}");
    let err = ch.rpc("events/subscribe", json!({"name": "fleet.census.changed"}));
    assert_eq!(err["error"]["code"], -32601, "{err}");
}
