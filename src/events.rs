//! The Events extension, poll mode: `io.modelcontextprotocol/events`
//! (SEP-3415, Beta) served by bespoke over its two owned event
//! classes.
//!
//! Bespoke owns exactly two upstream truths on the NTRanch side —
//! the fleet census (who the members are, what is installed, what
//! their cards claim) and the drift roll (where census and
//! installed reality disagree: card disagreements and staleness,
//! repo-standard tier gaps, malformed skills, pass-voided trim
//! records). This module turns changes in those truths into a
//! durable, cursor-resumable event stream:
//!
//! - `fleet.census.changed` — a member was added or removed, a
//!   member's census facts changed, or a member's card verdict
//!   (the census card state: present | stale-suspect | missing |
//!   malformed | disagreeing) changed.
//! - `fleet.drift.transition` — a drift finding (the file-level
//!   `drift_report` roll) entered or cleared.
//!
//! The classes are observation-derived, never instrumented per
//! call: a `card_regenerate` or `card_verify` act changes the
//! underlying truths (the card on disk, the roll), and the next
//! poll's diff is where that act surfaces. Delivery is POLL ONLY
//! (`events/list` + `events/poll`). Push (`events/stream`) and
//! webhook (`events/subscribe`) are not implemented: webhook
//! would make a fleet server dial client-supplied URLs, an
//! SSRF-shaped surface the estate takes only deliberately, and
//! it is out of this adoption's scope.
//!
//! The census records remain the truth. Events are a delivery
//! channel over them, never a second source: every poll first
//! re-observes the fleet (a fresh `fleet::discover` + the
//! file-level drift roll), diffs against the persisted snapshot
//! under `<state_dir>/events/`, and appends the differences to
//! the durable log (`log.jsonl`) before serving from it. A census
//! that changed nothing appends nothing — no event is ever
//! fabricated for a no-change observation. The first observation
//! establishes the baseline and emits nothing: there is no
//! earlier state to diff against.
//!
//! Per member and observation the census class emits at most
//! two events: a `card_verdict` when the card state changed
//! (its `reasons` ride that event, and a version change that
//! flipped the verdict is the verdict's story, not a second
//! event), and a `member_changed` for the remaining tracked
//! fields. Reason-only changes under an unchanged verdict
//! surface on the drift class, whose finding text carries the
//! reasons.
//!
//! Cursors are opaque positions in the log (`bsev1:<seq>`). A
//! null cursor means "start from now" (SEP-3415 Cursor
//! Lifecycle): the poll returns no events and a fresh cursor at
//! the head. A cursor that fell behind the retained window, or
//! whose backlog a `maxAgeMs` floor skips past, is answered with
//! `truncated: true` and the events that can still be served —
//! never an error.
//!
//! This module is gunsmith's Events mechanism mirrored across
//! Bloch's line (the ruled twin pair): same wire shape, same
//! refusal behaviour, bespoke's own store, cursor namespace, and
//! failure codes.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::Config;
use crate::card;
use crate::fleet::{self, Member};
use crate::ops;

pub const EXTENSION_ID: &str = "io.modelcontextprotocol/events";
pub const CENSUS_CHANGED: &str = "fleet.census.changed";
pub const DRIFT_TRANSITION: &str = "fleet.drift.transition";

/// The poll interval the server recommends (SEP-3415: the
/// census is file-level and cheap, but it is not free).
const NEXT_POLL_MS: u64 = 30_000;
const DEFAULT_MAX_EVENTS: usize = 50;
const MAX_MAX_EVENTS: usize = 200;
/// Events kept in the durable log; older ones are compacted
/// away and cursors behind the window read `truncated: true`.
const RETENTION: usize = 512;
const CURSOR_PREFIX: &str = "bsev1:";

// JSON-RPC codes (SEP-3415 Error Handling).
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;
const NOT_FOUND: i32 = -32023;
const RESOURCE_EXHAUSTED: i32 = -32025;

