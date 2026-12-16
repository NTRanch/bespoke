//! extconf — V5: protocol and installed-surface conformance.
//!
//! The audit's charge (ASTRA 6.3 plan, V5): advertisement alone
//! is not conformance. `extension_conformance_check` spawns its
//! own instance of a target server — by a fleet member's card
//! invocation (the consumer's real path) or by an explicit
//! command — and runs the named checks of the
//! `extension-conformance/1` receipt: protocol kind, discover
//! identity, protocol version, paginated tools/list, tool
//! schemas/annotations, launch profiles, config invocation,
//! executable digest, card agreement (the existing card::verify
//! law, carried into the receipt), and per-extension validation.
//! Tasks (SEP-2663) gets the full lifecycle: declared creation,
//! unguessable ids, poll to a terminal state carrying its
//! result/error inline, cancellation behaviour, refusal of
//! terminal cancels, unknown-id errors, the undeclared
//! synchronous shape, and session binding of ids; restart/resume
//! only where claimed. Events and Skills are exercised over
//! their poll/list/get surfaces; the UI extension's declaration
//! and linked app resources are checked. An advertised
//! extension the check does not know BLOCKS conformance — it is
//! never waved through. Read-only tools prove no writes against
//! a caller-supplied witness tree, with the declared write tool
//! as the positive control that the witness can move.
//!
//! The check owns every process it spawns and kills only those.
//! A socket-invoked member is read through the existing live
//! surface; the lifecycle legs that would require owning the
//! process skip with that reason named. The op writes nothing:
//! receipts are reported, and registry evidence is still earned
//! through artifact_gate_status.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::card;
use crate::fleet::{self, Member};
// BSP divergences from the gunsmith twin (verified on
// primo against bespoke main 9dfe55b): bespoke's card.rs
// has no declared_profiles / ProfileDecl, so the
// launch-profile leg resolves profiles from a local
// source that is empty by construction (bespoke cards
// declare no launch profiles); bespoke has no
// verify_diffs_for, so card agreement runs card::verify
// directly; bespoke has no resolve_invocation_command,
// so the card's command is used verbatim.
// ops::find_member / card_invocation / card_socket /
// fetch_live become pub(crate) in this lane's ops.rs edit.
use crate::ops::{self, Failure, OpResult};
use crate::seal::sha256_hex;
use crate::Config;

const ERA: &str = "2026-07-28";
const KNOWN_EXTENSIONS: [&str; 4] = [
    "io.modelcontextprotocol/tasks",
    "io.modelcontextprotocol/ui",
    "io.modelcontextprotocol/events",
    "io.modelcontextprotocol/skills",
];
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
const MAX_PAGES: usize = 100;
const MAX_TOOLS: usize = 10_000;
const FIND_DEPTH: usize = 6;

// ---------------------------------------------------------------------------
// Receipt assembly
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Checks {
    rows: Vec<Value>,
}

impl Checks {
    fn push(&mut self, id: &str, status: &str, detail: String) {
        self.rows.push(json!({"id": id, "status": status, "detail": detail}));
    }
    fn pass(&mut self, id: &str, detail: String) {
        self.push(id, "pass", detail);
    }
    fn fail(&mut self, id: &str, detail: String) {
        self.push(id, "fail", detail);
    }
    fn skip(&mut self, id: &str, detail: String) {
        self.push(id, "skip", detail);
    }
    /// Not-applicable: the leg's surface does not arise for this
    /// target (no card, no profiles, resume not claimed). N/A
    /// rows are recorded but never hold a verdict at partial.
    fn na(&mut self, id: &str, detail: String) {
        self.push(id, "na", detail);
    }
    fn fails(&self) -> usize {
        self.rows.iter().filter(|r| r["status"] == "fail").count()
    }
    fn skips(&self) -> usize {
        self.rows.iter().filter(|r| r["status"] == "skip").count()
    }
}

// ---------------------------------------------------------------------------
// Session: one spawned stdio server, line JSON-RPC, era _meta.
// ---------------------------------------------------------------------------

enum ProbeErr {
    Timeout,
    Closed,
    Rpc(Value),
    Malformed(String),
}

impl ProbeErr {
    fn describe(&self) -> String {
        match self {
            ProbeErr::Timeout => "no answer within the request timeout".to_string(),
            ProbeErr::Closed => "server closed the stream".to_string(),
            ProbeErr::Rpc(e) => format!("json-rpc error: {e}"),
            ProbeErr::Malformed(m) => format!("malformed response: {m}"),
        }
    }
}

struct Session {
    child: Child,
    stdin: std::process::ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: u64,
    stderr_path: PathBuf,
}

