//! V1 — typed artefact registration and receipt admission
//! (ASTRA 6.3 audit, validation design §V1).
//!
//! The twins' registries gain one versioned artefact-card
//! envelope (`artifact-registry/1`) over the store this
//! module owns: `<data dir>/artifact-registry.json`, written
//! atomically (tmp + rename), holding the registered cards
//! and the gate receipts submitted for them. No second
//! ledger is invented: the catalogue queue/ledger machinery
//! keeps its own state, and this store is the admission
//! record for arbitrary task products.
//!
//! Admission is closed-world. A card names a class; the
//! class→required-gates table below is the whole rule. An
//! unknown class, or a card whose content label is not this
//! twin's lane label (an unlabelled card included), is
//! REGISTERED/QUARANTINED — stored, inspectable, never
//! validated and never admitted. A card in the *other*
//! lane's label is refused at registration outright: a
//! restricted artefact cannot enter the SFW registry by
//! being filed in the wrong twin, and an unlabelled one
//! cannot enter by omission.
//!
//! A gate is satisfied only by a receipt: a named gate, a
//! gate revision, a result, and the digests it was earned
//! against — the artefact's content-manifest digest and
//! the toolchain digest — plus the path of a record that
//! (a) verifies under record-seal/1 and (b) binds the
//! receipt by naming the artefact and carrying the same
//! manifest digest in its body. A record that lives
//! inside the artefact root binds instead by the
//! digest of the root excluding the record itself
//! (record_binds): the only digest it can state
//! truthfully, its own bytes remaining bound by its
//! seal. Receipts are re-validated
//! live at every status read: changed artefact bytes,
//! a changed toolchain, a tampered or re-sealed-over-old-
//! bytes record, or a zero-examined "pass" against a
//! nonempty target each make the receipt stop counting.
//! "Done" is a lifecycle word; ADMITTED here is a derived
//! state, recomputed from current bytes every time.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::ops::Failure;
use crate::seal::{SealStatus, sha256_hex, verify_seal};

/// The store format this module reads and writes.
pub const REGISTRY_SPEC: &str = "artifact-registry/1";

/// Bounds: a content manifest covers at most this many
/// files; one file is hashed at most this many bytes.
/// Exceeding either makes the manifest PARTIAL, and a
/// partial manifest never admits.
///
/// The file bound is a runaway guard, not a ration: it
/// exists to refuse a pathological tree (a whole disk, a
/// target/ directory with a million artefacts), never to
/// park a legitimate lane output at partial. The estate's
/// largest documented output at the cure of record
/// (bespoke-twin-cure-20261217) is lane A's 7,001-file
/// texture tree; the bound stands at 2^18 = 262,144
/// files, ~37x that population. The honest cost at the
/// bound: each child stores ~130 bytes of manifest JSON
/// in the registry document, so a card at the bound
/// carries ~34 MB of children — bounded, visible, and
/// paid only by a registration that actually happens.
pub const MAX_MANIFEST_FILES: usize = 262_144;
pub const MAX_FILE_BYTES: u64 = 32_000_000;

/// This twin's registry name, for the task gate's
/// per-output registry assignment (crate::taskgate).
/// (Gunsmith's mirror carries "gunsmith".)
pub const HOME_REGISTRY: &str = "bespoke";

/// The twin registries a task contract may assign an
/// output to: this twin, or the peer twin — whose store
/// the run gate joins when the caller supplies it.
pub fn known_registry(name: &str) -> bool {
    matches!(name, "bespoke" | "gunsmith")
}

/// This twin's lane label (bespoke is the NSFW twin;
/// gunsmith's mirror carries `"sfw"`).
const HOME_LABEL: &str = crate::adapt::LABEL_SCOPE;
/// The other lane's label: refused at registration.
/// (Bespoke's mirror carries `"sfw"` here.)
const OTHER_LABEL: &str = "sfw";

/// The closed-world class→required-gates table. Extending
/// it is an explicit act: a new class is added here, with
/// its gates, or it does not exist.
pub fn required_gates(class: &str) -> Option<&'static [&'static str]> {
    Some(match class {
        "skill" => &["adapt_verify", "skill_dependency_check"][..],
        "generated_index" => &["catalogue_reference_check", "artifact_card_verify"][..],
        "brief" => &["brief_check", "task_contract_check"][..],
        "task_run" => &["record_seal_check", "task_run_check"][..],
        "mcp_extension" => &["extension_conformance_check", "card_verify"][..],
        "mcp_server" => &["card_verify", "installed_surface_check"][..],
        "schema" => &["schema_contract_check"][..],
        "census" => &["census_coverage_check"][..],
        "fixture" => &["fixture_manifest_check"][..],
        "media" => &["motion_contract_check", "construction_provenance_check"][..],
        "build" => &["release_manifest_check"][..],
        "gate" => &["gate_contract_check", "artifact_receipt_check"][..],
        "disposable" => &["retention_class_check"][..],
        _ => return None,
    })
}

/// Every class the table knows, sorted.
pub fn known_classes() -> Vec<&'static str> {
    vec![
        "brief",
        "build",
        "census",
        "disposable",
        "fixture",
        "gate",
        "generated_index",
        "mcp_extension",
        "mcp_server",
        "media",
        "schema",
        "skill",
        "task_run",
    ]
}

