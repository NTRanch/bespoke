//! The template-manager write path: bespoke ↔ boudoir.
//!
//! The NTRanch mirror of gunsmith's write path (its record of
//! 2026-12-09), adapted to boudoir's own catalogue shape —
//! the mechanism mirrors, the data does not cross Bloch's
//! line:
//! - **Supersession only.** A catalogue entry changes by
//!   moving its pin — for boudoir the pin is the entry's
//!   `sha256`, the freeze hash of the template document under
//!   the canonical byte form (FORMATS.md) — as a pin-move
//!   commit in the boudoir tree plus an enrolment-ledger
//!   entry. No operation edits an entry in place; a
//!   "supersession" whose content hashes to the current pin
//!   is refused (`BSP-CAT-INPLACE`).
//! - **Evaluate → queue → gated landing.** Bespoke censuses
//!   and queues an update together with the gates it
//!   requires; gate *execution* stays with lanes. Enrolment
//!   demands evidence for every required gate
//!   (`BSP-CAT-GATE-EVIDENCE`) but never runs a gate itself.
//! - **Adapt gate.** `payload-change` and `source-update`
//!   landings additionally require the `adapt-check` gate:
//!   its evidence is a sealed adapt-check run over the entry
//!   (the ADAPT-CHECK spec, `crate::adapt`), and a NOT-YET
//!   verdict — or evidence carrying no verdict line at all —
//!   refuses the landing (`BSP-CAT-ADAPT-FAILED`). Absent
//!   evidence refuses as any missing gate
//!   (`BSP-CAT-GATE-EVIDENCE`).
//! - **Single writer.** Every mutating operation takes the
//!   writer lock first; a second live writer is refused
//!   (`BSP-CAT-WRITER-LOCK`). A lock whose holder is gone
//!   (or is this process, i.e. leaked by an earlier op) is
//!   stale and is taken over, with the takeover reported.
//! - **Stale base.** Queueing pins the entry's current
//!   sha256 (and path) as the base; enrolment re-checks it.
//!   A catalogue that moved under a queued update refuses
//!   the landing (`BSP-CAT-STALE-BASE`) — the update is
//!   re-queued against the new base, never forced.
//! - **Pending fulfilment.** An entry at `status: pending`
//!   carries no pin; queueing one names the `proposed_path`
//!   that will fulfil its slot, and enrolment lands it as an
//!   enrolled entry (path + computed freeze hash,
//!   `pending_source` cleared).
//!
//! State lives outside the catalogue tree, in bespoke's
//! state dir: `catalogue-queue.json` (the queue) and
//! `catalogue-enrolments.jsonl` (the append-only enrolment
//! ledger). The only write inside the boudoir tree is the
//! enrolment's pin-move commit itself, and it rewrites
//! `catalogue/catalogue.json` in its canonical byte form
//! (the form the file already ships in, verified byte-for-
//! byte), so untouched entries never move.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::Config;
use crate::ops::{Failure, OpResult};

/// The template-done gates, as stable ids, in boudoir's own
/// vocabulary (the mirror of CELL-SHAPE §7's six):
/// `format-strict` (the document parses field-strict in its
/// declared format), `freeze-hash` (the pin is the content's
/// freeze hash), `resolve` (binding resolves where the
/// family carries a resolver), `provenance` (manifest-grade
/// provenance present), `catalogue-verify` (boudoir's own
/// catalogue verification passes), `docs-complete` (the
/// catalogue-facing docs name the change). Enrolment
/// evidence is keyed by these.
pub const GATES: [&str; 6] = [
    "format-strict",
    "freeze-hash",
    "resolve",
    "provenance",
    "catalogue-verify",
    "docs-complete",
];

/// The ADAPT-CHECK gate id (adapt-check/1, `crate::adapt`):
/// not one of boudoir's six — those are the template-done
/// battery; this is the landing gate the adapt-validation
/// placement adds beside it. Same id in both twins.
pub const ADAPT_GATE: &str = "adapt-check";

/// The payload-change landing set: all six boudoir gates
/// plus the adapt gate.
const GATES_PAYLOAD: [&str; 7] = [
    "format-strict",
    "freeze-hash",
    "resolve",
    "provenance",
    "catalogue-verify",
    "docs-complete",
    ADAPT_GATE,
];

/// The source-update landing set: its four gates plus the
/// adapt gate.
const GATES_SOURCE_UPDATE: [&str; 5] = [
    "format-strict",
    "freeze-hash",
    "resolve",
    "provenance",
    ADAPT_GATE,
];

/// Every gate id enrolment evidence may be keyed by:
/// boudoir's six plus the adapt gate.
fn gate_known(gate: &str) -> bool {
    GATES.contains(&gate) || gate == ADAPT_GATE
}

/// The change kinds the manager may queue — the same five
/// as gunsmith's, each mapped to the gates a landing must
/// evidence (see [`required_gates`]).
pub const CHANGE_KINDS: [&str; 5] = [
    "pin-bump",
    "payload-change",
    "source-update",
    "docs-pack",
    "header-licence",
];

const CATALOGUE_FILE_BYTES_MAX: u64 = 8 << 20;
const CATALOGUE_ENTRIES_MAX: usize = 4096;
const TEXT_FIELD_CHARS_MAX: usize = 4096;
const QUEUE_ENTRIES_MAX: usize = 1024;
const LEDGER_BYTES_MAX: u64 = 16 << 20;

/// The gates a change of `kind` must evidence at enrolment.
/// `None` for an unknown kind. The mapping is the manager's
/// whole judgement surface, mirroring gunsmith's: mechanical
/// drift fixes (header-licence) carry the lightest set; a
/// payload change carries all six plus the adapt gate; a
/// source update carries its four plus the adapt gate.
pub fn required_gates(kind: &str) -> Option<&'static [&'static str]> {
    match kind {
        "pin-bump" => Some(&[
            "format-strict",
            "freeze-hash",
            "resolve",
            "provenance",
            "catalogue-verify",
        ]),
        "payload-change" => Some(&GATES_PAYLOAD),
        "source-update" => Some(&GATES_SOURCE_UPDATE),
        "docs-pack" => Some(&["catalogue-verify", "docs-complete"]),
        "header-licence" => Some(&["provenance", "docs-complete"]),
        _ => None,
    }
}