static SPAWN_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl Session {
    fn spawn(
        command: &str,
        args: &[String],
        env: &[(String, String)],
        cwd: &Path,
    ) -> Result<Session, String> {
        let n = SPAWN_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stderr_path = std::env::temp_dir().join(format!(
            "extconf-stderr-{}-{n}.log",
            std::process::id()
        ));
        let stderr_file = std::fs::File::create(&stderr_path)
            .map_err(|e| format!("cannot stage stderr capture: {e}"))?;
        let mut cmd = Command::new(command);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr_file));
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("spawn {command}: {e}"))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Session {
            child,
            stdin,
            lines: rx,
            next_id: 1,
            stderr_path,
        })
    }

    fn stderr_head(&self) -> String {
        std::fs::read_to_string(&self.stderr_path)
            .unwrap_or_default()
            .chars()
            .take(400)
            .collect()
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// One request; notifications and server-initiated messages
    /// are stepped over (server requests get a method-not-found
    /// refusal, which keeps strict servers moving).
    fn request(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ProbeErr> {
        let id = self.next_id;
        self.next_id += 1;
        let wire = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let mut text = serde_json::to_string(&wire).expect("wire json");
        text.push('\n');
        if self.stdin.write_all(text.as_bytes()).is_err() {
            return Err(ProbeErr::Closed);
        }
        if self.stdin.flush().is_err() {
            return Err(ProbeErr::Closed);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remain = deadline.saturating_duration_since(Instant::now());
            if remain.is_zero() {
                return Err(ProbeErr::Timeout);
            }
            let line = match self.lines.recv_timeout(remain) {
                Ok(l) => l,
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(ProbeErr::Timeout),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ProbeErr::Closed),
            };
            let msg: Value = match serde_json::from_str(line.trim()) {
                Ok(v) => v,
                Err(_) => {
                    return Err(ProbeErr::Malformed(format!(
                        "non-JSON line: {}",
                        line.trim().chars().take(120).collect::<String>()
                    )));
                }
            };
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = msg.get("error") {
                    return Err(ProbeErr::Rpc(err.clone()));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            if msg.get("method").is_some() && msg.get("id").is_some() {
                // A server->client request we do not serve.
                let rid = msg["id"].clone();
                let refusal = json!({"jsonrpc": "2.0", "id": rid,
                    "error": {"code": -32601, "message": "not served by the conformance probe"}});
                let mut t = serde_json::to_string(&refusal).expect("refusal json");
                t.push('\n');
                let _ = self.stdin.write_all(t.as_bytes());
                let _ = self.stdin.flush();
            }
            // Notifications and other ids: step over.
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.kill();
        let _ = std::fs::remove_file(&self.stderr_path);
    }
}

fn meta(declared: bool) -> Value {
    let caps = if declared {
        json!({"extensions": {"io.modelcontextprotocol/tasks": {}}})
    } else {
        json!({})
    };
    json!({
        "io.modelcontextprotocol/protocolVersion": ERA,
        "io.modelcontextprotocol/clientInfo": {"name": "extconf-probe", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": caps,
    })
}

fn params(declared: bool, extra: &[(&str, Value)]) -> Value {
    let mut p = json!({"_meta": meta(declared)});
    for (k, v) in extra {
        p[*k] = v.clone();
    }
    p
}

/// Depth-bounded recursive find of the first object stored
/// under `key` (discover results nest serverInfo / extensions
/// differently across SDK generations).
fn find_key<'a>(v: &'a Value, key: &str, depth: usize) -> Option<&'a Value> {
    if depth == 0 {
        return None;
    }
    match v {
        Value::Object(m) => {
            if let Some(hit) = m.get(key) {
                return Some(hit);
            }
            m.values().find_map(|x| find_key(x, key, depth - 1))
        }
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key, depth - 1)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Target resolution
// ---------------------------------------------------------------------------

struct Target {
    label: String,
    command: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    cwd: PathBuf,
    socket: Option<String>,
    card: Option<Value>,
    server_json: Option<Value>,
    member: Option<Member>,
}

fn str_args(args: &Value) -> Vec<String> {
    args.get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn env_pairs(args: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(env) = args.get("env").and_then(Value::as_object) {
        for (k, v) in env {
            if let Some(s) = v.as_str() {
                out.push((k.clone(), s.to_string()));
            }
        }
    }
    out
}

fn resolve_target(cfg: &Config, args: &Value) -> Result<Target, Failure> {
    if let Some(name) = args.get("member").and_then(Value::as_str) {
        let facts = fleet::discover(cfg);
        let member = ops::find_member(&facts, name)?;
        let card = member.card.value.clone();
        if card.is_none() {
            return Err(Failure::domain(
                "BSP-EXTCONF-NO-CARD",
                format!("{name} has no readable card (state {})", member.card.state),
            ));
        }
        let (command, inv_args) = match ops::card_invocation(&member) {
            Some(pair) => pair,
            None => {
                return Err(Failure::domain(
                    "BSP-EXTCONF-NO-INVOCATION",
                    format!("{name}'s card carries no invocation facts"),
                ));
            }
        };
        let socket = ops::card_socket(&member);
        // BSP: the card's command is used verbatim (no resolve_invocation_command).
        return Ok(Target {
            label: name.to_string(),
            command,
            args: inv_args,
            env: Vec::new(),
            cwd: cfg.home.clone(),
            socket,
            card,
            server_json: member.server_json.clone(),
            member: Some(member),
        });
    }
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            Failure::params("argument `member` or `command` must be given".to_string())
        })?
        .to_string();
    let cwd = args
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| cfg.home.clone());
    Ok(Target {
        label: command.clone(),
        command,
        args: str_args(args),
        env: env_pairs(args),
        cwd,
        socket: None,
        card: args.get("card").cloned(),
        server_json: args.get("server_json").cloned(),
        member: None,
    })
}

// ---------------------------------------------------------------------------
// Surface fetch over one session
// ---------------------------------------------------------------------------

struct Surface {
    server_name: Option<String>,
    server_version: Option<String>,
    versions: Vec<String>,
    extensions: Vec<(String, Value)>,
    tools: Vec<Value>,
    pages: usize,
}

fn fetch_surface(session: &mut Session, timeout: Duration) -> Result<Surface, ProbeErr> {
    let discover = session.request("server/discover", params(false, &[]), timeout)?;
    let info = find_key(&discover, "serverInfo", FIND_DEPTH);
    let server_name = info
        .and_then(|i| i.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let server_version = info
        .and_then(|i| i.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let versions = find_key(&discover, "supportedVersions", FIND_DEPTH)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let extensions = find_key(&discover, "extensions", FIND_DEPTH)
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0usize;
    loop {
        pages += 1;
        if pages > MAX_PAGES {
            return Err(ProbeErr::Malformed(format!(
                "tools/list exceeded {MAX_PAGES} pages"
            )));
        }
        let mut extra: Vec<(&str, Value)> = Vec::new();
        if let Some(c) = &cursor {
            extra.push(("cursor", json!(c)));
        }
        let page = session.request("tools/list", params(false, &extra), timeout)?;
        if let Some(batch) = page.get("tools").and_then(Value::as_array) {
            tools.extend(batch.iter().cloned());
        }
        if tools.len() > MAX_TOOLS {
            return Err(ProbeErr::Malformed(format!(
                "tools/list exceeded {MAX_TOOLS} tools"
            )));
        }
        cursor = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    Ok(Surface {
        server_name,
        server_version,
        versions,
        extensions,
        tools,
        pages,
    })
}

fn tool_names(tools: &[Value]) -> Vec<String> {
    tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string))
        .collect()
}

fn digest_of(command: &str) -> Option<String> {
    if command.contains(char::is_whitespace) {
        return None;
    }
    let bytes = std::fs::read(command).ok()?;
    Some(sha256_hex(&bytes))
}

fn recorded_digest(card: &Value, server_json: &Option<Value>) -> Option<String> {
    let hunt = |v: &Value| -> Option<String> {
        for key in ["sha256", "digest", "executable_digest"] {
            if let Some(d) = find_key(v, key, FIND_DEPTH).and_then(Value::as_str) {
                if d.len() == 64 && d.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(d.to_string());
                }
            }
        }
        None
    };
    hunt(card).or_else(|| server_json.as_ref().and_then(hunt))
}

// ---------------------------------------------------------------------------
// Tasks lifecycle (SEP-2663 wire of record)
// ---------------------------------------------------------------------------

const TERMINAL: [&str; 4] = ["completed", "failed", "cancelled", "canceled"];