// ----------------------------------------------------------------
// Store

#[derive(Debug, Default)]
pub(crate) struct Store {
    pub(crate) artefacts: Vec<Value>,
    pub(crate) receipts: Vec<Value>,
    /// V3 task contracts (`task-contract/1`), stored by
    /// `task_contract_check` only after validation; the
    /// run gate (crate::taskgate) joins finished outputs
    /// against them. Same store, same file — no second
    /// ledger.
    pub(crate) contracts: Vec<Value>,
}

fn store_path(store_dir: &Path) -> PathBuf {
    store_dir.join("artifact-registry.json")
}

fn io_failure(what: &str, e: std::io::Error) -> Failure {
    Failure::domain("BSP-REG-IO", format!("{what}: {e}"))
}

pub(crate) fn load_store(store_dir: &Path) -> Result<Store, Failure> {
    let path = store_path(store_dir);
    if !path.exists() {
        return Ok(Store::default());
    }
    let text = fs::read_to_string(&path).map_err(|e| io_failure("read registry store", e))?;
    let doc: Value = serde_json::from_str(&text).map_err(|e| {
        Failure::domain(
            "BSP-REG-STORE",
            format!("registry store {} is malformed: {e}", path.display()),
        )
    })?;
    if doc.get("spec").and_then(Value::as_str) != Some(REGISTRY_SPEC) {
        return Err(Failure::domain(
            "BSP-REG-STORE",
            format!(
                "registry store {} does not carry spec {REGISTRY_SPEC}",
                path.display()
            ),
        ));
    }
    let artefacts = doc
        .get("artefacts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let receipts = doc
        .get("receipts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let contracts = doc
        .get("contracts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(Store {
        artefacts,
        receipts,
        contracts,
    })
}

pub(crate) fn save_store(store_dir: &Path, store: &Store) -> Result<(), Failure> {
    fs::create_dir_all(store_dir).map_err(|e| io_failure("create registry store dir", e))?;
    let doc = json!({
        "spec": REGISTRY_SPEC,
        "artefacts": store.artefacts,
        "receipts": store.receipts,
        "contracts": store.contracts,
    });
    let text = serde_json::to_string_pretty(&doc)
        .map_err(|e| io_failure("serialise registry store", std::io::Error::other(e)))?;
    let path = store_path(store_dir);
    let tmp = store_dir.join("artifact-registry.json.tmp");
    fs::write(&tmp, format!("{text}\n")).map_err(|e| io_failure("write registry store", e))?;
    fs::rename(&tmp, &path).map_err(|e| io_failure("rename registry store", e))?;
    Ok(())
}


// ----------------------------------------------------------------
// Store write lock (G1, 2026-12-16)
//
// The store is one document mutated by load→modify→save. Lane
// close-outs (the G1 lifecycle) write it from many processes at
// once; without serialisation, two writers each load, register
// disjoint cards, and save — the second save silently drops the
// first writer's cards (the atomic rename prevents torn files,
// not lost updates), and both writers share one tmp path.
// Mutating operations hold this advisory lock for their whole
// load→modify→save cycle. Readers take no lock: the rename
// gives them one consistent generation. The wait is bounded
// (1200 tries × 25 ms = 30 s — sized from the planted
// 16-writer race, whose queue drain measures ~6 s; a refusal
// must mean a wedged or crashed holder, never a busy store);
// a writer that cannot acquire fails
// closed with BSP-REG-LOCK rather than waiting forever or
// writing unlocked. A lock file left by a crashed writer is
// therefore a named, visible refusal — an operator removes it;
// no writer ever steals it silently.

pub(crate) struct StoreLock {
    path: PathBuf,
}

impl StoreLock {
    pub(crate) fn acquire(store_dir: &Path) -> Result<StoreLock, Failure> {
        fs::create_dir_all(store_dir)
            .map_err(|e| io_failure("create registry store dir", e))?;
        let path = store_dir.join("artifact-registry.lock");
        for _ in 0..1200 {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    use std::io::Write;
                    let _ = writeln!(file, "{}", std::process::id());
                    return Ok(StoreLock { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(e) => return Err(io_failure("acquire registry store lock", e)),
            }
        }
        Err(Failure::domain(
            "BSP-REG-LOCK",
            format!(
                "registry store {} is locked by another writer after a 30 s bounded \
                 wait; refusing rather than writing unlocked (a stale lock from a \
                 crashed writer is removed by hand, never stolen)",
                store_dir.display()
            ),
        ))
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) fn find_card<'a>(store: &'a Store, id: &str) -> Option<&'a Value> {
    store
        .artefacts
        .iter()
        .find(|c| c.get("id").and_then(Value::as_str) == Some(id))
}

/// One stored task contract by task id (V3).
pub(crate) fn find_contract<'a>(store: &'a Store, task_id: &str) -> Option<&'a Value> {
    store
        .contracts
        .iter()
        .find(|c| c.get("task_id").and_then(Value::as_str) == Some(task_id))
}

// ----------------------------------------------------------------
// Content manifest