/// One catalogue entry in the `boudoir-catalogue/1` shape
/// (FORMATS.md): closed field set, Bloch `content_label`,
/// enrolled entries carrying `path` + `sha256`, pending
/// entries carrying neither and naming a `pending_source`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueEntry {
    pub id: String,
    pub family: String,
    pub format: String,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub content_label: String,
    pub status: String,
    pub pending_source: Option<String>,
}

fn invalid(message: String) -> Failure {
    Failure::domain("BSP-CAT-INVALID", message)
}

fn io_failure(context: &str, error: std::io::Error) -> Failure {
    Failure::domain("BSP-CAT-IO", format!("{context}: {error}"))
}

/// The canonical byte form of a JSON document (FORMATS.md):
/// object keys sorted, no insignificant whitespace, standard
/// string escapes, numbers in the shortest round-trip
/// decimal form. Written by hand over the parsed value so
/// the result never depends on map-ordering features.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => {
            // serde_json's string serialisation is exactly
            // the standard-escapes, raw-UTF-8 form.
            out.push_str(&serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string()));
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_string()));
                out.push(':');
                write_canonical(&map[*key], out);
            }
            out.push('}');
        }
    }
}

/// The freeze hash of a template document: SHA-256 over its
/// canonical byte form. The bytes are the document as stored
/// (or as committed); anything that does not parse as JSON
/// carries no freeze hash and is refused by name.
pub fn freeze_hash_of_bytes(bytes: &[u8]) -> Result<String, Failure> {
    let text = std::str::from_utf8(bytes).map_err(|e| {
        Failure::domain(
            "BSP-CAT-REF-INVALID",
            format!("template document is not UTF-8: {e}"),
        )
    })?;
    let value: Value = serde_json::from_str(text).map_err(|e| {
        Failure::domain(
            "BSP-CAT-REF-INVALID",
            format!("template document does not parse as JSON: {e}"),
        )
    })?;
    let canonical = canonical_json(&value);
    let digest = Sha256::digest(canonical.as_bytes());
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

const ENTRY_FIELDS: [&str; 9] = [
    "content_label",
    "family",
    "format",
    "id",
    "path",
    "pending_source",
    "provenance",
    "sha256",
    "status",
];

const CONTENT_LABELS: [&str; 3] = ["nsfw", "nsfw-pure", "sfw"];

fn entry_string(entry: &Value, field: &str) -> Result<String, Failure> {
    entry
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| invalid(format!("catalogue entry field `{field}` must be a string")))
}

fn entry_nullable_string(entry: &Value, field: &str) -> Result<Option<String>, Failure> {
    match entry.get(field) {
        Some(Value::Null) | None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(invalid(format!(
            "catalogue entry field `{field}` must be a string or null"
        ))),
    }
}

/// Parse one entry strictly — the closed field set, the
/// closed label set, and the enrolled/pending shape law
/// from FORMATS.md. Anything outside that shape is a typed
/// refusal, never a guess, so the manager never writes to a
/// catalogue it only half-understood.
fn parse_entry(entry: &Value) -> Result<CatalogueEntry, Failure> {
    let Some(object) = entry.as_object() else {
        return Err(invalid("catalogue entry is not an object".to_string()));
    };
    for key in object.keys() {
        if !ENTRY_FIELDS.contains(&key.as_str()) {
            return Err(invalid(format!(
                "catalogue entry carries unknown field `{key}`"
            )));
        }
    }
    let id = entry_string(entry, "id")?;
    let family = entry_string(entry, "family")?;
    let format = entry_string(entry, "format")?;
    let content_label = entry_string(entry, "content_label")?;
    if !CONTENT_LABELS.contains(&content_label.as_str()) {
        return Err(invalid(format!(
            "catalogue entry {id} carries content_label `{content_label}` outside the closed set"
        )));
    }
    let status = entry_string(entry, "status")?;
    let path = entry_nullable_string(entry, "path")?;
    let sha256 = entry_nullable_string(entry, "sha256")?;
    let pending_source = entry_nullable_string(entry, "pending_source")?;
    let provenance = entry
        .get("provenance")
        .filter(|p| p.is_object())
        .ok_or_else(|| invalid(format!("catalogue entry {id} carries no provenance object")))?;
    match status.as_str() {
        "enrolled" => {
            if path.is_none() || sha256.is_none() {
                return Err(invalid(format!(
                    "catalogue entry {id} is enrolled but carries no path/sha256 pin"
                )));
            }
            if pending_source.is_some() {
                return Err(invalid(format!(
                    "catalogue entry {id} is enrolled but still names a pending_source"
                )));
            }
            for field in ["source_workflow", "record", "date"] {
                let present = provenance
                    .get(field)
                    .and_then(Value::as_str)
                    .map(|text| !text.trim().is_empty())
                    .unwrap_or(false);
                if !present {
                    return Err(invalid(format!(
                        "catalogue entry {id} provenance lacks a non-empty `{field}`"
                    )));
                }
            }
        }
        "pending" => {
            if path.is_some() || sha256.is_some() {
                return Err(invalid(format!(
                    "catalogue entry {id} is pending but already carries a pin"
                )));
            }
            let named = pending_source
                .as_deref()
                .map(|text| !text.trim().is_empty())
                .unwrap_or(false);
            if !named {
                return Err(invalid(format!(
                    "catalogue entry {id} is pending but names no pending_source"
                )));
            }
        }
        other => {
            return Err(invalid(format!(
                "catalogue entry {id} carries status `{other}` outside the closed set"
            )));
        }
    }
    Ok(CatalogueEntry {
        id,
        family,
        format,
        path,
        sha256,
        content_label,
        status,
        pending_source,
    })
}