/// A protocol-level failure of an `events/*` request: a JSON-RPC
/// error code, a message, and the typed `data` discriminator the
/// extension's error table defines.
#[derive(Debug)]
pub struct EventError {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

impl EventError {
    fn invalid_params(message: impl Into<String>) -> EventError {
        EventError {
            code: INVALID_PARAMS,
            message: message.into(),
            data: None,
        }
    }
    fn not_found_event(name: &str) -> EventError {
        EventError {
            code: NOT_FOUND,
            message: "NotFound".to_string(),
            data: Some(json!({"kind": "event", "name": name})),
        }
    }
    fn internal(message: impl Into<String>) -> EventError {
        EventError {
            code: INTERNAL_ERROR,
            message: message.into(),
            data: None,
        }
    }
}

type EventResult<T> = Result<T, EventError>;

// ---------- time ----------

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Days-from-epoch → (year, month, day), Howard Hinnant's
/// civil-from-days algorithm (public domain calendrical math).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Epoch milliseconds → RFC 3339 / ISO 8601 UTC timestamp.
fn rfc3339(ms: u64) -> String {
    let secs = ms / 1000;
    let millis = ms % 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let sod = secs % 86_400;
    let (y, mo, d) = civil_from_days(days);
    let (h, mi, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    if millis > 0 {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{millis:03}Z")
    } else {
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
    }
}

// ---------- event types ----------

fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "member": {
                "type": "string",
                "description": "Only deliver events for this fleet member",
            },
        },
        "additionalProperties": false,
    })
}

/// The two event type descriptors `events/list` serves. The set
/// is static (the server settings carry no `listChanged`), and
/// both types support poll delivery only.
pub fn descriptors() -> Vec<Value> {
    vec![
        json!({
            "name": CENSUS_CHANGED,
            "title": "Fleet census changed",
            "description": "Fires when a fleet census observation differs from the previous one: a member added or removed, a member's census facts changed, or a member's card verdict (census card state) changed.",
            "delivery": ["poll"],
            "inputSchema": input_schema(),
            "payloadSchema": {
                "type": "object",
                "properties": {
                    "member": {"type": "string"},
                    "change": {
                        "type": "string",
                        "enum": ["member_added", "member_removed", "member_changed", "card_verdict"],
                    },
                    "fields": {"type": "array", "items": {"type": "string"}},
                    "from": {},
                    "to": {},
                    "reasons": {"type": "array", "items": {"type": "string"}},
                    "install_state": {"type": "string"},
                    "card_state": {"type": "string"},
                    "roster_source": {"type": "string"},
                },
                "required": ["member", "change"],
            },
        }),
        json!({
            "name": DRIFT_TRANSITION,
            "title": "Fleet drift finding transition",
            "description": "Fires when a drift finding (the file-level drift_report roll: card disagreements and staleness, repo-standard tier gaps, malformed skills, pass-voided trim records) enters or clears.",
            "delivery": ["poll"],
            "inputSchema": input_schema(),
            "payloadSchema": {
                "type": "object",
                "properties": {
                    "transition": {"type": "string", "enum": ["entered", "cleared"]},
                    "kind": {"type": "string"},
                    "member": {"type": "string"},
                    "detail": {"type": "string"},
                },
                "required": ["transition", "kind", "member", "detail"],
            },
        }),
    ]
}

fn is_event_type(name: &str) -> bool {
    name == CENSUS_CHANGED || name == DRIFT_TRANSITION
}

// ---------- the durable store ----------

/// One logged occurrence, as persisted. `seq` and `ts_ms` are
/// store-internal (the wire occurrence carries `eventId`,
/// `name`, `timestamp`, `data`; poll carries its cursor at the
/// response level).
#[derive(Debug, Clone)]
struct LoggedEvent {
    seq: u64,
    ts_ms: u64,
    name: String,
    data: Value,
}

impl LoggedEvent {
    fn occurrence(&self) -> Value {
        json!({
            "eventId": format!("bsev-{}", self.seq),
            "name": self.name,
            "timestamp": rfc3339(self.ts_ms),
            "data": self.data,
        })
    }
}

fn events_dir(cfg: &Config) -> PathBuf {
    cfg.state_dir.join("events")
}

fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// The events store lock: the catalogue's single-writer shape,
/// vendored (each bespoke store owns its lock). Held only for
/// one observe+serve pass; released on drop, and only if the
/// file still carries this holder's token.
struct StoreLock {
    path: PathBuf,
    token: String,
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        if let Ok(text) = fs::read_to_string(&self.path)
            && let Ok(holder) = serde_json::from_str::<Value>(&text)
            && holder.get("token").and_then(Value::as_str) == Some(self.token.as_str())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn acquire_store_lock(dir: &Path) -> EventResult<StoreLock> {
    fs::create_dir_all(dir).map_err(|e| EventError::internal(format!("create events dir: {e}")))?;
    let path = dir.join("events-writer.lock");
    let token = format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let body = json!({
        "pid": std::process::id(),
        "token": token,
        "op": "events",
    })
    .to_string();
    // Observe+serve is a short file-level pass: a live foreign
    // holder is waited out briefly, a stale one is displaced.
    for _attempt in 0..100 {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(body.as_bytes())
                    .map_err(|e| EventError::internal(format!("write events lock: {e}")))?;
                return Ok(StoreLock { path, token });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let holder_pid = fs::read_to_string(&path)
                    .ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                    .and_then(|h| h.get("pid").and_then(Value::as_u64))
                    .and_then(|p| u32::try_from(p).ok());
                let foreign_live = holder_pid
                    .map(|pid| pid != std::process::id() && pid_alive(pid))
                    .unwrap_or(false);
                if foreign_live {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    continue;
                }
                let _ = fs::remove_file(&path);
            }
            Err(e) => return Err(EventError::internal(format!("create events lock: {e}"))),
        }
    }
    Err(EventError {
        code: RESOURCE_EXHAUSTED,
        message: "ResourceExhausted".to_string(),
        data: Some(json!({"limit": "events-writer"})),
    })
}

/// The loaded store: the retained log plus the last observed
/// snapshot (`None` until the first observation baselines it).
struct Store {
    events: Vec<LoggedEvent>,
    head_seq: u64,
    snapshot: Option<Value>,
}

fn load_store(dir: &Path) -> EventResult<Store> {
    let mut events = Vec::new();
    let log_path = dir.join("log.jsonl");
    if let Ok(text) = fs::read_to_string(&log_path) {
        for line in text.lines() {
            // A torn final line (crash mid-append) is skipped,
            // never fatal: the log is a delivery channel, and
            // the next observation re-derives the truth.
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let (Some(seq), Some(name), Some(data)) = (
                v.get("seq").and_then(Value::as_u64),
                v.get("name").and_then(Value::as_str),
                v.get("data").cloned(),
            ) else {
                continue;
            };
            events.push(LoggedEvent {
                seq,
                ts_ms: v.get("ts_ms").and_then(Value::as_u64).unwrap_or(0),
                name: name.to_string(),
                data,
            });
        }
    }
    events.sort_by_key(|e| e.seq);
    let head_seq = events.last().map(|e| e.seq).unwrap_or(0);
    let snapshot = fs::read_to_string(dir.join("snapshot.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    Ok(Store {
        events,
        head_seq,
        snapshot,
    })
}

fn write_atomic(path: &Path, text: &str) -> EventResult<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)
        .map_err(|e| EventError::internal(format!("write {}: {e}", tmp.display())))?;
    fs::rename(&tmp, path)
        .map_err(|e| EventError::internal(format!("rename {}: {e}", path.display())))?;
    Ok(())
}

fn persist_store(dir: &Path, store: &Store) -> EventResult<()> {
    let mut lines = String::new();
    for e in &store.events {
        lines.push_str(
            &json!({
                "seq": e.seq,
                "eventId": format!("bsev-{}", e.seq),
                "name": e.name,
                "ts_ms": e.ts_ms,
                "timestamp": rfc3339(e.ts_ms),
                "data": e.data,
            })
            .to_string(),
        );
        lines.push('\n');
    }
    write_atomic(&dir.join("log.jsonl"), &lines)?;
    if let Some(snapshot) = &store.snapshot {
        write_atomic(
            &dir.join("snapshot.json"),
            &serde_json::to_string(snapshot).unwrap_or_default(),
        )?;
    }
    Ok(())
}