/// A content manifest over an artefact root: every file
/// under the root (`.git` excluded), sorted by relative
/// path, each with its SHA-256. The digest binds the exact
/// bytes registered; any later change drifts it.
pub struct Manifest {
    pub digest: String,
    pub children: Vec<Value>,
    pub partial: bool,
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>, partial: &mut bool) {
    // The bound already blew: stop walking, so a runaway
    // tree costs ~the bound, not its whole population.
    if *partial {
        return;
    }
    let mut entries: Vec<PathBuf> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            entries.push(entry.path());
        }
    }
    entries.sort();
    for path in entries {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        if name.as_deref() == Some(".git") {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            collect_files(&path, out, partial);
        } else if meta.is_file() {
            // The bound counts FILES, not entries: a
            // directory or a .git child never spends it.
            if out.len() >= MAX_MANIFEST_FILES {
                *partial = true;
                return;
            }
            out.push(path);
        }
    }
}

pub fn manifest_of(root: &Path) -> Result<Manifest, Failure> {
    manifest_inner(root, None)
}

/// The manifest of `root` with one file left out — the
/// binding digest for an evidence record that lives
/// inside the root it evidences (see record_binds).
/// A file outside the root excludes nothing.
pub fn manifest_of_excluding(root: &Path, exclude: &Path) -> Result<Manifest, Failure> {
    manifest_inner(root, Some(exclude))
}

