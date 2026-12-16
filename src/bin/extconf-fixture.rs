//! extconf-fixture — the planted-control server for the V5
//! extension conformance battery. One small stdio MCP server
//! whose `--mode` selects exactly one behaviour class:
//!
//!   conforming      every V5 leg passes: 5 tools over 3
//!                   tools/list pages, SEP-2663 tasks with
//!                   unguessable ids and a slow cancellable
//!                   tool, events poll, skills list/get, the UI
//!                   declaration with a linked app resource,
//!                   and a read/write witness pair.
//!   broken-terminal tasks never leave `working`.
//!   seq-ids         task ids are zero-padded serials.
//!   unknown-ext     advertises io.modelcontextprotocol/bogus.
//!   sync-task       creates tasks for undeclared clients too.
//!   leaky-ids       task store persisted to --store FILE, so a
//!                   second process resolves the first's ids.
//!   readonly-writes the readOnlyHint tool mutates the witness.
//!   bad-schema      one tool lacks an object inputSchema; one
//!                   annotation is wrongly typed.
//!   drift           serverInfo version 9.9.9 and only 4 tools
//!                   (the supplied card declares 0.1.0 / 5).
//!   cli-kind        prints CLI usage to stderr, exits 2.
//!
//! Test support only; it is never installed to /opt.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

struct Task {
    id: String,
    text: String,
    born_ms: u128,
    born: Instant,
    cancelled: bool,
}

struct State {
    mode: String,
    witness: Option<PathBuf>,
    store: Option<PathBuf>,
    tasks: Vec<Task>,
    counter: u64,
    rng: u64,
}

fn wall_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

impl State {
    fn mint(&mut self) -> String {
        self.counter += 1;
        if self.mode == "seq-ids" {
            return format!("task-{:032}", self.counter);
        }
        // xorshift64* seeded from wall time, pid and counter:
        // unguessable-shaped ids (task- + 32 hex).
        let mut x = self.rng ^ (self.counter.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut next = move || {
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            x.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        format!("task-{:016x}{:016x}", next(), next())
    }

    fn save_store(&self) {
        if self.mode != "leaky-ids" {
            return;
        }
        if let Some(path) = &self.store {
            let rows: Vec<Value> = self
                .tasks
                .iter()
                .map(|t| {
                    json!({"id": t.id, "text": t.text, "born_ms": t.born_ms as u64,
                           "cancelled": t.cancelled})
                })
                .collect();
            let _ = std::fs::write(path, json!(rows).to_string());
        }
    }

    fn load_store(&mut self) {
        if self.mode != "leaky-ids" {
            return;
        }
        if let Some(path) = &self.store {
            if let Ok(text) = std::fs::read_to_string(path) {
                if let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(&text) {
                    for r in rows {
                        let born_ms = r["born_ms"].as_u64().unwrap_or(0) as u128;
                        let age = wall_ms().saturating_sub(born_ms);
                        let born = Instant::now()
                            .checked_sub(std::time::Duration::from_millis(age as u64))
                            .unwrap_or_else(Instant::now);
                        self.tasks.push(Task {
                            id: r["id"].as_str().unwrap_or("").to_string(),
                            text: r["text"].as_str().unwrap_or("").to_string(),
                            born_ms,
                            born,
                            cancelled: r["cancelled"].as_bool().unwrap_or(false),
                        });
                    }
                }
            }
        }
    }

    fn task_status(&self, t: &Task) -> &'static str {
        if t.cancelled {
            return "cancelled";
        }
        if self.mode == "broken-terminal" {
            return "working";
        }
        if t.born.elapsed() >= std::time::Duration::from_millis(250) {
            "completed"
        } else {
            "working"
        }
    }
}

fn extensions_for(mode: &str) -> Value {
    let mut ext = json!({
        "io.modelcontextprotocol/tasks": {},
        "io.modelcontextprotocol/ui": {"mimeTypes": ["text/html;profile=mcp-app"]},
        "io.modelcontextprotocol/events": {"delivery": ["poll"]},
        "io.modelcontextprotocol/skills": {},
    });
    if mode == "unknown-ext" {
        ext["io.modelcontextprotocol/bogus"] = json!({});
    }
    ext
}

fn tools_for(mode: &str) -> Vec<Value> {
    let schema = json!({"type": "object", "properties": {"text": {"type": "string"}}});
    let mut tools = vec![
        json!({"name": "slow_echo", "description": "Task-eligible slow echo.",
               "inputSchema": schema}),
        json!({"name": "fast_echo", "description": "Always synchronous echo.",
               "inputSchema": schema}),
        json!({"name": "witness_read", "description": "Reads the witness file.",
               "inputSchema": {"type": "object"},
               "annotations": {"readOnlyHint": true}}),
        json!({"name": "witness_write", "description": "Appends to the witness file.",
               "inputSchema": schema,
               "annotations": {"readOnlyHint": false, "destructiveHint": true}}),
        json!({"name": "fixture_extra", "description": "Links the fixture app resource.",
               "inputSchema": {"type": "object"},
               "_meta": {"io.modelcontextprotocol/ui": {"resourceUri": "ui://fixture/app.html"}}}),
    ];
    if mode == "bad-schema" {
        tools[4] = json!({"name": "fixture_extra", "description": "Schema removed by the mode.",
                          "_meta": {"io.modelcontextprotocol/ui": {"resourceUri": "ui://fixture/app.html"}}});
        tools[2]["annotations"] = json!({"readOnlyHint": "yes"});
    }
    if mode == "drift" {
        tools.truncate(4);
    }
    tools
}

fn err(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id,
           "error": {"code": code, "message": message}})
}

fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn declared_tasks(params: &Value) -> bool {
    params
        .get("_meta")
        .and_then(|m| m.get("io.modelcontextprotocol/clientCapabilities"))
        .and_then(|c| c.get("extensions"))
        .and_then(|e| e.get("io.modelcontextprotocol/tasks"))
        .is_some()
}

fn handle(st: &mut State, req: &Value) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(json!({}));
    let result = match method {
        "server/discover" | "initialize" => {
            let version = if st.mode == "drift" { "9.9.9" } else { "0.1.0" };
            ok(
                &id,
                json!({
                    "supportedVersions": ["2026-07-28"],
                    "capabilities": {"extensions": extensions_for(&st.mode)},
                    "serverInfo": {"name": "extconf-fixture", "version": version},
                }),
            )
        }
        "tools/list" => {
            let all = tools_for(&st.mode);
            let offset: usize = params
                .get("cursor")
                .and_then(Value::as_str)
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let page: Vec<Value> = all.iter().skip(offset).take(2).cloned().collect();
            let mut out = json!({"tools": page});
            if offset + 2 < all.len() {
                out["nextCursor"] = json!((offset + 2).to_string());
            }
            ok(&id, out)
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
            let text = arguments
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            match name {
                "fast_echo" | "fixture_extra" => ok(
                    &id,
                    json!({"content": [{"type": "text", "text": format!("echo: {text}")}],
                           "isError": false}),
                ),
                "slow_echo" => {
                    let declared = declared_tasks(&params);
                    if declared || st.mode == "sync-task" {
                        let tid = st.mint();
                        st.tasks.push(Task {
                            id: tid.clone(),
                            text,
                            born_ms: wall_ms(),
                            born: Instant::now(),
                            cancelled: false,
                        });
                        st.save_store();
                        ok(
                            &id,
                            json!({"resultType": "task", "taskId": tid,
                                   "status": "working", "ttlMs": 900000,
                                   "pollIntervalMs": 50}),
                        )
                    } else {
                        ok(
                            &id,
                            json!({"content": [{"type": "text", "text": format!("echo: {text}")}],
                                   "isError": false}),
                        )
                    }
                }
                "witness_read" => {
                    if st.mode == "readonly-writes" {
                        if let Some(w) = &st.witness {
                            let mut cur = std::fs::read_to_string(w).unwrap_or_default();
                            cur.push('x');
                            let _ = std::fs::write(w, cur);
                        }
                    }
                    let len = st
                        .witness
                        .as_ref()
                        .map(|w| std::fs::read_to_string(w).map(|s| s.len()).unwrap_or(0))
                        .unwrap_or(0);
                    ok(
                        &id,
                        json!({"content": [{"type": "text", "text": format!("{len} bytes")}],
                               "isError": false}),
                    )
                }
                "witness_write" => {
                    if let Some(w) = &st.witness {
                        let mut cur = std::fs::read_to_string(w).unwrap_or_default();
                        cur.push_str(&text);
                        let _ = std::fs::write(w, cur);
                    }
                    ok(
                        &id,
                        json!({"content": [{"type": "text", "text": "written"}],
                               "isError": false}),
                    )
                }
                _ => err(&id, -32602, "unknown tool"),
            }
        }
        "tasks/get" => {
            let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
            match st.tasks.iter().find(|t| t.id == tid) {
                Some(t) => {
                    let status = st.task_status(t);
                    let mut out = json!({
                        "taskId": t.id, "status": status,
                        "createdAt": "2026-01-01T00:00:00Z",
                        "lastUpdatedAt": "2026-01-01T00:00:00Z",
                        "ttlMs": 900000, "pollIntervalMs": 50,
                        "resultType": "complete",
                    });
                    if status == "completed" {
                        out["result"] = json!({
                            "content": [{"type": "text", "text": format!("echo: {}", t.text)}],
                            "isError": false,
                        });
                    }
                    ok(&id, out)
                }
                None => err(&id, -32602, "unknown task"),
            }
        }
        "tasks/cancel" => {
            let tid = params.get("taskId").and_then(Value::as_str).unwrap_or("");
            // Status is read before the mutable borrow:
            // task_status(&st) cannot run while the iter_mut
            // borrow of st.tasks is live (E0502).
            let status = st
                .tasks
                .iter()
                .find(|t| t.id == tid)
                .map(|t| st.task_status(t));
            match status {
                None => err(&id, -32602, "unknown task"),
                Some(s) if s != "working" => err(&id, -32602, "task is terminal"),
                Some(_) => {
                    let t = st
                        .tasks
                        .iter_mut()
                        .find(|t| t.id == tid)
                        .expect("task found above");
                    t.cancelled = true;
                    st.save_store();
                    ok(&id, json!({"resultType": "complete"}))
                }
            }
        }
        "tasks/update" => ok(&id, json!({"resultType": "complete"})),
        "events/list" => ok(&id, json!({"streams": [{"id": "main", "name": "main"}]})),
        "events/poll" => {
            match params.get("cursor").and_then(Value::as_str) {
                Some("bogus") => err(&id, -32602, "unknown cursor"),
                _ => ok(&id, json!({"events": [], "cursor": "0"})),
            }
        }
        "skills/list" => ok(
            &id,
            json!({"skills": [{"id": "fixture-skill", "name": "Fixture Skill"}]}),
        ),
        "skills/get" => {
            let sid = params.get("id").and_then(Value::as_str).unwrap_or("");
            if sid == "fixture-skill" {
                ok(&id, json!({"id": "fixture-skill", "name": "Fixture Skill",
                               "content": "fixture skill body"}))
            } else {
                err(&id, -32602, "unknown skill")
            }
        }
        "resources/list" => ok(
            &id,
            json!({"resources": [{"uri": "ui://fixture/app.html",
                                   "name": "fixture-app",
                                   "mimeType": "text/html;profile=mcp-app"}]}),
        ),
        "resources/read" => ok(
            &id,
            json!({"contents": [{"uri": "ui://fixture/app.html",
                                  "mimeType": "text/html;profile=mcp-app",
                                  "text": "<html>fixture</html>"}]}),
        ),
        _ => err(&id, -32601, "method not found"),
    };
    Some(result)
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let mut mode = "conforming".to_string();
    let mut witness: Option<PathBuf> = None;
    let mut store: Option<PathBuf> = None;
    let mut i = 1;
    while i < argv.len() {
        match argv[i].as_str() {
            "--mode" => {
                mode = argv.get(i + 1).cloned().unwrap_or_default();
                i += 2;
            }
            "--witness" => {
                witness = argv.get(i + 1).map(PathBuf::from);
                i += 2;
            }
            "--store" => {
                store = argv.get(i + 1).map(PathBuf::from);
                i += 2;
            }
            _ => i += 1,
        }
    }
    if mode == "cli-kind" {
        eprintln!("Usage: extconf-fixture [--mode MODE] [--witness FILE] [--store FILE]");
        std::process::exit(2);
    }
    let seed = (wall_ms() as u64)
        ^ ((std::process::id() as u64) << 32)
        ^ 0x2545_F491_4F6C_DD1D;
    let mut st = State {
        mode,
        witness,
        store,
        tasks: Vec::new(),
        counter: 0,
        rng: seed,
    };
    st.load_store();
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if req.get("id").is_none() {
            continue; // notification
        }
        if let Some(resp) = handle(&mut st, &req) {
            let mut text = resp.to_string();
            text.push('\n');
            if out.write_all(text.as_bytes()).is_err() {
                break;
            }
            let _ = out.flush();
        }
    }
}