// ---------- observation: census + drift → events ----------

/// The census facts one member contributes to the snapshot —
/// the fields a change event can name. Mirrors the routing
/// fields of `ops::fleet_census`'s per-member object, plus
/// bespoke's roster provenance (`roster_source`,
/// `roster_commit`), which gunsmith's census does not carry.
fn member_facts(m: &Member) -> Value {
    json!({
        "install_state": m.install_state.as_str(),
        "bins": m.bins,
        "roster_source": m.roster_source,
        "roster_commit": m.roster_commit,
        "card_state": m.card.state,
        "card_reasons": m.card.reasons,
        "card_version": m.card.value.as_ref().and_then(|c| c.get("version")).and_then(Value::as_str),
        "card_interface": m.card.interface,
        "card_declared_tools": m.card.value.as_ref().map(|c| card::declared_tools(c).len()),
        "server_json_present": m.server_json.is_some(),
        "server_json_version": m.server_json.as_ref().and_then(|sj| sj.get("version")).and_then(Value::as_str),
    })
}

/// One census observation as a snapshot value: per-member facts
/// plus the drift key set, both sorted for stable diffs.
fn observe_snapshot(cfg: &Config) -> EventResult<Value> {
    let facts = fleet::discover(cfg);
    let mut members = serde_json::Map::new();
    for m in &facts.members {
        members.insert(m.name.clone(), member_facts(m));
    }
    let drift = ops::drift_report(cfg, &json!({"live": false})).map_err(|f| {
        EventError::internal(format!(
            "drift observation failed: {} ({})",
            f.message, f.code
        ))
    })?;
    let mut keys: Vec<Value> = drift
        .get("entries")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|e| {
                    json!({
                        "kind": e.get("kind").and_then(Value::as_str).unwrap_or("?"),
                        "member": e.get("member").and_then(Value::as_str).unwrap_or("?"),
                        "detail": e.get("detail").and_then(Value::as_str).unwrap_or(""),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    keys.sort_by_key(|a| a.to_string());
    keys.dedup();
    Ok(json!({"members": members, "drift": keys}))
}

/// The census-class differences between two snapshots, as
/// `(event name, data)` pairs in deterministic order.
fn diff_snapshots(old: &Value, new: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    let empty = serde_json::Map::new();
    let old_members = old
        .get("members")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let new_members = new
        .get("members")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    for (name, new_facts) in new_members {
        match old_members.get(name) {
            None => out.push((
                CENSUS_CHANGED.to_string(),
                json!({
                    "member": name,
                    "change": "member_added",
                    "install_state": new_facts.get("install_state"),
                    "card_state": new_facts.get("card_state"),
                    "roster_source": new_facts.get("roster_source"),
                }),
            )),
            Some(old_facts) => {
                let old_state = old_facts.get("card_state").and_then(Value::as_str);
                let new_state = new_facts.get("card_state").and_then(Value::as_str);
                if old_state != new_state {
                    out.push((
                        CENSUS_CHANGED.to_string(),
                        json!({
                            "member": name,
                            "change": "card_verdict",
                            "from": old_state,
                            "to": new_state,
                            "reasons": new_facts.get("card_reasons").cloned().unwrap_or(json!([])),
                        }),
                    ));
                }
                let verdict_changed = old_state != new_state;
                let mut fields: Vec<&str> = Vec::new();
                let mut from = serde_json::Map::new();
                let mut to = serde_json::Map::new();
                for field in [
                    "install_state",
                    "bins",
                    "roster_source",
                    "roster_commit",
                    "card_version",
                    "card_interface",
                    "card_declared_tools",
                    "server_json_present",
                    "server_json_version",
                ] {
                    // A version change that flipped the verdict
                    // is reported by the verdict event alone.
                    if verdict_changed && field == "card_version" {
                        continue;
                    }
                    if old_facts.get(field) != new_facts.get(field) {
                        fields.push(field);
                        from.insert(
                            field.to_string(),
                            old_facts.get(field).cloned().unwrap_or(Value::Null),
                        );
                        to.insert(
                            field.to_string(),
                            new_facts.get(field).cloned().unwrap_or(Value::Null),
                        );
                    }
                }
                if !fields.is_empty() {
                    out.push((
                        CENSUS_CHANGED.to_string(),
                        json!({
                            "member": name,
                            "change": "member_changed",
                            "fields": fields,
                            "from": from,
                            "to": to,
                        }),
                    ));
                }
            }
        }
    }
    for name in old_members.keys() {
        if !new_members.contains_key(name) {
            out.push((
                CENSUS_CHANGED.to_string(),
                json!({"member": name, "change": "member_removed"}),
            ));
        }
    }
    // Drift transitions: the key set is (kind, member, detail).
    let keyset = |snap: &Value| -> BTreeSet<(String, String, String)> {
        snap.get("drift")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|k| {
                        (
                            k.get("kind")
                                .and_then(Value::as_str)
                                .unwrap_or("?")
                                .to_string(),
                            k.get("member")
                                .and_then(Value::as_str)
                                .unwrap_or("?")
                                .to_string(),
                            k.get("detail")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let (old_keys, new_keys) = (keyset(old), keyset(new));
    for (kind, member, detail) in new_keys.difference(&old_keys) {
        out.push((
            DRIFT_TRANSITION.to_string(),
            json!({
                "transition": "entered",
                "kind": kind,
                "member": member,
                "detail": detail,
            }),
        ));
    }
    for (kind, member, detail) in old_keys.difference(&new_keys) {
        out.push((
            DRIFT_TRANSITION.to_string(),
            json!({
                "transition": "cleared",
                "kind": kind,
                "member": member,
                "detail": detail,
            }),
        ));
    }
    out
}

/// Observe the fleet once: diff against the persisted snapshot,
/// append any differences to the durable log, compact to the
/// retention window, persist. The first observation baselines
/// silently. Returns the store as it now stands.
fn observe(cfg: &Config) -> EventResult<Store> {
    let dir = events_dir(cfg);
    let _lock = acquire_store_lock(&dir)?;
    let mut store = load_store(&dir)?;
    let fresh = observe_snapshot(cfg)?;
    match &store.snapshot {
        None => {
            store.snapshot = Some(fresh);
        }
        Some(old) => {
            let diffs = diff_snapshots(old, &fresh);
            for (name, data) in diffs {
                store.head_seq += 1;
                store.events.push(LoggedEvent {
                    seq: store.head_seq,
                    ts_ms: now_ms(),
                    name,
                    data,
                });
            }
            store.snapshot = Some(fresh);
        }
    }
    if store.events.len() > RETENTION {
        let cut = store.events.len() - RETENTION;
        store.events.drain(..cut);
    }
    persist_store(&dir, &store)?;
    Ok(store)
}

// ---------- events/list ----------

/// `events/list` — the two event types, one page (the set is
/// static, so a pagination cursor is accepted and never
/// continued).
pub fn list(_cfg: &Config, params: &Value) -> EventResult<Value> {
    if !params.is_null() && !params.is_object() {
        return Err(EventError::invalid_params(
            "events/list params must be an object",
        ));
    }
    Ok(json!({
        "resultType": "complete",
        "events": descriptors(),
    }))
}

// ---------- events/poll ----------

struct PollArgs {
    member: Option<String>,
}

/// `events/poll` params, decoded and validated.
struct ParsedPoll {
    name: String,
    args: PollArgs,
    cursor_seq: Option<u64>,
    max_age_ms: Option<u64>,
    max_events: usize,
}

fn parse_poll_params(params: &Value) -> EventResult<ParsedPoll> {
    let Some(obj) = params.as_object() else {
        return Err(EventError::invalid_params(
            "events/poll params must be an object",
        ));
    };
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| EventError::invalid_params("events/poll requires a `name`"))?
        .to_string();
    if !is_event_type(&name) {
        return Err(EventError::not_found_event(&name));
    }
    let mut member = None;
    if let Some(args) = obj.get("arguments") {
        let Some(args) = args.as_object() else {
            return Err(EventError::invalid_params(
                "events/poll `arguments` must be an object",
            ));
        };
        for key in args.keys() {
            if key != "member" {
                return Err(EventError::invalid_params(format!(
                    "unknown subscription argument: {key}"
                )));
            }
        }
        if let Some(m) = args.get("member") {
            member = Some(
                m.as_str()
                    .ok_or_else(|| {
                        EventError::invalid_params(
                            "subscription argument `member` must be a string",
                        )
                    })?
                    .to_string(),
            );
        }
    }
    let cursor_seq = match obj.get("cursor") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(parse_cursor(text)?),
        Some(_) => {
            return Err(EventError::invalid_params(
                "events/poll `cursor` must be a string or null",
            ));
        }
    };
    let max_age_ms = match obj.get("maxAgeMs") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| {
            EventError::invalid_params("events/poll `maxAgeMs` must be a non-negative integer")
        })?),
    };
    let max_events = match obj.get("maxEvents") {
        None | Some(Value::Null) => DEFAULT_MAX_EVENTS,
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| {
                EventError::invalid_params("events/poll `maxEvents` must be a positive integer")
            })?;
            if n == 0 {
                return Err(EventError::invalid_params(
                    "events/poll `maxEvents` must be a positive integer",
                ));
            }
            usize::try_from(n)
                .unwrap_or(MAX_MAX_EVENTS)
                .min(MAX_MAX_EVENTS)
        }
    };
    Ok(ParsedPoll {
        name,
        args: PollArgs { member },
        cursor_seq,
        max_age_ms,
        max_events,
    })
}