fn manifest_inner(root: &Path, exclude: Option<&Path>) -> Result<Manifest, Failure> {
    // The excluded file, resolved to the manifest's own
    // relative form ('/'-joined), when it genuinely sits
    // inside the root. Canonical paths on both sides, so
    // a symlinked prefix cannot fake an inside.
    let exclude_rel: Option<String> = match exclude {
        None => None,
        Some(path) => match (fs::canonicalize(root), fs::canonicalize(path)) {
            (Ok(canon_root), Ok(canon_path)) => {
                canon_path.strip_prefix(&canon_root).ok().map(|rel| {
                    rel.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
            }
            _ => None,
        },
    };
    let mut files: Vec<PathBuf> = Vec::new();
    let mut partial = false;
    if root.is_file() {
        // The root is the excluded file itself: the
        // manifest of everything else is empty.
        if exclude_rel.as_deref() == Some("") {
            return Ok(Manifest {
                digest: sha256_hex(&[]),
                children: Vec::new(),
                partial: false,
            });
        }
        files.push(root.to_path_buf());
    } else if root.is_dir() {
        collect_files(root, &mut files, &mut partial);
    } else {
        return Err(Failure::domain(
            "BSP-REG-ROOT",
            format!("artefact root {} does not exist", root.display()),
        ));
    }
    files.sort();
    let base = if root.is_file() {
        root.parent().map(Path::to_path_buf)
    } else {
        Some(root.to_path_buf())
    };
    let mut children: Vec<Value> = Vec::new();
    let mut canonical = String::new();
    for file in &files {
        let meta = fs::metadata(file).map_err(|e| io_failure("stat manifest file", e))?;
        if meta.len() > MAX_FILE_BYTES {
            partial = true;
            continue;
        }
        let bytes = fs::read(file).map_err(|e| io_failure("read manifest file", e))?;
        let digest = sha256_hex(&bytes);
        let rel = base
            .as_ref()
            .and_then(|b| file.strip_prefix(b).ok())
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| file.display().to_string());
        if exclude_rel.as_deref() == Some(rel.as_str()) {
            continue;
        }
        canonical.push_str(&rel);
        canonical.push('\0');
        canonical.push_str(&digest);
        canonical.push('\n');
        children.push(json!({
            "path": rel,
            "sha256": digest,
            "bytes": meta.len(),
        }));
    }
    Ok(Manifest {
        digest: sha256_hex(canonical.as_bytes()),
        children,
        partial,
    })
}

// ----------------------------------------------------------------
// Admission evaluation

/// The toolchain digest a card currently resolves to: the
/// declared toolchain file's bytes when a path is declared
/// (a missing file resolves to a sentinel no honest receipt
/// can match), else the digest recorded at registration.
fn current_toolchain_digest(card: &Value) -> String {
    if let Some(path) = card.get("toolchain_path").and_then(Value::as_str) {
        return match fs::read(path) {
            Ok(bytes) => sha256_hex(&bytes),
            Err(_) => format!("missing:{path}"),
        };
    }
    card.get("toolchain_digest")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Does an evidence record's body bind artefact `id`
/// at the manifest digest a receipt attests? Two
/// forms. The plain form: the body names the artefact
/// and carries the digest itself. The self-excluded
/// form, for a record that lives INSIDE the artefact
/// root (a lane record evidencing its own task_run
/// output): the body carries the digest of the root
/// EXCLUDING the record file — the only digest such a
/// record can state truthfully, since any digest over
/// its own final bytes is falsified by the stating.
/// The record's own bytes stay bound by its
/// record-seal, which the caller verifies in the same
/// check; every other file in the root is bound by the
/// self-excluded digest exactly as by the plain one.
/// Before the cure of record (bespoke-twin-cure-
/// 20261217) only the plain form existed, and lanes
/// closed through a separate binding document outside
/// the root for exactly this reason.
fn record_binds(card: &Value, record_path: &str, body: &str, attested_manifest: &str) -> bool {
    let id = card.get("id").and_then(Value::as_str).unwrap_or("");
    if !body.contains(id) {
        return false;
    }
    if body.contains(attested_manifest) {
        return true;
    }
    let root = PathBuf::from(card.get("root").and_then(Value::as_str).unwrap_or(""));
    match manifest_of_excluding(&root, Path::new(record_path)) {
        Ok(m) => !m.partial && body.contains(m.digest.as_str()),
        Err(_) => false,
    }
}

/// One required gate's live evaluation.
struct GateEval {
    gate: String,
    state: &'static str, // valid | missing | failed | stale | invalid
    detail: String,
}

/// Evaluate one receipt against the artefact's CURRENT
/// bytes. Returns (state, detail).
fn receipt_state(
    receipt: &Value,
    card: &Value,
    current_manifest: &str,
    current_toolchain: &str,
) -> (&'static str, String) {
    if receipt.get("result").and_then(Value::as_str) != Some("pass") {
        return ("failed", "the latest receipt for this gate is a fail".to_string());
    }
    if receipt.get("manifest_digest").and_then(Value::as_str) != Some(current_manifest) {
        return (
            "stale",
            "the receipt was earned against different artefact bytes".to_string(),
        );
    }
    if receipt.get("toolchain_digest").and_then(Value::as_str) != Some(current_toolchain) {
        return (
            "stale",
            "the receipt was earned under a different toolchain".to_string(),
        );
    }
    // A census-class pass over zero examined items cannot
    // satisfy a nonempty target.
    if let Some(examined) = receipt.get("examined").and_then(Value::as_u64)
        && examined == 0
        && receipt.get("target_nonempty").and_then(Value::as_bool) == Some(true)
    {
        return (
            "invalid",
            "zero examined items cannot satisfy a nonempty target".to_string(),
        );
    }
    // The evidence record must still verify and still bind.
    let Some(record_path) = receipt.get("record_path").and_then(Value::as_str) else {
        return ("invalid", "the receipt names no evidence record".to_string());
    };
    let Ok(bytes) = fs::read(record_path) else {
        return (
            "invalid",
            format!("the evidence record {record_path} cannot be read"),
        );
    };
    let seal = verify_seal(&bytes);
    if seal.status != SealStatus::Present {
        return (
            "invalid",
            format!(
                "the evidence record's seal reads {} ({})",
                seal.status.as_str(),
                seal.findings.join("; ")
            ),
        );
    }
    let body = String::from_utf8_lossy(&bytes);
    if !record_binds(card, record_path, &body, current_manifest) {
        return (
            "invalid",
            "the evidence record no longer binds this artefact's current digest".to_string(),
        );
    }
    ("valid", "receipt verifies against current bytes".to_string())
}

/// The derived admission state of one card, recomputed
/// from current bytes: (status, gate evaluations, reasons).
/// Status is one of: quarantined | partial | drifted |
/// held | registered | admitted.
fn evaluate(store: &Store, card: &Value) -> (String, Vec<GateEval>, Vec<String>) {
    let mut reasons: Vec<String> = Vec::new();
    let class = card.get("class").and_then(Value::as_str).unwrap_or("");
    let gates = required_gates(class);
    if gates.is_none() {
        reasons.push(format!(
            "unknown class '{class}': registered/quarantined, never validated"
        ));
    }
    let label = card
        .get("content_label")
        .and_then(Value::as_str)
        .unwrap_or("unclassified");
    if label != HOME_LABEL {
        reasons.push(format!(
            "content label '{label}' is not this twin's lane label '{HOME_LABEL}': quarantined"
        ));
    }
    if gates.is_none() || label != HOME_LABEL {
        return ("quarantined".to_string(), Vec::new(), reasons);
    }
    let gates = gates.unwrap_or(&[]);
    let root = PathBuf::from(card.get("root").and_then(Value::as_str).unwrap_or(""));
    let manifest = match manifest_of(&root) {
        Ok(m) => m,
        Err(e) => {
            reasons.push(format!("root unreadable: {}", e.message));
            return ("drifted".to_string(), Vec::new(), reasons);
        }
    };
    if manifest.partial {
        reasons.push("content manifest is partial (bounds exceeded)".to_string());
        return ("partial".to_string(), Vec::new(), reasons);
    }
    if card.get("manifest_digest").and_then(Value::as_str) != Some(manifest.digest.as_str()) {
        reasons.push("artefact bytes have drifted from the registered manifest".to_string());
        return ("drifted".to_string(), Vec::new(), reasons);
    }
    // Dependencies must still resolve to the digests the
    // card declares.
    if let Some(deps) = card.get("dependencies").and_then(Value::as_array) {
        for dep in deps {
            let dep_id = dep.get("id").and_then(Value::as_str).unwrap_or("");
            let declared = dep.get("digest").and_then(Value::as_str).unwrap_or("");
            match find_card(store, dep_id) {
                None => reasons.push(format!("dependency '{dep_id}' is not registered")),
                Some(dep_card) => {
                    let dep_root =
                        PathBuf::from(dep_card.get("root").and_then(Value::as_str).unwrap_or(""));
                    match manifest_of(&dep_root) {
                        Ok(m) if m.digest == declared && !m.partial => {}
                        Ok(_) => reasons.push(format!(
                            "dependency '{dep_id}' no longer matches its declared digest"
                        )),
                        Err(_) => reasons.push(format!("dependency '{dep_id}' is unreadable")),
                    }
                }
            }
        }
    }
    if !reasons.is_empty() {
        return ("drifted".to_string(), Vec::new(), reasons);
    }
    let toolchain = current_toolchain_digest(card);
    let id = card.get("id").and_then(Value::as_str).unwrap_or("");
    let mut evals: Vec<GateEval> = Vec::new();
    let mut all_valid = true;
    for gate in gates {
        let latest = store
            .receipts
            .iter()
            .rfind(|r| {
                r.get("artefact_id").and_then(Value::as_str) == Some(id)
                    && r.get("gate").and_then(Value::as_str) == Some(gate)
            });
        let (state, detail) = match latest {
            None => ("missing", "no receipt submitted for this gate".to_string()),
            Some(r) => receipt_state(r, card, &manifest.digest, &toolchain),
        };
        if state != "valid" {
            all_valid = false;
            reasons.push(format!("gate {gate}: {state} — {detail}"));
        }
        evals.push(GateEval {
            gate: (*gate).to_string(),
            state,
            detail,
        });
    }
    let holds = card
        .get("review_holds")
        .and_then(Value::as_array)
        .map(|h| !h.is_empty())
        .unwrap_or(false);
    if holds {
        reasons.push("review holds are outstanding".to_string());
        return ("held".to_string(), evals, reasons);
    }
    if all_valid {
        ("admitted".to_string(), evals, reasons)
    } else {
        ("registered".to_string(), evals, reasons)
    }
}

/// The derived admission state of one card and the
/// reasons behind it — the V3 run gate's per-output join
/// (crate::taskgate). Recomputed from current bytes, like
/// every admission read in this module.
pub(crate) fn admission(store: &Store, card: &Value) -> (String, Vec<String>) {
    let (status, _, reasons) = evaluate(store, card);
    (status, reasons)
}

fn card_view(store: &Store, card: &Value) -> Value {
    let (status, _, reasons) = evaluate(store, card);
    let mut view = card.clone();
    view["admission"] = json!({
        "status": status,
        "reasons": reasons,
    });
    view
}

// ----------------------------------------------------------------
// Operations

fn arg_str(args: &Value, key: &str) -> Result<String, Failure> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| Failure::params(format!("argument `{key}` must be a string")))
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::to_string)
}