/// Parse the whole `boudoir-catalogue/1` document strictly.
pub fn parse_catalogue(doc: &Value) -> Result<Vec<CatalogueEntry>, Failure> {
    let Some(object) = doc.as_object() else {
        return Err(invalid("catalogue.json is not an object".to_string()));
    };
    for key in object.keys() {
        if !["entries", "format", "version"].contains(&key.as_str()) {
            return Err(invalid(format!(
                "catalogue.json carries unknown field `{key}`"
            )));
        }
    }
    if doc.get("format").and_then(Value::as_str) != Some("boudoir-catalogue/1") {
        return Err(invalid(
            "catalogue.json format is not `boudoir-catalogue/1`".to_string(),
        ));
    }
    let version_ok = doc
        .get("version")
        .and_then(Value::as_u64)
        .map(|v| v >= 1)
        .unwrap_or(false);
    if !version_ok {
        return Err(invalid(
            "catalogue.json version must be an integer >= 1".to_string(),
        ));
    }
    let Some(entries) = doc.get("entries").and_then(Value::as_array) else {
        return Err(invalid(
            "catalogue.json carries no `entries` list".to_string(),
        ));
    };
    if entries.len() > CATALOGUE_ENTRIES_MAX {
        return Err(invalid(format!(
            "catalogue.json carries more than {CATALOGUE_ENTRIES_MAX} entries"
        )));
    }
    let mut parsed = Vec::with_capacity(entries.len());
    let mut seen: Vec<String> = Vec::new();
    for entry in entries {
        let entry = parse_entry(entry)?;
        if seen.contains(&entry.id) {
            return Err(invalid(format!(
                "catalogue.json carries entry {} twice",
                entry.id
            )));
        }
        seen.push(entry.id.clone());
        parsed.push(entry);
    }
    Ok(parsed)
}

/// Run git in the catalogue tree. Returns trimmed stdout on
/// success, the trimmed stderr text on failure; the caller
/// maps failures to its own refusal code.
fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| format!("spawn git: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Raw bytes of `path` as committed at `git_ref`
/// (`git show ref:path`), or `None` when absent there.
fn file_bytes_at_ref(root: &Path, git_ref: &str, path: &str) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("show")
        .arg(format!("{git_ref}:{path}"))
        .output()
        .ok()?;
    if output.status.success() {
        Some(output.stdout)
    } else {
        None
    }
}

fn commit_exists(root: &Path, git_ref: &str) -> bool {
    git(root, &["cat-file", "-e", &format!("{git_ref}^{{commit}}")]).is_ok()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn pid_alive(pid: u32) -> bool {
    // Linux /proc: the estate's servers run on Linux (primo,
    // hatch). A pid with no /proc entry is gone.
    Path::new(&format!("/proc/{pid}")).exists()
}

/// The single-writer lock. Held only for the duration of one
/// mutating op; released on drop, and only if the file still
/// carries this holder's token (a takeover victim must not
/// delete its successor's lock).
struct WriterLock {
    path: PathBuf,
    token: String,
}

impl Drop for WriterLock {
    fn drop(&mut self) {
        if let Ok(text) = fs::read_to_string(&self.path)
            && let Ok(holder) = serde_json::from_str::<Value>(&text)
            && holder.get("token").and_then(Value::as_str) == Some(self.token.as_str())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn lock_holder(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Acquire the writer lock for `op`. Returns the lock and an
/// optional takeover note (present when a stale lock was
/// displaced). A live foreign holder is `BSP-CAT-WRITER-LOCK`.
fn acquire_writer_lock(cfg: &Config, op: &str) -> Result<(WriterLock, Option<String>), Failure> {
    fs::create_dir_all(&cfg.state_dir).map_err(|e| io_failure("create state dir", e))?;
    let path = cfg.state_dir.join("catalogue-writer.lock");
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
        "op": op,
        "started_unix": now_unix(),
    })
    .to_string();
    let mut note: Option<String> = None;
    for _attempt in 0..2 {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                file.write_all(body.as_bytes())
                    .map_err(|e| io_failure("write writer lock", e))?;
                return Ok((WriterLock { path, token }, note));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let holder = lock_holder(&path);
                let holder_pid = holder
                    .as_ref()
                    .and_then(|h| h.get("pid"))
                    .and_then(Value::as_u64)
                    .and_then(|p| u32::try_from(p).ok());
                let foreign_live = holder_pid
                    .map(|pid| pid != std::process::id() && pid_alive(pid))
                    .unwrap_or(false);
                if foreign_live {
                    return Err(Failure::domain(
                        "BSP-CAT-WRITER-LOCK",
                        format!(
                            "catalogue writer lock held by pid {} (op {})",
                            holder_pid.unwrap_or(0),
                            holder
                                .as_ref()
                                .and_then(|h| h.get("op"))
                                .and_then(Value::as_str)
                                .unwrap_or("unknown"),
                        ),
                    ));
                }
                note = Some(format!(
                    "took over stale writer lock (previous holder pid {})",
                    holder_pid.unwrap_or(0)
                ));
                let _ = fs::remove_file(&path);
            }
            Err(e) => return Err(io_failure("create writer lock", e)),
        }
    }
    Err(Failure::domain(
        "BSP-CAT-WRITER-LOCK",
        "could not acquire the catalogue writer lock after a stale takeover".to_string(),
    ))
}