fn format_cursor(seq: u64) -> String {
    format!("{CURSOR_PREFIX}{seq}")
}

fn parse_cursor(text: &str) -> EventResult<u64> {
    text.strip_prefix(CURSOR_PREFIX)
        .and_then(|n| n.parse::<u64>().ok())
        .ok_or_else(|| EventError::invalid_params("cursor is not a bespoke events cursor"))
}

/// One subscription's serve parameters (the poll request,
/// decoded).
struct ServeRequest<'a> {
    name: &'a str,
    member: Option<&'a str>,
    cursor_seq: u64,
    max_age_ms: Option<u64>,
    max_events: usize,
    now: u64,
}

/// Serve one subscription from the retained log. Pure: the
/// battery exercises paging, filtering, the age floor, and the
/// retention gap here without a fleet.
fn serve(events: &[LoggedEvent], head_seq: u64, req: &ServeRequest) -> Value {
    let first_retained = events.first().map(|e| e.seq).unwrap_or(head_seq + 1);
    // A cursor behind the retained window means events the
    // client never saw are gone: the gap is signalled, and what
    // can still be served is served.
    let mut truncated = req.cursor_seq + 1 < first_retained;
    let floor = req.max_age_ms.map(|age| req.now.saturating_sub(age));
    let mut matching: Vec<&LoggedEvent> = Vec::new();
    for e in events
        .iter()
        .filter(|e| e.seq > req.cursor_seq && e.name == req.name)
    {
        if req
            .member
            .is_some_and(|m| e.data.get("member").and_then(Value::as_str) != Some(m))
        {
            continue;
        }
        if let Some(floor) = floor
            && e.ts_ms < floor
        {
            truncated = true;
            continue;
        }
        matching.push(e);
    }
    let (page, has_more, out_cursor) = if matching.len() > req.max_events {
        let page: Vec<&LoggedEvent> = matching[..req.max_events].to_vec();
        let last = page.last().map(|e| e.seq).unwrap_or(req.cursor_seq);
        (page, true, last)
    } else {
        (matching, false, head_seq)
    };
    json!({
        "resultType": "complete",
        "events": page.iter().map(|e| e.occurrence()).collect::<Vec<_>>(),
        "cursor": format_cursor(out_cursor),
        "truncated": truncated,
        "hasMore": has_more,
        "nextPollMs": NEXT_POLL_MS,
    })
}