/// The producer a registration asserts, resolved from
/// the argument shapes callers actually use, in order:
/// the flat producer_identity / producer_revision pair;
/// a nested producer object {identity, revision} — the
/// shape a task contract itself carries; or a producer
/// string "identity@revision" (split at the LAST '@',
/// so an identity containing '@' keeps it — the same
/// rule the gunsmith twin's cure adopted, kept in
/// lockstep). Before the cure of record
/// (bespoke-twin-cure-20261217) only the flat pair was
/// read: a card filed in either other shape stored an
/// empty producer and a toolchain digest of
/// sha256("@"), and the run gate then failed the join
/// as "wrong producer" against the very contract whose
/// producer the caller had passed in the other shape.
fn producer_of(args: &Value) -> (String, String) {
    let flat_identity = opt_str(args, "producer_identity");
    let flat_revision = opt_str(args, "producer_revision");
    if flat_identity.is_some() || flat_revision.is_some() {
        return (
            flat_identity.unwrap_or_default(),
            flat_revision.unwrap_or_default(),
        );
    }
    match args.get("producer") {
        Some(Value::Object(obj)) => (
            obj.get("identity")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            obj.get("revision")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        ),
        Some(Value::String(s)) => match s.rsplit_once('@') {
            Some((identity, revision)) => (identity.to_string(), revision.to_string()),
            None => (s.clone(), String::new()),
        },
        _ => (String::new(), String::new()),
    }
}