/// The queue file: a JSON array of queue entries. Rewritten
/// atomically (temp file + rename in the same dir) on change.
fn load_queue(cfg: &Config) -> Result<Vec<Value>, Failure> {
    let path = cfg.state_dir.join("catalogue-queue.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_failure("read catalogue queue", e)),
    };
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| invalid(format!("catalogue-queue.json is malformed: {e}")))?;
    let Some(array) = parsed.as_array() else {
        return Err(invalid(
            "catalogue-queue.json is not a JSON array".to_string(),
        ));
    };
    if array.len() > QUEUE_ENTRIES_MAX {
        return Err(invalid(format!(
            "catalogue queue carries more than {QUEUE_ENTRIES_MAX} entries"
        )));
    }
    Ok(array.clone())
}

fn save_queue(cfg: &Config, queue: &[Value]) -> Result<(), Failure> {
    fs::create_dir_all(&cfg.state_dir).map_err(|e| io_failure("create state dir", e))?;
    let path = cfg.state_dir.join("catalogue-queue.json");
    let temp = cfg.state_dir.join("catalogue-queue.json.tmp");
    let text = serde_json::to_string_pretty(&Value::Array(queue.to_vec()))
        .map_err(|e| invalid(format!("serialise catalogue queue: {e}")))?;
    fs::write(&temp, text).map_err(|e| io_failure("write catalogue queue", e))?;
    fs::rename(&temp, &path).map_err(|e| io_failure("rename catalogue queue", e))?;
    Ok(())
}

/// The enrolment ledger: append-only JSONL, one enrolment per
/// line. Read whole (bounded) for status and sequence numbers.
fn load_enrolments(cfg: &Config) -> Result<Vec<Value>, Failure> {
    let path = cfg.state_dir.join("catalogue-enrolments.jsonl");
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_failure("stat enrolment ledger", e)),
    };
    if meta.len() > LEDGER_BYTES_MAX {
        return Err(invalid(
            "enrolment ledger exceeds its read bound".to_string(),
        ));
    }
    let text = fs::read_to_string(&path).map_err(|e| io_failure("read enrolment ledger", e))?;
    let mut entries = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let parsed: Value = serde_json::from_str(line).map_err(|e| {
            invalid(format!(
                "enrolment ledger line {} is malformed: {e}",
                index + 1
            ))
        })?;
        entries.push(parsed);
    }
    Ok(entries)
}

fn append_enrolment(cfg: &Config, entry: &Value) -> Result<(), Failure> {
    fs::create_dir_all(&cfg.state_dir).map_err(|e| io_failure("create state dir", e))?;
    let path = cfg.state_dir.join("catalogue-enrolments.jsonl");
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| io_failure("open enrolment ledger", e))?;
    let line =
        serde_json::to_string(entry).map_err(|e| invalid(format!("serialise enrolment: {e}")))?;
    writeln!(file, "{line}").map_err(|e| io_failure("append enrolment", e))?;
    Ok(())
}

/// The catalogue, read and parsed: the document (kept whole
/// so enrolment can move one entry's pin and re-serialise
/// the rest byte-identically) plus the strict entry view.
/// A missing `catalogue/catalogue.json` means the write
/// path is not configured for this tree.
struct Catalogue {
    entries: Vec<CatalogueEntry>,
    doc: Value,
}

fn catalogue_file(cfg: &Config) -> PathBuf {
    cfg.catalogue_root.join("catalogue").join("catalogue.json")
}

fn read_catalogue(cfg: &Config) -> Result<Catalogue, Failure> {
    let path = catalogue_file(cfg);
    let meta = fs::metadata(&path).map_err(|_| {
        Failure::domain(
            "BSP-CAT-UNCONFIGURED",
            format!(
                "no catalogue/catalogue.json under {} — the catalogue write path is not configured",
                cfg.catalogue_root.display()
            ),
        )
    })?;
    if meta.len() > CATALOGUE_FILE_BYTES_MAX {
        return Err(invalid("catalogue.json exceeds its read bound".to_string()));
    }
    let text = fs::read_to_string(&path).map_err(|e| io_failure("read catalogue.json", e))?;
    let doc: Value = serde_json::from_str(&text)
        .map_err(|e| invalid(format!("catalogue.json does not parse: {e}")))?;
    let entries = parse_catalogue(&doc)?;
    Ok(Catalogue { entries, doc })
}

fn find_entry<'a>(catalogue: &'a Catalogue, id: &str) -> Result<&'a CatalogueEntry, Failure> {
    catalogue
        .entries
        .iter()
        .find(|e| e.id == id)
        .ok_or_else(|| {
            Failure::domain(
                "BSP-CAT-NO-SUCH-ENTRY",
                format!("no catalogue entry named {id}"),
            )
        })
}

fn arg_string(args: &Value, name: &str) -> Result<String, Failure> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| Failure::params(format!("argument `{name}` must be a string")))
}

fn check_text(name: &str, value: &str) -> Result<(), Failure> {
    if value.chars().count() > TEXT_FIELD_CHARS_MAX {
        return Err(Failure::params(format!(
            "argument `{name}` exceeds {TEXT_FIELD_CHARS_MAX} characters"
        )));
    }
    Ok(())
}

/// The freeze hash a candidate commit would pin for `entry`:
/// the entry's document (at `path` — the entry's own path,
/// or the queued `proposed_path` for a pending entry) read
/// from `git_ref` in the catalogue tree and hashed. Absence
/// at the ref fails the freeze condition
/// (`BSP-CAT-REF-INVALID`) — the mirror of gunsmith's
/// check_catalogue condition.
fn candidate_hash(
    cfg: &Config,
    git_ref: &str,
    path: &str,
    entry_id: &str,
) -> Result<String, Failure> {
    let tree_path = format!("catalogue/{path}");
    let Some(bytes) = file_bytes_at_ref(&cfg.catalogue_root, git_ref, &tree_path) else {
        return Err(Failure::domain(
            "BSP-CAT-REF-INVALID",
            format!("{tree_path} does not exist at {git_ref} (the freeze condition)"),
        ));
    };
    let hash = freeze_hash_of_bytes(&bytes)?;
    // The document at the ref must be the entry it claims to
    // be: a hash move onto a different entry's document is
    // not a supersession of this one.
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| {
        Failure::domain(
            "BSP-CAT-REF-INVALID",
            format!("template document at {git_ref} does not parse: {e}"),
        )
    })?;
    if value.get("id").and_then(Value::as_str) != Some(entry_id) {
        return Err(Failure::domain(
            "BSP-CAT-REF-INVALID",
            format!(
                "template document at {git_ref} carries id {:?}, not {entry_id}",
                value.get("id").and_then(Value::as_str)
            ),
        ));
    }
    Ok(hash)
}