/// `events/poll` — observe, then serve the subscription from
/// the durable log. A null cursor bootstraps: observe, return
/// no events and a fresh cursor at the head.
pub fn poll(cfg: &Config, params: &Value) -> EventResult<Value> {
    let parsed = parse_poll_params(params)?;
    let store = observe(cfg)?;
    let Some(cursor_seq) = parsed.cursor_seq else {
        return Ok(json!({
            "resultType": "complete",
            "events": [],
            "cursor": format_cursor(store.head_seq),
            "truncated": false,
            "hasMore": false,
            "nextPollMs": NEXT_POLL_MS,
        }));
    };
    Ok(serve(
        &store.events,
        store.head_seq,
        &ServeRequest {
            name: &parsed.name,
            member: parsed.args.member.as_deref(),
            cursor_seq,
            max_age_ms: parsed.max_age_ms,
            max_events: parsed.max_events,
            now: now_ms(),
        },
    ))
}

// ---------- CLI adapters (the hand surface reads the same ops) ----------

fn to_failure(e: EventError) -> ops::Failure {
    match e.code {
        INVALID_PARAMS => ops::Failure::params(e.message),
        NOT_FOUND => ops::Failure::domain("BSP-NO-SUCH-EVENT", e.message),
        _ => ops::Failure::domain("BSP-EVENTS", e.message),
    }
}