/// artifact_register — register one artefact card (or
/// re-register an id, which supersedes its card; receipts
/// earned against the old bytes go stale on their own).
pub fn register(store_dir: &Path, args: &Value) -> Result<Value, Failure> {
    let _lock = StoreLock::acquire(store_dir)?;
    let id = arg_str(args, "id")?;
    if !id.contains(':') || id.trim().is_empty() {
        return Err(Failure::params(
            "argument `id` must be a stable lane-qualified id (containing ':')".to_string(),
        ));
    }
    let class = arg_str(args, "class")?;
    let root = arg_str(args, "root")?;
    let label = opt_str(args, "content_label").unwrap_or_else(|| "unclassified".to_string());
    if label == OTHER_LABEL {
        return Err(Failure::domain(
            "BSP-REG-LANE",
            format!(
                "content label '{label}' belongs to the other twin's registry; \
                 this twin carries '{HOME_LABEL}' cards and quarantines unlabelled ones"
            ),
        ));
    }
    if label != HOME_LABEL && label != "unclassified" {
        return Err(Failure::params(format!(
            "argument `content_label` must be '{HOME_LABEL}' or omitted (unclassified)"
        )));
    }
    let root_path = PathBuf::from(&root);
    let manifest = manifest_of(&root_path)?;
    let (producer_identity, producer_revision) = producer_of(args);
    let toolchain_digest = match opt_str(args, "toolchain_path") {
        Some(path) => match fs::read(&path) {
            Ok(bytes) => sha256_hex(&bytes),
            Err(e) => {
                return Err(Failure::domain(
                    "BSP-REG-TOOLCHAIN",
                    format!("toolchain descriptor {path} cannot be read: {e}"),
                ));
            }
        },
        None => sha256_hex(format!("{producer_identity}@{producer_revision}").as_bytes()),
    };
    let gates: Vec<Value> = required_gates(&class)
        .map(|g| g.iter().map(|g| json!(g)).collect())
        .unwrap_or_default();
    let card = json!({
        "spec": "artifact-card/1",
        "id": id,
        "class": class,
        "version": opt_str(args, "version").unwrap_or_else(|| "0.1.0".to_string()),
        "content_label": label,
        "origin": opt_str(args, "origin").unwrap_or_default(),
        "owner": opt_str(args, "owner").unwrap_or_default(),
        "producer": {
            "identity": producer_identity,
            "revision": producer_revision,
        },
        "root": root,
        "manifest_digest": manifest.digest,
        "manifest_partial": manifest.partial,
        "children": manifest.children,
        "toolchain_path": opt_str(args, "toolchain_path"),
        "toolchain_digest": toolchain_digest,
        "dependencies": args.get("dependencies").cloned().unwrap_or_else(|| json!([])),
        "stage": opt_str(args, "stage").unwrap_or_else(|| "registered".to_string()),
        "required_gates": gates,
        "review_holds": args.get("review_holds").cloned().unwrap_or_else(|| json!([])),
        "supersedes": args.get("supersedes").cloned().unwrap_or_else(|| json!([])),
        "registered_at": crate::now_utc(),
    });
    let mut store = load_store(store_dir)?;
    store
        .artefacts
        .retain(|c| c.get("id").and_then(Value::as_str) != Some(id.as_str()));
    store.artefacts.push(card.clone());
    save_store(store_dir, &store)?;
    let mut view = card_view(&store, &card);
    // The authoring surface for the self-excluded
    // binding (record_binds): a caller naming the
    // record that will evidence this artefact
    // (`binding_record`, a path inside the root) learns
    // the digest that record must carry — the digest
    // of the root excluding the record itself, stable
    // under any later edit of the record. Null when
    // the named path is not inside the root (no
    // exclusion engaged; the record binds plainly).
    if let Some(binding_record) = opt_str(args, "binding_record") {
        let engaged = match (
            fs::canonicalize(&root_path),
            fs::canonicalize(&binding_record),
        ) {
            (Ok(r), Ok(p)) => p.strip_prefix(&r).is_ok(),
            _ => false,
        };
        if engaged {
            let excluded = manifest_of_excluding(&root_path, Path::new(&binding_record))?;
            view["binding_manifest_digest"] = json!(excluded.digest);
            view["binding_manifest_partial"] = json!(excluded.partial);
        } else {
            view["binding_manifest_digest"] = Value::Null;
        }
    }
    Ok(view)
}

/// artifact_card_verify — recompute one card against the
/// artefact's current bytes: manifest, dependencies,
/// class and label, each as a named check.
pub fn card_verify(store_dir: &Path, args: &Value) -> Result<Value, Failure> {
    let id = arg_str(args, "id")?;
    let store = load_store(store_dir)?;
    let card = find_card(&store, &id).ok_or_else(|| {
        Failure::domain(
            "BSP-REG-NO-SUCH",
            format!("no artefact registered under id {id}"),
        )
    })?;
    let (status, _, reasons) = evaluate(&store, card);
    let class = card.get("class").and_then(Value::as_str).unwrap_or("");
    let label = card
        .get("content_label")
        .and_then(Value::as_str)
        .unwrap_or("unclassified");
    let root = PathBuf::from(card.get("root").and_then(Value::as_str).unwrap_or(""));
    let manifest_now = manifest_of(&root).ok();
    let checks = json!([
        {
            "check": "class-known",
            "status": if required_gates(class).is_some() { "pass" } else { "fail" },
            "detail": if required_gates(class).is_some() {
                format!("class '{class}' is in the closed-world table")
            } else {
                format!("class '{class}' is not in the closed-world table")
            },
        },
        {
            "check": "lane-label",
            "status": if label == HOME_LABEL { "pass" } else { "fail" },
            "detail": format!("content label '{label}' vs this twin's '{HOME_LABEL}'"),
        },
        {
            "check": "manifest-current",
            "status": match &manifest_now {
                Some(m) if !m.partial
                    && Some(m.digest.as_str()) == card.get("manifest_digest").and_then(Value::as_str) => "pass",
                _ => "fail",
            },
            "detail": match &manifest_now {
                Some(m) => format!(
                    "current manifest {} ({} files{})",
                    m.digest,
                    m.children.len(),
                    if m.partial { ", partial" } else { "" }
                ),
                None => "root cannot be manifested".to_string(),
            },
        },
        {
            "check": "toolchain-resolvable",
            "status": if current_toolchain_digest(card).starts_with("missing:") { "fail" } else { "pass" },
            "detail": format!("current toolchain digest {}", current_toolchain_digest(card)),
        },
    ]);
    Ok(json!({
        "id": id,
        "spec": REGISTRY_SPEC,
        "checks": checks,
        "admission": { "status": status, "reasons": reasons },
    }))
}