/// catalogue_status — the read side of the write path: every
/// entry with its pin, the queue (each entry carrying the
/// gates a landing must evidence — the gate-handoff shape
/// lanes consume), the enrolment ledger's tail, and the
/// writer-lock state. Takes no lock; a read never blocks a
/// writer.
pub fn status(cfg: &Config) -> OpResult {
    let catalogue = read_catalogue(cfg)?;
    let queue = load_queue(cfg)?;
    let enrolments = load_enrolments(cfg)?;
    let head = git(&cfg.catalogue_root, &["rev-parse", "HEAD"]).ok();
    let lock_path = cfg.state_dir.join("catalogue-writer.lock");
    let holder = lock_holder(&lock_path);
    let holder_pid = holder
        .as_ref()
        .and_then(|h| h.get("pid"))
        .and_then(Value::as_u64)
        .and_then(|p| u32::try_from(p).ok());
    let mut kinds = BTreeMap::new();
    for kind in CHANGE_KINDS {
        if let Some(gates) = required_gates(kind) {
            kinds.insert(kind, gates);
        }
    }
    let entries: Vec<Value> = catalogue
        .entries
        .iter()
        .map(|e| {
            json!({
                "id": e.id,
                "family": e.family,
                "format": e.format,
                "path": e.path,
                "sha256": e.sha256,
                "content_label": e.content_label,
                "status": e.status,
            })
        })
        .collect();
    let last: Vec<Value> = enrolments.iter().rev().take(5).cloned().collect();
    Ok(json!({
        "catalogue_root": cfg.catalogue_root.display().to_string(),
        "catalogue_head": head,
        "entries": entries,
        "change_kinds": kinds,
        "queue": queue,
        "enrolments": {"count": enrolments.len(), "last": last},
        "writer_lock": {
            "held": holder.is_some(),
            "holder_pid": holder_pid,
            "holder_alive": holder_pid.map(pid_alive),
            "op": holder.as_ref().and_then(|h| h.get("op")).and_then(Value::as_str),
        },
    }))
}

/// catalogue_queue — evaluate → queue. Records a proposed
/// supersession against the entry's current pin (its base),
/// with the gates the landing will have to evidence.
/// Queueing is not landing: nothing in the catalogue tree
/// changes here.
pub fn queue(cfg: &Config, args: &Value) -> OpResult {
    let entry_id = arg_string(args, "entry")?;
    let kind = arg_string(args, "kind")?;
    let evidence = arg_string(args, "evidence")?;
    check_text("evidence", &evidence)?;
    if evidence.trim().is_empty() {
        return Err(Failure::params(
            "argument `evidence` must name the census finding behind the update".to_string(),
        ));
    }
    let summary = match args.get("summary") {
        Some(value) => {
            let text = value.as_str().ok_or_else(|| {
                Failure::params("argument `summary` must be a string".to_string())
            })?;
            check_text("summary", text)?;
            text.to_string()
        }
        None => String::new(),
    };
    let Some(gates) = required_gates(&kind) else {
        return Err(Failure::params(format!(
            "unknown change kind `{kind}`; kinds: {}",
            CHANGE_KINDS.join(", ")
        )));
    };
    if args
        .get("in_place")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(Failure::domain(
            "BSP-CAT-INPLACE",
            "in-place catalogue edits do not exist; queue a supersession instead".to_string(),
        ));
    }
    let proposed_path = match args.get("proposed_path") {
        Some(value) => {
            let text = value.as_str().ok_or_else(|| {
                Failure::params("argument `proposed_path` must be a string".to_string())
            })?;
            check_text("proposed_path", text)?;
            Some(text.to_string())
        }
        None => None,
    };
    let (_lock, lock_note) = acquire_writer_lock(cfg, "queue")?;
    let catalogue = read_catalogue(cfg)?;
    let entry = find_entry(&catalogue, &entry_id)?;
    if entry.status == "pending" && proposed_path.is_none() {
        return Err(Failure::params(format!(
            "entry {entry_id} is pending; queueing its fulfilment needs `proposed_path`"
        )));
    }
    let effective_path = proposed_path.clone().or_else(|| entry.path.clone());
    if let Some(proposed) = args.get("proposed_ref") {
        let proposed = proposed.as_str().ok_or_else(|| {
            Failure::params("argument `proposed_ref` must be a string".to_string())
        })?;
        if !commit_exists(&cfg.catalogue_root, proposed) {
            return Err(Failure::domain(
                "BSP-CAT-REF-INVALID",
                format!("proposed ref {proposed} is not a commit in the catalogue tree"),
            ));
        }
        if let (Some(current), Some(path)) = (&entry.sha256, &effective_path) {
            let candidate = candidate_hash(cfg, proposed, path, &entry_id)?;
            if candidate == *current {
                return Err(Failure::domain(
                    "BSP-CAT-INPLACE",
                    format!(
                        "proposed ref for {entry_id} hashes to its current pin — a supersession must move the pin"
                    ),
                ));
            }
        }
    }
    if let Some(proposed_sha) = args.get("proposed_sha") {
        let proposed_sha = proposed_sha.as_str().ok_or_else(|| {
            Failure::params("argument `proposed_sha` must be a string".to_string())
        })?;
        if entry.sha256.as_deref() == Some(proposed_sha) {
            return Err(Failure::domain(
                "BSP-CAT-INPLACE",
                format!(
                    "proposed sha for {entry_id} equals its current pin — a supersession must move the pin"
                ),
            ));
        }
    }
    let mut queue = load_queue(cfg)?;
    if queue.len() >= QUEUE_ENTRIES_MAX {
        return Err(Failure::domain(
            "BSP-CAT-INVALID",
            format!("catalogue queue is at its {QUEUE_ENTRIES_MAX}-entry bound"),
        ));
    }
    let queued = json!({
        "id": format!("q-{}-{:03}", crate::today(), queue.len() + 1),
        "entry": entry_id,
        "kind": kind,
        "summary": summary,
        "evidence": evidence,
        "base_sha": entry.sha256,
        "base_path": entry.path,
        "proposed_ref": args.get("proposed_ref").and_then(Value::as_str),
        "proposed_path": proposed_path,
        "required_gates": gates,
        "status": "queued",
        "queued_at": crate::today(),
        "queued_by": "bespoke",
    });
    queue.push(queued.clone());
    save_queue(cfg, &queue)?;
    Ok(json!({"queued": queued, "writer_lock_note": lock_note}))
}