pub fn list_cli(cfg: &Config, params: &Value) -> ops::OpResult {
    list(cfg, params).map_err(to_failure)
}

pub fn poll_cli(cfg: &Config, params: &Value) -> ops::OpResult {
    poll(cfg, params).map_err(to_failure)
}

// ---------- tests ----------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_known_values() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_700_000_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(rfc3339(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
        // Leap day.
        assert_eq!(rfc3339(1_709_164_800_000), "2024-02-29T00:00:00Z");
    }

    #[test]
    fn cursor_roundtrip_and_refusals() {
        assert_eq!(parse_cursor(&format_cursor(42)).unwrap(), 42);
        assert!(parse_cursor("nonsense").is_err());
        assert!(parse_cursor("bsev1:").is_err());
        assert!(parse_cursor("bsev1:-1").is_err());
        // The twin's cursor namespace is not bespoke's.
        assert!(parse_cursor("gsev1:42").is_err());
    }

    fn snap(members: &[(&str, &str)], drift: &[(&str, &str, &str)]) -> Value {
        let mut map = serde_json::Map::new();
        for (name, state) in members {
            map.insert(
                (*name).to_string(),
                json!({
                    "install_state": "installed",
                    "bins": ["x"],
                    "roster_source": "roster",
                    "roster_commit": "aaaa1111",
                    "card_state": state,
                    "card_reasons": [],
                    "card_version": "1.0.0",
                    "card_interface": "mcp",
                    "card_declared_tools": 2,
                    "server_json_present": true,
                    "server_json_version": "1.0.0",
                }),
            );
        }
        json!({
            "members": map,
            "drift": drift.iter().map(|(k, m, d)| json!({"kind": k, "member": m, "detail": d})).collect::<Vec<_>>(),
        })
    }

    #[test]
    fn diff_names_add_remove_verdict_and_drift() {
        let old = snap(&[("alpha", "present"), ("beta", "present")], &[]);
        let new = snap(
            &[("alpha", "disagreeing"), ("gamma", "present")],
            &[("card", "alpha", "card disagreeing: version skew")],
        );
        let diffs = diff_snapshots(&old, &new);
        let changes: Vec<(&str, &str)> = diffs
            .iter()
            .map(|(_n, d)| {
                (
                    d.get("change").and_then(Value::as_str).unwrap_or(""),
                    d.get("member").and_then(Value::as_str).unwrap_or(""),
                )
            })
            .collect();
        assert!(changes.contains(&("card_verdict", "alpha")), "{diffs:?}");
        assert!(changes.contains(&("member_added", "gamma")), "{diffs:?}");
        assert!(changes.contains(&("member_removed", "beta")), "{diffs:?}");
        let drift: Vec<&Value> = diffs
            .iter()
            .filter(|(n, _)| n == DRIFT_TRANSITION)
            .map(|(_, d)| d)
            .collect();
        assert_eq!(drift.len(), 1);
        assert_eq!(drift[0]["transition"], "entered");
        assert_eq!(drift[0]["kind"], "card");
    }

    #[test]
    fn diff_of_identical_snapshots_is_empty() {
        let s = snap(&[("alpha", "present")], &[("card", "alpha", "x")]);
        assert!(diff_snapshots(&s, &s).is_empty());
    }

    fn req<'a>(
        name: &'a str,
        member: Option<&'a str>,
        cursor_seq: u64,
        max_age_ms: Option<u64>,
        max_events: usize,
    ) -> ServeRequest<'a> {
        ServeRequest {
            name,
            member,
            cursor_seq,
            max_age_ms,
            max_events,
            now: 2_000_000,
        }
    }

    fn logged(seq: u64, name: &str, member: &str, ts_ms: u64) -> LoggedEvent {
        LoggedEvent {
            seq,
            ts_ms,
            name: name.to_string(),
            data: json!({"member": member, "change": "member_changed"}),
        }
    }

    #[test]
    fn serve_pages_filters_and_signals_gaps() {
        let events: Vec<LoggedEvent> = (1..=6)
            .map(|i| {
                logged(
                    i,
                    if i % 2 == 0 {
                        DRIFT_TRANSITION
                    } else {
                        CENSUS_CHANGED
                    },
                    if i % 3 == 0 { "beta" } else { "alpha" },
                    1_000_000 + i * 1000,
                )
            })
            .collect();
        // Full drain of the census class from position 0.
        let r = serve(&events, 6, &req(CENSUS_CHANGED, None, 0, None, 50));
        assert_eq!(r["events"].as_array().unwrap().len(), 3);
        assert_eq!(r["cursor"], "bsev1:6");
        assert_eq!(r["hasMore"], false);
        assert_eq!(r["truncated"], false);
        // Member filter.
        let r = serve(&events, 6, &req(CENSUS_CHANGED, Some("beta"), 0, None, 50));
        assert_eq!(r["events"].as_array().unwrap().len(), 1);
        assert_eq!(r["events"][0]["data"]["member"], "beta");
        // Paging: one at a time, cursor tracks the page.
        let r = serve(&events, 6, &req(CENSUS_CHANGED, None, 0, None, 1));
        assert_eq!(r["events"].as_array().unwrap().len(), 1);
        assert_eq!(r["hasMore"], true);
        assert_eq!(r["cursor"], "bsev1:1");
        // Age floor skips everything: truncated, empty, head cursor.
        let r = serve(&events, 6, &req(CENSUS_CHANGED, None, 0, Some(10), 50));
        assert_eq!(r["events"].as_array().unwrap().len(), 0);
        assert_eq!(r["truncated"], true);
        assert_eq!(r["cursor"], "bsev1:6");
        // Retention gap: log starts at seq 4, client sits at 1.
        let r = serve(&events[3..], 6, &req(CENSUS_CHANGED, None, 1, None, 50));
        assert_eq!(r["truncated"], true);
    }

    #[test]
    fn poll_params_refuse_bad_shapes() {
        // A literal, never the operator's live config.
        let cfg = Config {
            opt_root: "/nonexistent".into(),
            roster_path: "/nonexistent".into(),
            mirror_root: "/nonexistent".into(),
            catalogue_root: "/nonexistent".into(),
            skills_roots: Vec::new(),
            trim_roots: Vec::new(),
            state_dir: "/nonexistent".into(),
            home: "/nonexistent".into(),
        };
        // Unknown event type: NotFound with the kind discriminator.
        let err = poll(&cfg, &json!({"name": "nope"})).unwrap_err();
        assert_eq!(err.code, NOT_FOUND);
        assert_eq!(err.data.unwrap()["kind"], "event");
        // Missing name / bad cursor / bad argument: InvalidParams.
        assert_eq!(poll(&cfg, &json!({})).unwrap_err().code, INVALID_PARAMS);
        assert_eq!(
            poll(&cfg, &json!({"name": CENSUS_CHANGED, "cursor": "zz"}))
                .unwrap_err()
                .code,
            INVALID_PARAMS
        );
        assert_eq!(
            poll(
                &cfg,
                &json!({"name": CENSUS_CHANGED, "arguments": {"bogus": 1}})
            )
            .unwrap_err()
            .code,
            INVALID_PARAMS
        );
    }
}