/// The receipt envelope, stated once and carried by
/// every surface that must teach it (the submit errors
/// below, the CLI usage, the ops doc). Before the
/// discoverability cure of record
/// (bespoke-twin-cure-20261217, sub-defect 5) the
/// envelope existed nowhere: the usage named only
/// `--receipt FILE`, the errors named one missing field
/// at a time, and two fields a receipt needs to COUNT
/// (result, toolchain_digest) were never validated or
/// mentioned at submit — a receipt missing either was
/// accepted, stored, and then read as a fail or as
/// stale, which lanes discovered one burned round at a
/// time (lane C: three BSP-PARAMS rounds and a
/// toolchain-stale round).
pub fn receipt_envelope_help() -> &'static str {
    "a receipt is ONE JSON object — as a CLI --receipt file it is the whole file; \
     on the ops surface it is the value of the \"submit\" key (do not wrap it in a \
     further \"submit\" key). Fields the registry reads:\n\
     \"gate\": string, required — one of the artefact class's required gates \
     (artifact-gates with no receipt lists them for a card)\n\
     \"result\": string, required — \"pass\" for the gate to count; any other value \
     records a fail\n\
     \"manifest_digest\": string, required — the artefact's manifest digest from \
     the register response (for a record inside the artefact root, the digest it \
     must carry is the response's \"binding_manifest_digest\")\n\
     \"toolchain_digest\": string, required — the card's toolchain digest from the \
     register response; a receipt earned under another toolchain does not count \
     for this card\n\
     \"record_path\": string, required — a record-seal/1 record naming the artefact \
     id and carrying the manifest digest (or, for a record inside the root, the \
     binding digest)\n\
     \"examined\" (integer) and \"target_nonempty\" (boolean): census-class gates only\n\
     Any other fields are stored with the receipt and not read.\n\
     Minimal well-formed receipt: {\"gate\": \"release_manifest_check\", \
     \"result\": \"pass\", \"manifest_digest\": \"<64 hex>\", \
     \"toolchain_digest\": \"<64 hex>\", \"record_path\": \"/path/to/RECORD.md\"}"
}

/// artifact_gate_status — the required gates of one card
/// and their live receipt states. With `submit`, a receipt
/// is first validated (gate known for the class; evidence
/// record sealed and binding) and recorded, then the
/// status is read. Submit-shape failures carry
/// receipt_envelope_help: the error is the documentation.
pub fn gate_status(store_dir: &Path, args: &Value) -> Result<Value, Failure> {
    let id = arg_str(args, "id")?;
    // A submission mutates the store; a bare status read does not.
    let _lock = if args.get("submit").is_some() {
        Some(StoreLock::acquire(store_dir)?)
    } else {
        None
    };
    let mut store = load_store(store_dir)?;
    let card = find_card(&store, &id)
        .cloned()
        .ok_or_else(|| {
            Failure::domain(
                "BSP-REG-NO-SUCH",
                format!("no artefact registered under id {id}"),
            )
        })?;
    if let Some(submit) = args.get("submit") {
        let help = receipt_envelope_help();
        if !submit.is_object() {
            return Err(Failure::params(format!(
                "`submit` must be a receipt object\n{help}"
            )));
        }
        if submit.get("submit").is_some() && submit.get("gate").is_none() {
            return Err(Failure::params(format!(
                "the receipt is wrapped in a further \"submit\" key: the registry \
                 reads the receipt object itself, not an envelope around it\n{help}"
            )));
        }
        let gate = submit
            .get("gate")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::params(format!("`submit.gate` must be a string\n{help}")))?;
        let class = card.get("class").and_then(Value::as_str).unwrap_or("");
        let known = required_gates(class)
            .map(|g| g.contains(&gate))
            .unwrap_or(false);
        if !known {
            let gates = required_gates(class)
                .map(|g| g.join(", "))
                .unwrap_or_else(|| "<none: unknown class>".to_string());
            return Err(Failure::domain(
                "BSP-REG-GATE",
                format!(
                    "gate '{gate}' is not a required gate of class '{class}'; \
                     the required gates are: {gates}"
                ),
            ));
        }
        let manifest_digest = submit
            .get("manifest_digest")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                Failure::params(format!("`submit.manifest_digest` must be a string\n{help}"))
            })?;
        let record_path = submit
            .get("record_path")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                Failure::params(format!("`submit.record_path` must be a string\n{help}"))
            })?;
        // Two fields are not read until evaluation, where
        // their absence can only read as a fail (result)
        // or as stale (toolchain_digest). Refusing them
        // here loses nothing — such a receipt could
        // never count — and turns two silent traps into
        // one teaching error each.
        if submit.get("result").and_then(Value::as_str).is_none() {
            return Err(Failure::params(format!(
                "`submit.result` must be a string (\"pass\" for the gate to count; \
                 any other value records a fail): without it the receipt can only \
                 read as a fail\n{help}"
            )));
        }
        let card_toolchain = card
            .get("toolchain_digest")
            .and_then(Value::as_str)
            .unwrap_or("");
        match submit.get("toolchain_digest").and_then(Value::as_str) {
            None => {
                return Err(Failure::params(format!(
                    "`submit.toolchain_digest` must be a string — this card's \
                     toolchain digest, from the register response: {card_toolchain}; \
                     without it the receipt can only read as stale\n{help}"
                )));
            }
            Some(given) if given != card_toolchain => {
                return Err(Failure::params(format!(
                    "`submit.toolchain_digest` names toolchain {given}, but this \
                     card's toolchain digest is {card_toolchain} (from the register \
                     response): a receipt earned under another toolchain does not \
                     count for this card\n{help}"
                )));
            }
            _ => {}
        }
        let bytes = fs::read(record_path).map_err(|e| {
            Failure::domain(
                "BSP-REG-RECEIPT",
                format!("evidence record {record_path} cannot be read: {e}"),
            )
        })?;
        let seal = verify_seal(&bytes);
        if seal.status != SealStatus::Present {
            return Err(Failure::domain(
                "BSP-REG-RECEIPT",
                format!(
                    "evidence record {record_path} does not verify under record-seal/1 ({}: {})",
                    seal.status.as_str(),
                    seal.findings.join("; ")
                ),
            ));
        }
        let body = String::from_utf8_lossy(&bytes);
        if !record_binds(&card, record_path, &body, manifest_digest) {
            return Err(Failure::domain(
                "BSP-REG-RECEIPT",
                format!(
                    "evidence record {record_path} does not bind artefact {id} at manifest \
                     {manifest_digest} (the record must name the artefact and carry the \
                     manifest digest the receipt attests — or, for a record inside the \
                     artefact root, the digest of the root excluding the record itself; \
                     both digests are stated in the register response, as \
                     manifest_digest and binding_manifest_digest)"
                ),
            ));
        }
        let mut receipt = submit.clone();
        receipt["artefact_id"] = json!(id);
        receipt["submitted_at"] = json!(crate::now_utc());
        store.receipts.push(receipt);
        save_store(store_dir, &store)?;
    }
    let (status, evals, reasons) = evaluate(&store, &card);
    let gates: Vec<Value> = evals
        .iter()
        .map(|e| json!({ "gate": e.gate, "state": e.state, "detail": e.detail }))
        .collect();
    Ok(json!({
        "id": id,
        "spec": REGISTRY_SPEC,
        "status": status,
        "gates": gates,
        "reasons": reasons,
    }))
}