/// The adapt gate's evidence check. The evidence for
/// `adapt-check` is a sealed adapt-check run over the entry —
/// the checker's own output shape, whose verdict line
/// decides: `VERDICT: ADAPTED` passes; `VERDICT: NOT-YET`
/// refuses naming the failing checks the run named; no
/// verdict line at all means the evidence is not a run and
/// refuses the same way (`BSP-CAT-ADAPT-FAILED`).
fn check_adapt_evidence(queue_id: &str, evidence: &str) -> Result<(), Failure> {
    for line in evidence.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("VERDICT:") else {
            continue;
        };
        let rest = rest.trim();
        if rest == "ADAPTED" {
            return Ok(());
        }
        if let Some(failing) = rest.strip_prefix("NOT-YET") {
            let failing = failing
                .trim()
                .trim_start_matches(['—', '-', ':'])
                .trim()
                .strip_prefix("failing:")
                .map(str::trim)
                .unwrap_or("");
            return Err(Failure::domain(
                "BSP-CAT-ADAPT-FAILED",
                if failing.is_empty() {
                    format!("queue entry {queue_id}: the adapt-check run over the entry is NOT-YET")
                } else {
                    format!(
                        "queue entry {queue_id}: the adapt-check run over the entry is NOT-YET — failing: {failing}"
                    )
                },
            ));
        }
        return Err(Failure::domain(
            "BSP-CAT-ADAPT-FAILED",
            format!(
                "queue entry {queue_id}: unrecognised adapt-check verdict `{rest}`; the evidence must be a sealed adapt-check run"
            ),
        ));
    }
    Err(Failure::domain(
        "BSP-CAT-ADAPT-FAILED",
        format!(
            "queue entry {queue_id}: the adapt-check evidence carries no verdict line; the evidence must be a sealed adapt-check run over the entry"
        ),
    ))
}