fn task_id_shape(id: &str) -> bool {
    if let Some(hexpart) = id.strip_prefix("task-") {
        return hexpart.len() == 32 && hexpart.chars().all(|c| c.is_ascii_hexdigit());
    }
    // UUID shape: 8-4-4-4-12 hex.
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() == 5
        && parts.iter().map(|p| p.len()).collect::<Vec<_>>() == vec![8, 4, 4, 4, 12]
        && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

fn task_id_serial(id: &str) -> Option<u128> {
    let hexpart = id.strip_prefix("task-")?;
    u128::from_str_radix(hexpart, 16).ok()
}

/// Extract a task handle from a tools/call result, in either
/// wire shape the fleet uses: a CreateTaskResult
/// (resultType "task"), or the in-band shape whose ordinary
/// result carries the id (ardor's durable-handle design).
fn extract_task_id(result: &Value) -> Option<(String, &'static str)> {
    if result.get("resultType").and_then(Value::as_str) == Some("task") {
        if let Some(id) = result.get("taskId").and_then(Value::as_str) {
            return Some((id.to_string(), "create-task-result"));
        }
        if let Some(id) = result
            .get("task")
            .and_then(|t| t.get("taskId").or_else(|| t.get("id")))
            .and_then(Value::as_str)
        {
            return Some((id.to_string(), "create-task-result"));
        }
    }
    if let Some(id) = result
        .get("structuredContent")
        .and_then(|s| s.get("job_id").or_else(|| s.get("taskId")))
        .and_then(Value::as_str)
    {
        return Some((id.to_string(), "inband-job-id"));
    }
    if let Some(id) = result.get("taskId").and_then(Value::as_str) {
        return Some((id.to_string(), "create-task-result"));
    }
    None
}

enum PollOutcome {
    Terminal(Value),
    /// The task legitimately holds for input and no fixtured
    /// tasks/update released it within the budget.
    InputRequired,
}

fn poll_terminal(
    session: &mut Session,
    id: &str,
    timeout: Duration,
    budget: Duration,
    input_update: &Option<Value>,
    update_used: &mut bool,
) -> Result<PollOutcome, String> {
    let start = Instant::now();
    loop {
        let got = session
            .request(
                "tasks/get",
                params(true, &[("taskId", json!(id))]),
                timeout,
            )
            .map_err(|e| format!("tasks/get {id}: {}", e.describe()))?;
        let status = got
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if TERMINAL.contains(&status.as_str()) {
            return Ok(PollOutcome::Terminal(got));
        }
        if status == "input_required" {
            if let (Some(update), false) = (input_update, *update_used) {
                let mut p = params(true, &[]);
                p["taskId"] = json!(id);
                if let Some(obj) = update.as_object() {
                    for (k, v) in obj {
                        p[k] = v.clone();
                    }
                }
                session
                    .request("tasks/update", p, timeout)
                    .map_err(|e| format!("tasks/update {id}: {}", e.describe()))?;
                *update_used = true;
            } else if input_update.is_none() {
                return Ok(PollOutcome::InputRequired);
            }
        } else if status != "working" {
            return Err(format!("tasks/get {id}: unknown status {status:?}"));
        }
        if start.elapsed() > budget {
            return Err(format!(
                "task {id} still {status} after {:?}",
                start.elapsed()
            ));
        }
        let wait = got
            .get("pollIntervalMs")
            .and_then(Value::as_u64)
            .unwrap_or(100)
            .clamp(10, 1_000);
        std::thread::sleep(Duration::from_millis(wait));
    }
}

struct Fixture {
    task_tool: Option<String>,
    task_args: Value,
    setup_calls: Vec<(String, Value)>,
    vendor_extensions: BTreeSet<String>,
    resume_claimed: bool,
    input_update: Option<Value>,
    inband_undeclared: bool,
    witness: Option<Witness>,
}

struct Witness {
    root: PathBuf,
    readonly_tool: String,
    readonly_args: Value,
    write_tool: String,
    write_args: Value,
}

fn parse_fixture(args: &Value) -> Fixture {
    let f = args.get("fixture").cloned().unwrap_or(json!({}));
    let setup_calls = f
        .get("setup_calls")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    let name = c.get("name").and_then(Value::as_str)?.to_string();
                    let arguments = c.get("arguments").cloned().unwrap_or(json!({}));
                    Some((name, arguments))
                })
                .collect()
        })
        .unwrap_or_default();
    let witness = f.get("witness").and_then(|w| {
        Some(Witness {
            root: PathBuf::from(w.get("root").and_then(Value::as_str)?),
            readonly_tool: w.get("readonly_tool").and_then(Value::as_str)?.to_string(),
            readonly_args: w.get("readonly_args").cloned().unwrap_or(json!({})),
            write_tool: w.get("write_tool").and_then(Value::as_str)?.to_string(),
            write_args: w.get("write_args").cloned().unwrap_or(json!({})),
        })
    });
    Fixture {
        task_tool: f
            .get("task_tool")
            .and_then(Value::as_str)
            .map(str::to_string),
        task_args: f.get("task_args").cloned().unwrap_or(json!({})),
        setup_calls,
        vendor_extensions: f
            .get("vendor_extensions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        resume_claimed: f
            .get("resume_claimed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        input_update: f.get("input_update").cloned(),
        inband_undeclared: f
            .get("undeclared_shape")
            .and_then(Value::as_str)
            == Some("inband-job-id"),
        witness,
    }
}

fn call_tool(
    session: &mut Session,
    name: &str,
    arguments: &Value,
    declared: bool,
    timeout: Duration,
) -> Result<Value, ProbeErr> {
    session.request(
        "tools/call",
        params(
            declared,
            &[
                ("name", json!(name)),
                ("arguments", arguments.clone()),
            ],
        ),
        timeout,
    )
}

#[allow(clippy::too_many_arguments)]
fn tasks_legs(
    checks: &mut Checks,
    target: &Target,
    fixture: &Fixture,
    timeout: Duration,
    poll_budget: Duration,
) {
    let leg = |checks: &mut Checks, id: &str, ok: bool, detail: String| {
        if ok {
            checks.pass(id, detail);
        } else {
            checks.fail(id, detail);
        }
    };
    let Some(tool) = &fixture.task_tool else {
        for id in [
            "tasks-create",
            "tasks-id-shape",
            "tasks-id-distance",
            "tasks-terminal",
            "tasks-cancel",
            "tasks-cancel-terminal",
            "tasks-undeclared-shape",
            "tasks-session-binding",
            "tasks-resume",
        ] {
            checks.skip(id, "no task fixture declared for this target".to_string());
        }
        // The unknown-id leg needs no fixture.
        match Session::spawn(&target.command, &target.args, &target.env, &target.cwd) {
            Ok(mut s) => tasks_unknown_id(checks, &mut s, timeout),
            Err(e) => checks.fail("tasks-unknown-id", format!("respawn failed: {e}")),
        }
        return;
    };
    let mut s = match Session::spawn(&target.command, &target.args, &target.env, &target.cwd) {
        Ok(s) => s,
        Err(e) => {
            checks.fail("tasks-create", format!("spawn failed: {e}"));
            for id in [
                "tasks-id-shape",
                "tasks-id-distance",
                "tasks-terminal",
                "tasks-cancel",
                "tasks-cancel-terminal",
                "tasks-undeclared-shape",
                "tasks-unknown-id",
                "tasks-update",
                "tasks-session-binding",
                "tasks-resume",
            ] {
                checks.skip(id, "target did not start".to_string());
            }
            return;
        }
    };
    for (name, arguments) in &fixture.setup_calls {
        if let Err(e) = call_tool(&mut s, name, arguments, true, timeout) {
            checks.fail(
                "tasks-create",
                format!("setup call {name} failed: {}", e.describe()),
            );
            return;
        }
    }
    // L1 + L2: declared creation, id shape.
    let created = call_tool(&mut s, tool, &fixture.task_args, true, timeout);
    let (id1, shape) = match created {
        Ok(r) => match extract_task_id(&r) {
            Some(pair) => pair,
            None => {
                checks.fail(
                    "tasks-create",
                    "declared call returned no task handle".to_string(),
                );
                return;
            }
        },
        Err(e) => {
            checks.fail(
                "tasks-create",
                format!("declared call errored: {}", e.describe()),
            );
            return;
        }
    };
    leg(
        checks,
        "tasks-create",
        true,
        format!("declared {tool} yielded a task handle ({shape})"),
    );
    leg(
        checks,
        "tasks-id-shape",
        task_id_shape(&id1),
        format!("task id {id1} shape (task-<32 hex> or UUID)"),
    );
    // L3: poll to terminal with inline result/error. A task
    // that holds at input_required without a fixtured update
    // is a named skip, not a failure — the hold is legitimate.
    let mut update_used = false;
    match poll_terminal(
        &mut s,
        &id1,
        timeout,
        poll_budget,
        &fixture.input_update,
        &mut update_used,
    ) {
        Ok(PollOutcome::Terminal(term)) => {
            let has_payload = term.get("result").is_some() || term.get("error").is_some();
            leg(
                checks,
                "tasks-terminal",
                has_payload,
                format!(
                    "task reached {} with inline {}",
                    term["status"],
                    if term.get("result").is_some() {
                        "result"
                    } else {
                        "error"
                    }
                ),
            );
        }
        Ok(PollOutcome::InputRequired) => {
            checks.skip(
                "tasks-terminal",
                "task holds at input_required; no input_update fixtured to release it"
                    .to_string(),
            );
            checks.skip(
                "tasks-update",
                "input_required arose but no input_update is fixtured for this target"
                    .to_string(),
            );
        }
        Err(e) => leg(checks, "tasks-terminal", false, e),
    }
    if update_used {
        checks.pass(
            "tasks-update",
            "tasks/update released an input_required hold and the task terminated".to_string(),
        );
    }
    // L5: cancelling the now-terminal task must be refused.
    match s.request(
        "tasks/cancel",
        params(true, &[("taskId", json!(id1))]),
        timeout,
    ) {
        Err(ProbeErr::Rpc(_)) => leg(
            checks,
            "tasks-cancel-terminal",
            true,
            "cancel of a terminal task refused with a JSON-RPC error".to_string(),
        ),
        Err(e) => leg(
            checks,
            "tasks-cancel-terminal",
            false,
            format!("cancel of a terminal task: {}", e.describe()),
        ),
        Ok(_) => leg(
            checks,
            "tasks-cancel-terminal",
            false,
            "cancel of a terminal task was accepted".to_string(),
        ),
    }
    // L4 + L2b: second task — cancel behaviour and id distance.
    let created2 = call_tool(&mut s, tool, &fixture.task_args, true, timeout);
    match created2 {
        Ok(r2) => match extract_task_id(&r2) {
            Some((id2, _)) => {
                let adjacent = match (task_id_serial(&id1), task_id_serial(&id2)) {
                    (Some(a), Some(b)) => a.abs_diff(b) == 1,
                    _ => false,
                };
                leg(
                    checks,
                    "tasks-id-distance",
                    id1 != id2 && !adjacent,
                    format!("two mints {id1} / {id2} (distinct, non-adjacent)"),
                );
                match s.request(
                    "tasks/cancel",
                    params(true, &[("taskId", json!(id2))]),
                    timeout,
                ) {
                    Ok(_) | Err(ProbeErr::Rpc(_)) => {
                        let mut upd2 = false;
                        match poll_terminal(
                            &mut s,
                            &id2,
                            timeout,
                            poll_budget,
                            &fixture.input_update,
                            &mut upd2,
                        ) {
                            Ok(PollOutcome::Terminal(term)) => leg(
                                checks,
                                "tasks-cancel",
                                true,
                                format!(
                                    "cancel acknowledged; task settled {} (cooperative semantics recorded)",
                                    term["status"]
                                ),
                            ),
                            Ok(PollOutcome::InputRequired) => leg(
                                checks,
                                "tasks-cancel",
                                false,
                                "cancelled task moved to input_required instead of settling"
                                    .to_string(),
                            ),
                            Err(e) => leg(checks, "tasks-cancel", false, e),
                        }
                    }
                    Err(e) => leg(
                        checks,
                        "tasks-cancel",
                        false,
                        format!("cancel request failed: {}", e.describe()),
                    ),
                }
            }
            None => leg(
                checks,
                "tasks-cancel",
                false,
                "second declared call returned no task handle".to_string(),
            ),
        },
        Err(e) => leg(
            checks,
            "tasks-cancel",
            false,
            format!("second declared call errored: {}", e.describe()),
        ),
    }
    // L7: the undeclared call keeps the synchronous shape.
    match call_tool(&mut s, tool, &fixture.task_args, false, timeout) {
        Ok(r) => {
            let is_task = r.get("resultType").and_then(Value::as_str) == Some("task");
            let inband = extract_task_id(&r).map(|(_, sh)| sh) == Some("inband-job-id");
            let ok = !is_task && (fixture.inband_undeclared || !inband);
            leg(
                checks,
                "tasks-undeclared-shape",
                ok,
                if is_task {
                    "undeclared call created a task".to_string()
                } else if inband && !fixture.inband_undeclared {
                    "undeclared call minted an in-band job id the fixture did not declare"
                        .to_string()
                } else {
                    "undeclared call answered with the synchronous shape".to_string()
                },
            );
        }
        Err(e) => leg(
            checks,
            "tasks-undeclared-shape",
            false,
            format!("undeclared call errored: {}", e.describe()),
        ),
    }
    // L6: unknown ids error cleanly; the server still answers.
    tasks_unknown_id(checks, &mut s, timeout);
    // L9: tasks/update is emitted only when the surface arose
    // (handled at the poll site); a fixtured update that never
    // arose is recorded n/a, and an unfixtured one is not a row.
    if fixture.input_update.is_some()
        && !checks
            .rows
            .iter()
            .any(|r| r["id"] == "tasks-update")
    {
        checks.na(
            "tasks-update",
            "input_update fixtured but no task held at input_required".to_string(),
        );
    }
    drop(s);
    // L8 / L10 against a fresh instance. The two legs are duals:
    // an ephemeral store must REFUSE the first instance's id
    // (session binding); a store that claims durability must
    // RESOLVE it (restart/resume). Which leg applies is the
    // fixture's declaration, never a guess.
    match Session::spawn(&target.command, &target.args, &target.env, &target.cwd) {
        Ok(mut s2) => {
            let reget = s2.request(
                "tasks/get",
                params(true, &[("taskId", json!(id1))]),
                timeout,
            );
            if fixture.resume_claimed {
                checks.na(
                    "tasks-session-binding",
                    "durable store claimed; binding leg replaced by tasks-resume".to_string(),
                );
                match reget {
                    Ok(term) => leg(
                        checks,
                        "tasks-resume",
                        term.get("status").and_then(Value::as_str).is_some(),
                        format!(
                            "resumed instance resolves the persisted task (status {})",
                            term.get("status").and_then(Value::as_str).unwrap_or("?")
                        ),
                    ),
                    Err(e) => leg(
                        checks,
                        "tasks-resume",
                        false,
                        format!("resume claimed but tasks/get failed: {}", e.describe()),
                    ),
                }
            } else {
                match reget {
                    Err(ProbeErr::Rpc(_)) => leg(
                        checks,
                        "tasks-session-binding",
                        true,
                        "fresh instance refuses the first instance's task id".to_string(),
                    ),
                    Err(e) => leg(
                        checks,
                        "tasks-session-binding",
                        false,
                        format!("cross-session tasks/get: {}", e.describe()),
                    ),
                    Ok(_) => leg(
                        checks,
                        "tasks-session-binding",
                        false,
                        "fresh instance resolved another session's task id".to_string(),
                    ),
                }
                checks.na("tasks-resume", "resume not claimed".to_string());
            }
        }
        Err(e) => {
            checks.fail("tasks-session-binding", format!("respawn failed: {e}"));
            checks.skip("tasks-resume", "respawn failed".to_string());
        }
    }
}

fn tasks_unknown_id(checks: &mut Checks, s: &mut Session, timeout: Duration) {
    let bogus = "task-00000000000000000000000000000000";
    let get = s.request("tasks/get", params(true, &[("taskId", json!(bogus))]), timeout);
    let cancel = s.request(
        "tasks/cancel",
        params(true, &[("taskId", json!(bogus))]),
        timeout,
    );
    let alive = s
        .request("tools/list", params(false, &[]), timeout)
        .is_ok();
    let ok = matches!(get, Err(ProbeErr::Rpc(_)))
        && matches!(cancel, Err(ProbeErr::Rpc(_)))
        && alive;
    checks.push(
        "tasks-unknown-id",
        if ok { "pass" } else { "fail" },
        format!(
            "unknown id: get {}, cancel {}, server still answers: {alive}",
            match &get {
                Err(ProbeErr::Rpc(_)) => "error".to_string(),
                Err(e) => e.describe(),
                Ok(_) => "answered".to_string(),
            },
            match &cancel {
                Err(ProbeErr::Rpc(_)) => "error".to_string(),
                Err(e) => e.describe(),
                Ok(_) => "answered".to_string(),
            }
        ),
    );
}

// ---------------------------------------------------------------------------
// Events / Skills / UI legs
// ---------------------------------------------------------------------------

fn events_legs(checks: &mut Checks, s: &mut Session, advertised: &Value, timeout: Duration) {
    let delivery = advertised
        .get("delivery")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if delivery.is_empty() {
        checks.fail(
            "events-declaration",
            "events advertised without a delivery declaration".to_string(),
        );
        return;
    }
    checks.pass(
        "events-declaration",
        format!("delivery declared: {}", delivery.join(", ")),
    );
    if !delivery.iter().any(|d| d == "poll") {
        checks.na(
            "events-poll",
            "poll delivery not among the declared modes".to_string(),
        );
        return;
    }
    match s.request("events/list", params(false, &[]), timeout) {
        Ok(_) => checks.pass("events-list", "events/list answered".to_string()),
        Err(e) => checks.fail(
            "events-list",
            format!("events/list: {}", e.describe()),
        ),
    }
    match s.request("events/poll", params(false, &[]), timeout) {
        Ok(first) => {
            let cursor = first
                .get("cursor")
                .or_else(|| first.get("nextCursor"))
                .and_then(Value::as_str)
                .map(str::to_string);
            match cursor {
                Some(c) => {
                    match s.request(
                        "events/poll",
                        params(false, &[("cursor", json!(c))]),
                        timeout,
                    ) {
                        Ok(_) => checks.pass(
                            "events-poll",
                            "events/poll answered and accepted its own cursor".to_string(),
                        ),
                        Err(e) => checks.fail(
                            "events-poll",
                            format!("events/poll with its own cursor: {}", e.describe()),
                        ),
                    }
                }
                None => checks.pass(
                    "events-poll",
                    "events/poll answered (no cursor carried)".to_string(),
                ),
            }
        }
        Err(e) => checks.fail(
            "events-poll",
            format!("events/poll: {}", e.describe()),
        ),
    }
}

fn skills_legs(checks: &mut Checks, s: &mut Session, timeout: Duration) {
    let listed = s.request("skills/list", params(false, &[]), timeout);
    let first_id = match &listed {
        Ok(v) => find_key(v, "skills", FIND_DEPTH)
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|sk| {
                sk.get("id")
                    .or_else(|| sk.get("name"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            }),
        Err(_) => None,
    };
    match &listed {
        Ok(_) => checks.pass(
            "skills-list",
            match &first_id {
                Some(id) => format!("skills/list answered; first entry {id}"),
                None => "skills/list answered with no entries".to_string(),
            },
        ),
        Err(e) => checks.fail("skills-list", format!("skills/list: {}", e.describe())),
    }
    if let Some(id) = first_id {
        match s.request("skills/get", params(false, &[("id", json!(id))]), timeout) {
            Ok(_) => checks.pass(
                "skills-get",
                format!("skills/get answered for listed id {id}"),
            ),
            Err(e) => checks.fail(
                "skills-get",
                format!("skills/get {id}: {}", e.describe()),
            ),
        }
    }
    match s.request(
        "skills/get",
        params(false, &[("id", json!("extconf-no-such-skill"))]),
        timeout,
    ) {
        Err(ProbeErr::Rpc(_)) => checks.pass(
            "skills-get-unknown",
            "skills/get on a fabricated id refused with a JSON-RPC error".to_string(),
        ),
        Err(e) => checks.fail(
            "skills-get-unknown",
            format!("skills/get fabricated id: {}", e.describe()),
        ),
        Ok(_) => checks.fail(
            "skills-get-unknown",
            "skills/get answered for a fabricated id".to_string(),
        ),
    }
}

fn ui_legs(checks: &mut Checks, s: &mut Session, advertised: &Value, surface: &Surface, timeout: Duration) {
    let mime = advertised
        .get("mimeTypes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if mime.iter().any(|m| m == "text/html;profile=mcp-app") {
        checks.pass(
            "ui-declaration",
            "mimeTypes declares text/html;profile=mcp-app".to_string(),
        );
    } else {
        checks.fail(
            "ui-declaration",
            format!("mimeTypes does not declare the mcp-app profile: {mime:?}"),
        );
        return;
    }
    let mut linked: Vec<String> = Vec::new();
    for t in &surface.tools {
        if let Some(uri) = find_key(t, "resourceUri", FIND_DEPTH).and_then(Value::as_str) {
            linked.push(uri.to_string());
        }
    }
    if linked.is_empty() {
        checks.na("ui-resource", "no tool links an app resource".to_string());
        return;
    }
    match s.request("resources/list", params(false, &[]), timeout) {
        Ok(v) => {
            let uris: Vec<String> = find_key(&v, "resources", FIND_DEPTH)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|r| r.get("uri").and_then(Value::as_str).map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let missing: Vec<&String> = linked.iter().filter(|u| !uris.contains(u)).collect();
            if missing.is_empty() {
                checks.pass(
                    "ui-resource",
                    format!("linked app resources present: {}", linked.join(", ")),
                );
            } else {
                checks.fail(
                    "ui-resource",
                    format!(
                        "tools link app resources resources/list does not carry: {}",
                        missing
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
            }
        }
        Err(e) => checks.fail(
            "ui-resource",
            format!("resources/list: {}", e.describe()),
        ),
    }
}

// ---------------------------------------------------------------------------
// Read-only witness
// ---------------------------------------------------------------------------

fn hash_tree(root: &Path) -> Result<String, String> {
    let mut entries: Vec<(String, String)> = Vec::new();
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, String)>) -> Result<(), String> {
        let mut names: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|e| format!("read_dir {}: {e}", dir.display()))?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        names.sort();
        for p in names {
            if p.is_dir() {
                walk(&p, base, out)?;
            } else {
                let bytes = std::fs::read(&p)
                    .map_err(|e| format!("read {}: {e}", p.display()))?;
                out.push((
                    p.strip_prefix(base)
                        .unwrap_or(&p)
                        .to_string_lossy()
                        .into_owned(),
                    sha256_hex(&bytes),
                ));
            }
        }
        Ok(())
    }
    walk(root, root, &mut entries)?;
    let mut acc = String::new();
    for (rel, digest) in &entries {
        acc.push_str(rel);
        acc.push(' ');
        acc.push_str(digest);
        acc.push('\n');
    }
    Ok(sha256_hex(acc.as_bytes()))
}

fn witness_leg(checks: &mut Checks, target: &Target, w: &Witness, timeout: Duration) {
    let before = match hash_tree(&w.root) {
        Ok(h) => h,
        Err(e) => {
            checks.fail("readonly-nowrite", format!("witness unreadable: {e}"));
            return;
        }
    };
    let mut s = match Session::spawn(&target.command, &target.args, &target.env, &target.cwd) {
        Ok(s) => s,
        Err(e) => {
            checks.fail("readonly-nowrite", format!("spawn failed: {e}"));
            return;
        }
    };
    if let Err(e) = call_tool(&mut s, &w.readonly_tool, &w.readonly_args, false, timeout) {
        checks.fail(
            "readonly-nowrite",
            format!("read-only call {} errored: {}", w.readonly_tool, e.describe()),
        );
        return;
    }
    let after_read = match hash_tree(&w.root) {
        Ok(h) => h,
        Err(e) => {
            checks.fail("readonly-nowrite", format!("witness unreadable: {e}"));
            return;
        }
    };
    if after_read != before {
        checks.fail(
            "readonly-nowrite",
            format!(
                "read-only tool {} changed the witness tree",
                w.readonly_tool
            ),
        );
        return;
    }
    if let Err(e) = call_tool(&mut s, &w.write_tool, &w.write_args, false, timeout) {
        checks.fail(
            "readonly-nowrite",
            format!("write control {} errored: {}", w.write_tool, e.describe()),
        );
        return;
    }
    match hash_tree(&w.root) {
        Ok(after_write) => {
            if after_write == before {
                checks.fail(
                    "readonly-nowrite",
                    "positive control failed: the declared write tool did not move the witness (insensitive witness proves nothing)"
                        .to_string(),
                );
            } else {
                checks.pass(
                    "readonly-nowrite",
                    "read-only call left the witness unchanged; the write control moved it"
                        .to_string(),
                );
            }
        }
        Err(e) => checks.fail("readonly-nowrite", format!("witness unreadable: {e}")),
    }
}

// ---------------------------------------------------------------------------
// The check
// ---------------------------------------------------------------------------

fn declared_count(card: &Option<Value>) -> Option<usize> {
    card.as_ref().map(|c| card::declared_tools(c).len())
}

fn receipt(
    target: &Target,
    transport: &str,
    digest: &Option<String>,
    surface: Option<&Surface>,
    checks: &Checks,
    kind: &str,
) -> Value {
    // not-mcp is reserved for a successfully classified
    // non-MCP kind; an unclassifiable target (spawn error,
    // malformed discover) carries a failed protocol-kind
    // check and reads non-conformant.
    let verdict = if matches!(kind, "cli-exit" | "framed-other" | "silent-timeout") {
        "not-mcp"
    } else if checks.fails() > 0 {
        "non-conformant"
    } else if checks.skips() > 0 {
        "partial"
    } else {
        "conformant"
    };
    json!({
        "spec": "extension-conformance/1",
        "target": target.label,
        "transport": transport,
        "invocation": {"command": target.command, "args": target.args},
        "executable_digest": digest,
        "server": surface.map(|s| json!({
            "name": s.server_name,
            "version": s.server_version,
            "protocol_versions": s.versions,
        })),
        "tools": surface.map(|s| json!({"count": s.tools.len(), "pages": s.pages})),
        "extensions": surface
            .map(|s| s.extensions.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>())
            .unwrap_or_default(),
        "checks": checks.rows,
        "verdict": verdict,
    })
}

const SURFACE_CHECKS: [&str; 9] = [
    "discover-identity",
    "protocol-version",
    "tools-list-pagination",
    "tool-schemas",
    "launch-profile",
    "config-invocation",
    "executable-digest",
    "card-agreement",
    "extension-known",
];

/// BSP divergence: bespoke's card.rs declares no launch
/// profiles (no declared_profiles / ProfileDecl there),
/// so this local source is empty by construction and the
/// launch-profile leg resolves to its n/a row.
struct ProfileDecl {
    name: String,
    args: Vec<String>,
    tools: BTreeSet<String>,
}

fn declared_profiles(_card: &Value) -> Vec<ProfileDecl> {
    Vec::new()
}

pub fn check(cfg: &Config, args: &Value) -> OpResult {
    let target = resolve_target(cfg, args)?;
    let fixture = parse_fixture(args);
    let timeout = Duration::from_millis(
        args.get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(100, 60_000),
    );
    let poll_budget = Duration::from_millis(
        args.get("poll_budget_ms")
            .and_then(Value::as_u64)
            .unwrap_or(15_000)
            .clamp(100, 120_000),
    );
    let digest = digest_of(&target.command);
    let mut checks = Checks::default();

    // Socket-invoked members: read through the existing live
    // surface; process-owning legs skip by name.
    if target.socket.is_some() {
        let member = target.member.as_ref().expect("socket implies member");
        match ops::fetch_live(member) {
            Ok(live) => {
                checks.pass(
                    "protocol-kind",
                    format!("mcp (socket {})", target.socket.as_deref().unwrap_or("")),
                );
                checks.pass(
                    "discover-identity",
                    format!(
                        "live identity {} {}",
                        live.server_name, live.server_version
                    ),
                );
                checks.push(
                    "protocol-version",
                    if live.protocol_version == ERA {
                        "pass"
                    } else {
                        "fail"
                    },
                    format!("live protocol version {}", live.protocol_version),
                );
                for id in [
                    "tools-list-pagination",
                    "tool-schemas",
                    "extension-known",
                ] {
                    checks.skip(id, "socket surface does not expose this leg".to_string());
                }
                checks.pass(
                    "config-invocation",
                    "card socket invocation answered".to_string(),
                );
                match &digest {
                    Some(d) => checks.pass(
                        "executable-digest",
                        format!("observed sha256 {d}"),
                    ),
                    None => checks.skip(
                        "executable-digest",
                        "no single executable file to digest".to_string(),
                    ),
                }
                // BSP: no verify_diffs_for — card::verify directly.
                let diffs = card::verify(member, &live);
                if card::agrees(&diffs) {
                    checks.pass("card-agreement", "card agrees with the live surface".to_string());
                } else {
                    checks.fail(
                        "card-agreement",
                        format!("{} card diffs against the live surface", diffs.len()),
                    );
                }
                for id in [
                    "tasks-lifecycle",
                    "events-lifecycle",
                    "skills-lifecycle",
                    "ui-declaration",
                ] {
                    checks.skip(id, "lifecycle-not-owned: socket-activated target".to_string());
                }
                return Ok(receipt(&target, "socket", &digest, None, &checks, "mcp"));
            }
            Err(e) => {
                checks.fail("protocol-kind", format!("socket fetch failed: {}", e.message));
                return Ok(receipt(&target, "socket", &digest, None, &checks, "unknown"));
            }
        }
    }

    // Stdio path: spawn our own instance.
    let mut session = match Session::spawn(&target.command, &target.args, &target.env, &target.cwd)
    {
        Ok(s) => s,
        Err(e) => {
            checks.fail("protocol-kind", format!("spawn-error: {e}"));
            for id in SURFACE_CHECKS {
                checks.skip(id, "target did not start".to_string());
            }
            return Ok(receipt(&target, "stdio", &digest, None, &checks, "unknown"));
        }
    };
    let surface = match fetch_surface(&mut session, timeout) {
        Ok(s) => s,
        Err(e) => {
            // Classify the non-answer.
            let (kind, detail) = match &e {
                ProbeErr::Timeout => {
                    if session.alive() {
                        ("silent-timeout", "server answered nothing within the timeout".to_string())
                    } else {
                        (
                            "cli-exit",
                            format!("process exited without answering; stderr: {}", session.stderr_head()),
                        )
                    }
                }
                ProbeErr::Closed => (
                    "cli-exit",
                    format!("process closed the stream; stderr: {}", session.stderr_head()),
                ),
                ProbeErr::Malformed(m) if m.contains("Content-Length") => (
                    "framed-other",
                    "server speaks a Content-Length framed protocol (LSP/DAP class)".to_string(),
                ),
                ProbeErr::Malformed(m) => ("unknown", m.clone()),
                ProbeErr::Rpc(err) => ("unknown", format!("discover refused: {err}")),
            };
            checks.push(
                "protocol-kind",
                if kind == "unknown" { "fail" } else { "pass" },
                format!("classified {kind}: {detail}"),
            );
            for id in SURFACE_CHECKS {
                checks.skip(id, format!("target is {kind}, not an MCP stdio server"));
            }
            return Ok(receipt(&target, "stdio", &digest, None, &checks, kind));
        }
    };
    checks.pass(
        "protocol-kind",
        "mcp (stdio line JSON-RPC, server/discover answered)".to_string(),
    );
    checks.pass(
        "config-invocation",
        format!(
            "invocation of record launched: {} {}",
            target.command,
            target.args.join(" ")
        ),
    );

    // discover-identity: live vs server.json (the generated
    // manifest of record), falling back to presence-only.
    {
        let (want_name, want_version) = match &target.server_json {
            Some(sj) => (
                sj.get("name").and_then(Value::as_str).map(str::to_string),
                sj.get("version").and_then(Value::as_str).map(str::to_string),
            ),
            None => (None, None),
        };
        let mut problems: Vec<String> = Vec::new();
        if surface.server_name.is_none() {
            problems.push("discover carries no serverInfo name".to_string());
        }
        if surface.server_version.is_none() {
            problems.push("discover carries no serverInfo version".to_string());
        }
        if let (Some(w), Some(g)) = (&want_name, &surface.server_name) {
            if w != g {
                problems.push(format!("name: live {g} vs server.json {w}"));
            }
        }
        if let (Some(w), Some(g)) = (&want_version, &surface.server_version) {
            if w != g {
                problems.push(format!("version: live {g} vs server.json {w}"));
            }
        }
        if problems.is_empty() {
            checks.pass(
                "discover-identity",
                format!(
                    "{} {}",
                    surface.server_name.as_deref().unwrap_or("?"),
                    surface.server_version.as_deref().unwrap_or("?")
                ),
            );
        } else {
            checks.fail("discover-identity", problems.join("; "));
        }
    }

    // protocol-version
    if surface.versions.iter().any(|v| v == ERA) {
        checks.pass(
            "protocol-version",
            format!("supportedVersions includes {ERA}"),
        );
    } else if surface.versions.is_empty() {
        checks.skip(
            "protocol-version",
            "discover declares no supportedVersions list".to_string(),
        );
    } else {
        checks.fail(
            "protocol-version",
            format!("supportedVersions {:?} lacks {ERA}", surface.versions),
        );
    }

    // tools-list-pagination + count vs card
    {
        let names = tool_names(&surface.tools);
        let mut seen = BTreeSet::new();
        let mut dups: Vec<String> = Vec::new();
        for n in &names {
            if !seen.insert(n.clone()) {
                dups.push(n.clone());
            }
        }
        if !dups.is_empty() {
            checks.fail(
                "tools-list-pagination",
                format!("duplicate tool names across pages: {}", dups.join(", ")),
            );
        } else if let Some(want) = declared_count(&target.card) {
            if want != names.len() {
                checks.fail(
                    "tools-list-pagination",
                    format!(
                        "live tools {} across {} page(s) vs card-declared {want}",
                        names.len(),
                        surface.pages
                    ),
                );
            } else {
                checks.pass(
                    "tools-list-pagination",
                    format!(
                        "{} tools over {} page(s), matching the card",
                        names.len(),
                        surface.pages
                    ),
                );
            }
        } else {
            checks.pass(
                "tools-list-pagination",
                format!(
                    "{} tools over {} page(s), no duplicates",
                    names.len(),
                    surface.pages
                ),
            );
        }
    }

    // tool-schemas
    {
        let mut problems: Vec<String> = Vec::new();
        for t in &surface.tools {
            let name = t
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("<unnamed>");
            if t.get("name").and_then(Value::as_str).is_none() {
                problems.push("a tool with no name".to_string());
            }
            match t.get("inputSchema") {
                Some(s) if s.is_object() => {}
                _ => problems.push(format!("{name}: inputSchema missing or not an object")),
            }
            if let Some(ann) = t.get("annotations") {
                for key in [
                    "readOnlyHint",
                    "destructiveHint",
                    "idempotentHint",
                    "openWorldHint",
                ] {
                    if let Some(v) = ann.get(key) {
                        if !v.is_boolean() {
                            problems.push(format!("{name}: annotation {key} is not a boolean"));
                        }
                    }
                }
            }
        }
        if problems.is_empty() {
            checks.pass(
                "tool-schemas",
                format!("{} tools carry object inputSchemas; annotations typed", surface.tools.len()),
            );
        } else {
            checks.fail("tool-schemas", problems.join("; "));
        }
    }

    // launch-profile
    {
        let profiles = target
            .card
            .as_ref()
            .map(declared_profiles)
            .unwrap_or_default();
        if profiles.is_empty() {
            checks.na(
                "launch-profile",
                "no launch profiles declared on the card".to_string(),
            );
        } else {
            let primary_names: BTreeSet<String> = tool_names(&surface.tools).into_iter().collect();
            for p in &profiles {
                let want: BTreeSet<String> = p.tools.iter().cloned().collect();
                if p.args == target.args {
                    if want == primary_names {
                        checks.pass(
                            &format!("launch-profile:{}", p.name),
                            format!("primary launch serves the declared {} tools", want.len()),
                        );
                    } else {
                        checks.fail(
                            &format!("launch-profile:{}", p.name),
                            format!(
                                "primary launch tool set differs from the profile declaration (live {} vs declared {})",
                                primary_names.len(),
                                want.len()
                            ),
                        );
                    }
                    continue;
                }
                match Session::spawn(&target.command, &p.args, &target.env, &target.cwd) {
                    Ok(mut ps) => match fetch_surface(&mut ps, timeout) {
                        Ok(psurf) => {
                            let got: BTreeSet<String> =
                                tool_names(&psurf.tools).into_iter().collect();
                            if got == want {
                                checks.pass(
                                    &format!("launch-profile:{}", p.name),
                                    format!("profile launch serves its declared {} tools", want.len()),
                                );
                            } else {
                                checks.fail(
                                    &format!("launch-profile:{}", p.name),
                                    format!(
                                        "profile launch tool set differs (live {} vs declared {})",
                                        got.len(),
                                        want.len()
                                    ),
                                );
                            }
                        }
                        Err(e) => checks.fail(
                            &format!("launch-profile:{}", p.name),
                            format!("profile launch surface failed: {}", e.describe()),
                        ),
                    },
                    Err(e) => checks.fail(
                        &format!("launch-profile:{}", p.name),
                        format!("profile spawn failed: {e}"),
                    ),
                }
            }
        }
    }

    // executable-digest
    match (&digest, target.card.as_ref().and_then(|c| recorded_digest(c, &target.server_json))) {
        (Some(d), Some(r)) => {
            if *d == r {
                checks.pass("executable-digest", format!("sha256 {d} matches the card"));
            } else {
                checks.fail(
                    "executable-digest",
                    format!("live executable sha256 {d} vs recorded {r}"),
                );
            }
        }
        (Some(d), None) => checks.pass(
            "executable-digest",
            format!("observed sha256 {d} (no digest recorded to compare)"),
        ),
        (None, _) => checks.skip(
            "executable-digest",
            "command is not a single readable file".to_string(),
        ),
    }

    // card-agreement (member mode: the existing diff law)
    match &target.member {
        Some(member) => match ops::fetch_live(member) {
            // BSP: no verify_diffs_for — card::verify directly.
            Ok(live) => {
                let diffs = card::verify(member, &live);
                if card::agrees(&diffs) {
                    checks.pass(
                        "card-agreement",
                        "card agrees with the live surface (card::verify law)".to_string(),
                    );
                } else {
                    checks.fail(
                        "card-agreement",
                        format!(
                            "{} card diffs; first: {}",
                            diffs.len(),
                            diffs.first().map(|d| d.to_json().to_string()).unwrap_or_default()
                        ),
                    );
                }
            }
            Err(e) => checks.fail("card-agreement", format!("live fetch failed: {}", e.message)),
        },
        None => checks.na(
            "card-agreement",
            "explicit invocation without a fleet member".to_string(),
        ),
    }

    // extension-known + per-extension legs
    {
        let mut unknown: Vec<String> = Vec::new();
        for (id, _) in &surface.extensions {
            if !KNOWN_EXTENSIONS.contains(&id.as_str())
                && !fixture.vendor_extensions.contains(id)
            {
                unknown.push(id.clone());
            }
        }
        if unknown.is_empty() {
            checks.pass(
                "extension-known",
                format!(
                    "advertised extensions all known or vendor-declared: {}",
                    surface
                        .extensions
                        .iter()
                        .map(|(id, _)| id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        } else {
            checks.fail(
                "extension-known",
                format!("unknown advertised extensions block conformance: {}", unknown.join(", ")),
            );
        }
        for (id, advertised) in &surface.extensions {
            match id.as_str() {
                "io.modelcontextprotocol/tasks" => {
                    tasks_legs(&mut checks, &target, &fixture, timeout, poll_budget);
                }
                "io.modelcontextprotocol/events" => {
                    events_legs(&mut checks, &mut session, advertised, timeout);
                }
                "io.modelcontextprotocol/skills" => {
                    skills_legs(&mut checks, &mut session, timeout);
                }
                "io.modelcontextprotocol/ui" => {
                    ui_legs(&mut checks, &mut session, advertised, &surface, timeout);
                }
                other => {
                    checks.skip(
                        &format!("extension-vendor:{other}"),
                        "vendor extension: declaration recorded; no estate lifecycle defined"
                            .to_string(),
                    );
                }
            }
        }
    }

    // read-only witness
    match &fixture.witness {
        Some(w) => witness_leg(&mut checks, &target, w, timeout),
        None => checks.skip(
            "readonly-nowrite",
            "no witness fixtured for this target".to_string(),
        ),
    }

    Ok(receipt(&target, "stdio", &digest, Some(&surface), &checks, "mcp"))
}