/// artifact_reconcile — discovery against the registry:
/// scan roots for child directories no card claims
/// (unregistered output blocks acceptance), and name
/// registered roots that have gone missing.
pub fn reconcile(store_dir: &Path, args: &Value) -> Result<Value, Failure> {
    let store = load_store(store_dir)?;
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(list) = args.get("roots").and_then(Value::as_array) {
        for r in list {
            if let Some(s) = r.as_str() {
                roots.push(PathBuf::from(s));
            }
        }
    }
    if roots.is_empty() {
        let mut parents: Vec<PathBuf> = Vec::new();
        for card in &store.artefacts {
            if let Some(root) = card.get("root").and_then(Value::as_str)
                && let Some(parent) = PathBuf::from(root).parent()
                && !parents.contains(&parent.to_path_buf())
            {
                parents.push(parent.to_path_buf());
            }
        }
        roots = parents;
    }
    let registered: Vec<PathBuf> = store
        .artefacts
        .iter()
        .filter_map(|c| c.get("root").and_then(Value::as_str).map(PathBuf::from))
        .collect();
    let mut unregistered: Vec<String> = Vec::new();
    for root in &roots {
        let Ok(rd) = fs::read_dir(root) else {
            continue;
        };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort();
        for child in children {
            let Ok(meta) = fs::metadata(&child) else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            if child.file_name().map(|n| n.to_string_lossy()) == Some(".git".into()) {
                continue;
            }
            if !registered.iter().any(|r| r == &child) {
                unregistered.push(child.display().to_string());
            }
        }
    }
    let mut missing: Vec<String> = Vec::new();
    let mut statuses: Vec<Value> = Vec::new();
    for card in &store.artefacts {
        let root = card.get("root").and_then(Value::as_str).unwrap_or("");
        if !Path::new(root).exists() {
            missing.push(root.to_string());
        }
        let (status, _, _) = evaluate(&store, card);
        statuses.push(json!({
            "id": card.get("id").and_then(Value::as_str).unwrap_or(""),
            "status": status,
        }));
    }
    let blocked = !unregistered.is_empty() || !missing.is_empty();
    Ok(json!({
        "spec": REGISTRY_SPEC,
        "scanned_roots": roots.iter().map(|r| r.display().to_string()).collect::<Vec<_>>(),
        "unregistered_children": unregistered,
        "missing_roots": missing,
        "artefacts": statuses,
        "blocked": blocked,
    }))
}

/// The class→gates table as data, for status surfaces.
pub fn class_table() -> Value {
    let mut table = serde_json::Map::new();
    for class in known_classes() {
        let gates: Vec<Value> = required_gates(class)
            .unwrap_or(&[])
            .iter()
            .map(|g| json!(g))
            .collect();
        table.insert(class.to_string(), Value::Array(gates));
    }
    Value::Object(table)
}