/// catalogue_enrol — the gated landing. Validates, in order:
/// the queue entry is still queued; the catalogue still
/// sits at the entry's base pin (`BSP-CAT-STALE-BASE`);
/// every required gate carries evidence
/// (`BSP-CAT-GATE-EVIDENCE`); where the adapt gate is
/// required, its evidence is a sealed adapt-check run whose
/// verdict is ADAPTED (`BSP-CAT-ADAPT-FAILED`); the new ref is a commit in
/// the tree whose entry document exists and hashes to a
/// pin different from the current one — the freeze
/// condition (`BSP-CAT-REF-INVALID`, `BSP-CAT-INPLACE`).
/// Only then: the pin-move commit in the catalogue tree
/// (the entry's sha256 — and, for a pending entry, its
/// path and status — move in `catalogue/catalogue.json`,
/// re-serialised in canonical form), the enrolment-ledger
/// append, the queue entry marked landed. A failed commit
/// rolls the working tree back. Bespoke never runs a gate;
/// it checks that the lane's evidence is present and named.
pub fn enrol(cfg: &Config, args: &Value) -> OpResult {
    let queue_id = arg_string(args, "queue_id")?;
    let new_ref = arg_string(args, "new_ref")?;
    let evidence_obj = args
        .get("gate_evidence")
        .and_then(Value::as_object)
        .ok_or_else(|| Failure::params("argument `gate_evidence` must be an object".to_string()))?;
    let (_lock, lock_note) = acquire_writer_lock(cfg, "enrol")?;
    let mut queue = load_queue(cfg)?;
    let Some(position) = queue
        .iter()
        .position(|q| q.get("id").and_then(Value::as_str) == Some(queue_id.as_str()))
    else {
        return Err(Failure::domain(
            "BSP-CAT-NO-SUCH-QUEUE",
            format!("no queue entry named {queue_id}"),
        ));
    };
    let queued = queue[position].clone();
    if queued.get("status").and_then(Value::as_str) != Some("queued") {
        return Err(Failure::domain(
            "BSP-CAT-STALE-BASE",
            format!("queue entry {queue_id} is already landed; queue a fresh supersession"),
        ));
    }
    let entry_id = queued
        .get("entry")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let base_sha = queued
        .get("base_sha")
        .and_then(Value::as_str)
        .map(str::to_string);
    let base_path = queued
        .get("base_path")
        .and_then(Value::as_str)
        .map(str::to_string);
    let required: Vec<String> = queued
        .get("required_gates")
        .and_then(Value::as_array)
        .map(|gates| {
            gates
                .iter()
                .filter_map(|g| g.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut catalogue = read_catalogue(cfg)?;
    let entry = find_entry(&catalogue, &entry_id)?.clone();
    if entry.sha256 != base_sha || entry.path != base_path {
        return Err(Failure::domain(
            "BSP-CAT-STALE-BASE",
            format!(
                "entry {entry_id} sits at pin {:?} but queue entry {queue_id} was based on {:?}; re-queue against the new base",
                entry.sha256, base_sha
            ),
        ));
    }
    let mut evidence_map: BTreeMap<String, String> = BTreeMap::new();
    for (gate, evidence) in evidence_obj {
        if !gate_known(gate) {
            return Err(Failure::params(format!(
                "unknown gate `{gate}` in gate_evidence; gates: {}, {ADAPT_GATE}",
                GATES.join(", ")
            )));
        }
        let text = evidence
            .as_str()
            .ok_or_else(|| Failure::params(format!("gate_evidence.{gate} must be a string")))?;
        check_text("gate_evidence", text)?;
        evidence_map.insert(gate.clone(), text.to_string());
    }
    let missing: Vec<&str> = required
        .iter()
        .map(String::as_str)
        .filter(|gate| {
            evidence_map
                .get(*gate)
                .map(|text| text.trim().is_empty())
                .unwrap_or(true)
        })
        .collect();
    if !missing.is_empty() {
        return Err(Failure::domain(
            "BSP-CAT-GATE-EVIDENCE",
            format!(
                "queue entry {queue_id} lacks gate evidence for: {}",
                missing.join(", ")
            ),
        ));
    }
    // The adapt gate: when required, its evidence must be a
    // sealed adapt-check run whose verdict is ADAPTED. A
    // NOT-YET verdict refuses naming the failing checks the
    // run named; evidence with no verdict line is not a run
    // and refuses the same way.
    if required.iter().any(|gate| gate == ADAPT_GATE) {
        let evidence = evidence_map
            .get(ADAPT_GATE)
            .map(String::as_str)
            .unwrap_or("");
        check_adapt_evidence(&queue_id, evidence)?;
    }
    if !commit_exists(&cfg.catalogue_root, &new_ref) {
        return Err(Failure::domain(
            "BSP-CAT-REF-INVALID",
            format!("new ref {new_ref} is not a commit in the catalogue tree"),
        ));
    }
    let path = entry
        .path
        .clone()
        .or_else(|| {
            queued
                .get("proposed_path")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .ok_or_else(|| {
            Failure::domain(
                "BSP-CAT-INVALID",
                format!(
                    "entry {entry_id} is pending and queue entry {queue_id} names no proposed_path"
                ),
            )
        })?;
    let new_sha = candidate_hash(cfg, &new_ref, &path, &entry_id)?;
    if entry.sha256.as_deref() == Some(new_sha.as_str()) {
        return Err(Failure::domain(
            "BSP-CAT-INPLACE",
            format!(
                "content at {new_ref} hashes to the current pin for {entry_id} — a supersession must move the pin"
            ),
        ));
    }
    // Move the pin in the document and re-serialise in the
    // canonical byte form the file already ships in, so the
    // commit touches only this entry's fields.
    {
        let entries = catalogue
            .doc
            .get_mut("entries")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| invalid("catalogue.json carries no `entries` list".to_string()))?;
        let target = entries
            .iter_mut()
            .find(|e| e.get("id").and_then(Value::as_str) == Some(entry_id.as_str()))
            .ok_or_else(|| invalid(format!("catalogue entry {entry_id} vanished mid-enrol")))?;
        let object = target
            .as_object_mut()
            .ok_or_else(|| invalid(format!("catalogue entry {entry_id} is not an object")))?;
        object.insert("sha256".to_string(), json!(new_sha));
        if entry.status == "pending" {
            object.insert("path".to_string(), json!(path));
            object.insert("status".to_string(), json!("enrolled"));
            object.insert("pending_source".to_string(), Value::Null);
        }
    }
    let rewritten = format!("{}\n", canonical_json(&catalogue.doc));
    let path_on_disk = catalogue_file(cfg);
    let temp_path = cfg
        .catalogue_root
        .join("catalogue")
        .join("catalogue.json.bespoke-tmp");
    fs::write(&temp_path, &rewritten).map_err(|e| io_failure("write catalogue.json", e))?;
    fs::rename(&temp_path, &path_on_disk).map_err(|e| io_failure("rename catalogue.json", e))?;
    let short = |sha: &str| sha[..sha.len().min(12)].to_string();
    let message = match &entry.sha256 {
        Some(old) => format!(
            "catalogue: supersede {entry_id} {}..{} ({queue_id})",
            short(old),
            short(&new_sha)
        ),
        None => format!(
            "catalogue: enrol {entry_id} ..{} ({queue_id})",
            short(&new_sha)
        ),
    };
    let committed = git(&cfg.catalogue_root, &["add", "catalogue/catalogue.json"])
        .and_then(|_| git(&cfg.catalogue_root, &["commit", "-m", &message]));
    if let Err(error) = committed {
        // Roll the working tree back: a failed landing must
        // leave the catalogue exactly as it was found.
        let _ = git(
            &cfg.catalogue_root,
            &["checkout", "--", "catalogue/catalogue.json"],
        );
        return Err(Failure::domain(
            "BSP-CAT-COMMIT-FAILED",
            format!("pin-move commit failed: {error}"),
        ));
    }
    let catalogue_commit = git(&cfg.catalogue_root, &["rev-parse", "HEAD"])
        .map_err(|e| Failure::domain("BSP-CAT-COMMIT-FAILED", format!("read HEAD: {e}")))?;
    let enrolments = load_enrolments(cfg)?;
    let enrolment = json!({
        "seq": enrolments.len() + 1,
        "queue_id": queue_id,
        "entry": entry_id,
        "kind": queued.get("kind").and_then(Value::as_str),
        "old_sha": entry.sha256,
        "new_sha": new_sha,
        "new_ref": new_ref,
        "catalogue_commit": catalogue_commit,
        "gates": evidence_map,
        "enrolled_at": crate::today(),
        "enrolled_by": "bespoke",
    });
    append_enrolment(cfg, &enrolment)?;
    queue[position]["status"] = json!("landed");
    queue[position]["landed_sha"] = json!(new_sha);
    queue[position]["landed_ref"] = json!(new_ref);
    queue[position]["catalogue_commit"] = json!(catalogue_commit);
    queue[position]["landed_at"] = json!(crate::today());
    save_queue(cfg, &queue)?;
    Ok(json!({"enrolled": enrolment, "writer_lock_note": lock_note}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_DOC: &str = r#"{
        "format": "boudoir-catalogue/1",
        "version": 1,
        "entries": [
            {
                "id": "T-01",
                "family": "demo",
                "format": "demo-template/1",
                "path": "templates/T-01.json",
                "sha256": "aaaa",
                "content_label": "nsfw",
                "status": "enrolled",
                "provenance": {
                    "source_workflow": "fixture",
                    "record": "fixture record",
                    "date": "2026-12-09"
                },
                "pending_source": null
            },
            {
                "id": "T-02",
                "family": "demo",
                "format": "demo-template/1",
                "path": null,
                "sha256": null,
                "content_label": "sfw",
                "status": "pending",
                "provenance": {
                    "source_workflow": "fixture",
                    "record": "fixture record",
                    "date": "2026-12-09"
                },
                "pending_source": "fixture source that will fulfil the slot"
            }
        ]
    }"#;

    #[test]
    fn parses_enrolled_and_pending_entries() {
        let doc: Value = serde_json::from_str(SAMPLE_DOC).expect("sample parses");
        let entries = parse_catalogue(&doc).expect("catalogue parses");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].sha256.as_deref(), Some("aaaa"));
        assert_eq!(entries[1].status, "pending");
        assert_eq!(entries[1].path, None);
    }

    #[test]
    fn rejects_out_of_shape_catalogues() {
        // Unknown entry field.
        let doc: Value = serde_json::from_str(&SAMPLE_DOC.replace(
            "\"family\": \"demo\",",
            "\"family\": \"demo\", \"bogus\": 1,",
        ))
        .expect("json parses");
        assert!(parse_catalogue(&doc).is_err());
        // A label outside the closed set.
        let doc: Value = serde_json::from_str(&SAMPLE_DOC.replace("\"nsfw\"", "\"unlabelled\""))
            .expect("json parses");
        assert!(parse_catalogue(&doc).is_err());
        // A pending entry already carrying a pin.
        let doc: Value =
            serde_json::from_str(&SAMPLE_DOC.replace("\"sha256\": null", "\"sha256\": \"bbbb\""))
                .expect("json parses");
        assert!(parse_catalogue(&doc).is_err());
        // The wrong format token.
        let doc: Value =
            serde_json::from_str(&SAMPLE_DOC.replace("boudoir-catalogue/1", "other/9"))
                .expect("json parses");
        assert!(parse_catalogue(&doc).is_err());
    }

    #[test]
    fn canonical_form_is_sorted_compact_and_stable() {
        let doc: Value =
            serde_json::from_str(r#"{"b": 1, "a": [true, null, "x"], "c": {"z": 0.044, "y": 2}}"#)
                .expect("json parses");
        assert_eq!(
            canonical_json(&doc),
            r#"{"a":[true,null,"x"],"b":1,"c":{"y":2,"z":0.044}}"#
        );
        // Canonicalising a canonical document is a fixed point.
        let again: Value = serde_json::from_str(&canonical_json(&doc)).expect("reparse");
        assert_eq!(canonical_json(&again), canonical_json(&doc));
    }

    #[test]
    fn freeze_hash_matches_the_verified_canonicaliser() {
        // Known answer, produced by the independent
        // canonicaliser that reproduces boudoir's frozen
        // catalogue pins (verified against entry A-01 of the
        // real catalogue, 2026-12-09).
        let bytes = br#"{"version": 1, "note": "one", "weight": 0.044, "id": "T-01", "format": "demo-template/1"}"#;
        assert_eq!(
            freeze_hash_of_bytes(bytes).expect("hash"),
            "b451f2ff62cf8867f17051496927111525de4072e77f08a7d830550b88ba8468"
        );
        assert!(freeze_hash_of_bytes(b"not json").is_err());
    }

    #[test]
    fn gate_mapping_is_closed_and_kind_bound() {
        for kind in CHANGE_KINDS {
            let gates = required_gates(kind).expect("known kind");
            assert!(!gates.is_empty());
            for gate in gates {
                assert!(
                    GATES.contains(gate) || *gate == ADAPT_GATE,
                    "{gate} is a gate or the adapt gate"
                );
            }
        }
        assert!(required_gates("in-place").is_none());
        // A payload change carries all six boudoir gates
        // plus the adapt gate; a source update carries the
        // adapt gate too; the mechanical kinds do not.
        assert_eq!(
            required_gates("payload-change").map(|g| g.len()),
            Some(GATES.len() + 1)
        );
        assert!(
            required_gates("payload-change")
                .expect("known kind")
                .contains(&ADAPT_GATE)
        );
        assert!(
            required_gates("source-update")
                .expect("known kind")
                .contains(&ADAPT_GATE)
        );
        assert!(
            !required_gates("pin-bump")
                .expect("known kind")
                .contains(&ADAPT_GATE)
        );
    }

    #[test]
    fn adapt_evidence_verdict_line_decides() {
        assert!(check_adapt_evidence("q1", "checks…\nVERDICT: ADAPTED\n").is_ok());
        let not_yet = check_adapt_evidence(
            "q1",
            "VERDICT: NOT-YET — failing: AC-08 ADAPT-NO-BLOCH-LABEL\n",
        )
        .expect_err("a NOT-YET run refuses");
        assert_eq!(not_yet.code, "BSP-CAT-ADAPT-FAILED");
        assert!(not_yet.message.contains("AC-08"), "{}", not_yet.message);
        let no_line = check_adapt_evidence("q1", "ran the checks, all good")
            .expect_err("evidence without a verdict line refuses");
        assert_eq!(no_line.code, "BSP-CAT-ADAPT-FAILED");
    }
}
