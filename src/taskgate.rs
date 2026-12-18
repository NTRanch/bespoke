//! V3 — the task/run gate (ASTRA 6.3 audit plan §V3).
//!
//! Two operations over the V1 registry envelope
//! (`artifact-registry/1` — the same store, the same
//! file; no parallel ledger):
//!
//! - `task_contract_check` validates a task contract
//!   (`task-contract/1`): the producer is declared,
//!   every declared input is registered at the digest
//!   the contract names, every declared output sits in
//!   a closed-world class whose required gates the
//!   contract's gate set covers, and resource bounds
//!   and review holds are declared. A passing contract
//!   is stored under its task id; a failing one is
//!   stored nowhere.
//! - `task_run_check` joins a finished run to its
//!   stored contract: inputs re-validated live, every
//!   output registered with the contract's class, root
//!   and producer, inside its resource bounds, with no
//!   unregistered emitted child beside it — an emitted
//!   child being a sibling that appeared after the
//!   contract was stored and is claimed by no card in
//!   either registry (the clause at its cured width,
//!   per the sibling-scan determination of record,
//!   RECORD-DET-SIBLING-SCAN) — and
//!   ADMITTED under the V1 receipt machinery (receipts
//!   re-validated against current bytes at every read
//!   — an unsealed or stale evidence record stops
//!   counting). The verdict is accepted | partial |
//!   blocked, with named reasons; "done" is a lifecycle
//!   word and is never derived here. Acceptance is
//!   derived, never stored.
//!
//! Two semantics are the twin-cure of record
//! (bespoke-twin-cure-20261217). First, the emitted-
//! child scan charges a run only with siblings that
//! appeared AFTER its contract was first stored: the
//! child directories standing beside each output root
//! at filing time are captured into the stored
//! contract as its parent baseline (preserved across
//! supersessions), because a shared parent — the
//! fleet's lane-records directory, a repo worktree —
//! holds other lanes' directories that this run does
//! not own. Second, an output may declare
//! `registry: "bespoke" | "gunsmith"` in the contract:
//! a dual-registry lane's outputs live one part in
//! each twin's store, and the run gate joins a
//! peer-assigned output from the peer store when the
//! caller supplies `peer_store_dir` — and blocks with
//! a named reason when it does not, rather than
//! reporting the output unregistered in a store it
//! never belonged to.
//!
//! The adversarial corpus is the audit's C2 census:
//! tracker entries marked done with no citation (ache
//! 8/8 uncited, broadside 19/19, slipway 2/2, tackle
//! 5/5, twilight 6/6) while `overclaims` read empty.
//! Under this gate that shape is blocked, by
//! construction: an output nobody registered, or a
//! card with no valid receipts behind it, cannot join
//! to a contract.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::ops::Failure;
use crate::registry::{
    admission, find_card, find_contract, load_store, manifest_of, required_gates, save_store,
};
use crate::seal::sha256_hex;

/// The contract format this module reads and stores.
pub const CONTRACT_SPEC: &str = "task-contract/1";

// ----------------------------------------------------------------
// Small readers

fn field_str<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

fn field_arr<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn check(name: &str, ok: bool, detail: String) -> Value {
    json!({
        "check": name,
        "status": if ok { "pass" } else { "fail" },
        "detail": detail,
    })
}

/// The digest that binds a contract declaration:
/// SHA-256 over a normalised reconstruction with a
/// fixed key set, so the digest depends on the
/// declaration alone — never on key order in the
/// submitted document, and never on the moment.
fn contract_digest(contract: &Value) -> String {
    let normalized = json!({
        "spec": contract.get("spec").cloned().unwrap_or(json!("")),
        "task_id": contract.get("task_id").cloned().unwrap_or(json!("")),
        "producer": contract.get("producer").cloned().unwrap_or(json!({})),
        "inputs": contract.get("inputs").cloned().unwrap_or(json!([])),
        "outputs": contract.get("outputs").cloned().unwrap_or(json!([])),
        "gate_ids": contract.get("gate_ids").cloned().unwrap_or(json!([])),
        "resource_bounds": contract.get("resource_bounds").cloned().unwrap_or(json!({})),
        "review_holds": contract.get("review_holds").cloned().unwrap_or(json!([])),
    });
    sha256_hex(
        serde_json::to_string(&normalized)
            .unwrap_or_default()
            .as_bytes(),
    )
}

/// Do the declared inputs resolve, right now, to
/// registered artefacts at the declared digests?
/// Returns one problem string per unresolvable input.
fn input_problems(store: &crate::registry::Store, contract: &Value) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    for input in field_arr(contract, "inputs") {
        let id = field_str(input, "id");
        if id.is_empty() {
            problems.push("a declared input carries no id".to_string());
            continue;
        }
        let declared = field_str(input, "digest");
        match find_card(store, id) {
            None => problems.push(format!("input {id} is not registered")),
            Some(card) => {
                let root = PathBuf::from(field_str(card, "root"));
                match manifest_of(&root) {
                    Ok(m) if !m.partial && m.digest == declared => {}
                    Ok(m) if m.partial => problems.push(format!(
                        "input {id} manifests only partially (bounds exceeded)"
                    )),
                    Ok(m) => problems.push(format!(
                        "input {id} resolves to digest {}, not the declared {declared}",
                        m.digest
                    )),
                    Err(e) => problems.push(format!("input {id} is unreadable: {}", e.message)),
                }
            }
        }
    }
    problems
}

/// The child directories standing beside each declared
/// output root at filing time, keyed by parent path.
/// The run gate charges a run only with siblings that
/// appeared after this baseline: what already stood in
/// a shared parent — another lane's record directory in
/// the fleet's lane-records home, the sibling crates of
/// a repo worktree — is not this run's emission and
/// must never block it. (Before the cure of record the
/// scan had no baseline and charged every unregistered
/// sibling, which blocked lane F's close on both of its
/// output parents at once.)
fn parent_baseline(contract: &Value) -> Value {
    let mut map = serde_json::Map::new();
    for output in field_arr(contract, "outputs") {
        let root = PathBuf::from(field_str(output, "root"));
        let Some(parent) = root.parent() else {
            continue;
        };
        let key = parent.display().to_string();
        if map.contains_key(&key) {
            continue;
        }
        let mut names: Vec<String> = Vec::new();
        if let Ok(rd) = fs::read_dir(parent) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path.file_name().map(|n| n.to_string_lossy()) == Some(".git".into()) {
                    continue;
                }
                if fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false) {
                    names.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        names.sort();
        map.insert(
            key,
            Value::Array(names.into_iter().map(Value::String).collect()),
        );
    }
    Value::Object(map)
}

// ----------------------------------------------------------------
// task_contract_check

/// Validate one task contract against the registry and,
/// on a pass, store it under its task id (superseding
/// any earlier contract for the same task — clearance
/// of review holds is exactly such a supersession).
/// Named checks, in the card-verify style: spec,
/// task-id, producer-declared, inputs-resolve,
/// outputs-declared, output-classes-known,
/// gate-coverage, resource-bounds, review-holds.
pub fn contract_check(store_dir: &Path, args: &Value) -> Result<Value, Failure> {
    let contract = args.get("contract").ok_or_else(|| {
        Failure::params("argument `contract` must be an object".to_string())
    })?;
    if !contract.is_object() {
        return Err(Failure::params(
            "argument `contract` must be an object".to_string(),
        ));
    }
    // Storing the contract on a pass rewrites the store
    // document; hold the write lock for the whole check so a
    // concurrent registration is not lost under the save.
    let _lock = crate::registry::StoreLock::acquire(store_dir)?;
    let store = load_store(store_dir)?;
    let task_id = field_str(contract, "task_id");
    let mut checks: Vec<Value> = Vec::new();

    let spec = field_str(contract, "spec");
    checks.push(check(
        "spec",
        spec == CONTRACT_SPEC,
        format!("contract spec '{spec}' vs {CONTRACT_SPEC}"),
    ));
    checks.push(check(
        "task-id",
        !task_id.is_empty() && task_id.contains(':'),
        if task_id.is_empty() {
            "the contract names no task id".to_string()
        } else {
            format!("task id '{task_id}' (lane-qualified ids contain ':')")
        },
    ));

    let producer = contract.get("producer").cloned().unwrap_or(json!({}));
    let p_identity = field_str(&producer, "identity");
    let p_revision = field_str(&producer, "revision");
    checks.push(check(
        "producer-declared",
        !p_identity.is_empty() && !p_revision.is_empty(),
        format!("producer identity '{p_identity}', revision '{p_revision}'"),
    ));

    let problems = input_problems(&store, contract);
    checks.push(check(
        "inputs-resolve",
        problems.is_empty(),
        if problems.is_empty() {
            "every declared input is registered at its declared digest".to_string()
        } else {
            problems.join("; ")
        },
    ));

    let outputs = field_arr(contract, "outputs");
    let mut shape_problems: Vec<String> = Vec::new();
    let mut seen_ids: HashSet<&str> = HashSet::new();
    if outputs.is_empty() {
        shape_problems.push("the contract declares no outputs".to_string());
    }
    for output in outputs {
        let id = field_str(output, "id");
        if id.is_empty() || !id.contains(':') {
            shape_problems.push(format!("an output id '{id}' is not lane-qualified"));
        } else if !seen_ids.insert(id) {
            shape_problems.push(format!("output id '{id}' is declared twice"));
        }
        if field_str(output, "class").is_empty() {
            shape_problems.push(format!("output '{id}' declares no class"));
        }
        if field_str(output, "root").is_empty() {
            shape_problems.push(format!("output '{id}' declares no root"));
        }
        if let Some(registry) = output.get("registry") {
            match registry.as_str() {
                Some(name) if crate::registry::known_registry(name) => {}
                _ => shape_problems.push(format!(
                    "output '{id}' names unknown registry '{}'",
                    registry.as_str().unwrap_or("<non-string>")
                )),
            }
        }
    }
    checks.push(check(
        "outputs-declared",
        shape_problems.is_empty(),
        if shape_problems.is_empty() {
            format!("{} output(s) declared with ids, classes and roots", outputs.len())
        } else {
            shape_problems.join("; ")
        },
    ));

    let mut unknown: Vec<String> = Vec::new();
    for output in outputs {
        let class = field_str(output, "class");
        if !class.is_empty() && required_gates(class).is_none() {
            unknown.push(format!("class '{class}' is not in the closed-world table"));
        }
    }
    checks.push(check(
        "output-classes-known",
        unknown.is_empty(),
        if unknown.is_empty() {
            "every output class is in the closed-world table".to_string()
        } else {
            unknown.join("; ")
        },
    ));

    let declared_gates: HashSet<&str> = field_arr(contract, "gate_ids")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut missing: Vec<String> = Vec::new();
    for output in outputs {
        let class = field_str(output, "class");
        if let Some(required) = required_gates(class) {
            for gate in required {
                if !declared_gates.contains(gate) {
                    missing.push(format!(
                        "class '{class}' requires gate {gate}, which the contract does not declare"
                    ));
                }
            }
        }
    }
    checks.push(check(
        "gate-coverage",
        missing.is_empty(),
        if missing.is_empty() {
            "the declared gate set covers every output class's required gates".to_string()
        } else {
            missing.join("; ")
        },
    ));

    let bounds = contract.get("resource_bounds").cloned().unwrap_or(json!({}));
    let max_files = bounds.get("max_output_files").and_then(Value::as_u64);
    let max_bytes = bounds.get("max_output_bytes").and_then(Value::as_u64);
    checks.push(check(
        "resource-bounds",
        matches!(max_files, Some(n) if n > 0) && matches!(max_bytes, Some(n) if n > 0),
        format!(
            "max_output_files {max_files:?}, max_output_bytes {max_bytes:?} (both must be declared and positive)"
        ),
    ));

    let holds = contract.get("review_holds");
    let holds_ok = match holds {
        None => true,
        Some(h) => h
            .as_array()
            .map(|a| a.iter().all(|x| x.as_str().map(|s| !s.is_empty()).unwrap_or(false)))
            .unwrap_or(false),
    };
    checks.push(check(
        "review-holds",
        holds_ok,
        "review_holds must be an array of named holds (possibly empty)".to_string(),
    ));

    let passed = checks
        .iter()
        .all(|c| c.get("status").and_then(Value::as_str) == Some("pass"));
    let digest = contract_digest(contract);
    let mut stored = false;
    if passed {
        let mut store = store;
        // The parent baseline rides the stored contract
        // (it is twin-computed state, not declaration:
        // contract_digest's fixed key set excludes it).
        // Captured at FIRST store for the task id and
        // preserved across supersessions — a hold-
        // clearance re-filing must not re-baseline a run
        // already in flight.
        let baseline = store
            .contracts
            .iter()
            .find(|c| c.get("task_id").and_then(Value::as_str) == Some(task_id))
            .and_then(|c| c.get("parent_baseline"))
            .cloned()
            .unwrap_or_else(|| parent_baseline(contract));
        let mut stored_contract = contract.clone();
        stored_contract["parent_baseline"] = baseline;
        store
            .contracts
            .retain(|c| c.get("task_id").and_then(Value::as_str) != Some(task_id));
        store.contracts.push(stored_contract);
        save_store(store_dir, &store)?;
        stored = true;
    }
    Ok(json!({
        "spec": CONTRACT_SPEC,
        "task_id": task_id,
        "verdict": if passed { "pass" } else { "fail" },
        "stored": stored,
        "contract_digest": digest,
        "checks": checks,
    }))
}

// ----------------------------------------------------------------
// task_run_check

/// Join the finished state of one task to its stored
/// contract. No stored contract is a named refusal —
/// the gate never invents one. Inputs are re-validated
/// live (a changed dependency invalidates the join);
/// each output must be registered with the contract's
/// class, root and producer, sit inside the resource
/// bounds, have no unregistered emitted child beside
/// it (a sibling that appeared after the contract was
/// stored and is claimed by no card in either
/// registry), and be ADMITTED under the V1 machinery — held
/// outputs hold the run at partial, everything short
/// of admitted otherwise blocks it. The contract's own
/// outstanding review holds hold the run at partial;
/// clearance is a superseding contract without them.
pub fn run_check(store_dir: &Path, args: &Value) -> Result<Value, Failure> {
    let task_id = args
        .get("task_id")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::params("argument `task_id` must be a string".to_string()))?;
    let store = load_store(store_dir)?;
    let contract = find_contract(&store, task_id).ok_or_else(|| {
        Failure::domain(
            "BSP-TASK-NO-CONTRACT",
            format!(
                "no stored contract for task {task_id}: a run is checked against its \
                 contract, and none was ever stored by task_contract_check"
            ),
        )
    })?;
    let contract = contract.clone();

    // A dual-registry run joins its peer-assigned
    // outputs from the peer twin's store, supplied by
    // the caller; without it those outputs block with
    // a named reason (see the per-output join below).
    let peer_store = match args.get("peer_store_dir").and_then(Value::as_str) {
        Some(dir) => Some(load_store(Path::new(dir))?),
        None => None,
    };

    let mut blocked: Vec<String> = Vec::new();
    let mut partial: Vec<String> = Vec::new();

    // Inputs first: a drifted dependency poisons the
    // whole join, and its reason leads.
    for problem in input_problems(&store, &contract) {
        blocked.push(problem);
    }

    let producer = contract.get("producer").cloned().unwrap_or(json!({}));
    let p_identity = field_str(&producer, "identity").to_string();
    let p_revision = field_str(&producer, "revision").to_string();
    let bounds = contract.get("resource_bounds").cloned().unwrap_or(json!({}));
    let max_files = bounds.get("max_output_files").and_then(Value::as_u64).unwrap_or(0);
    let max_bytes = bounds.get("max_output_bytes").and_then(Value::as_u64).unwrap_or(0);

    let mut registered_roots: Vec<PathBuf> = store
        .artefacts
        .iter()
        .filter_map(|c| c.get("root").and_then(Value::as_str).map(PathBuf::from))
        .collect();
    if let Some(peer) = &peer_store {
        // A sibling claimed by the peer twin's registry
        // is claimed, for the emitted-child scan below.
        registered_roots.extend(
            peer.artefacts
                .iter()
                .filter_map(|c| c.get("root").and_then(Value::as_str).map(PathBuf::from)),
        );
    }
    let declared_roots: Vec<PathBuf> = field_arr(&contract, "outputs")
        .iter()
        .map(|o| PathBuf::from(field_str(o, "root")))
        .collect();

    let mut output_views: Vec<Value> = Vec::new();
    let mut scanned_parents: HashSet<PathBuf> = HashSet::new();
    for output in field_arr(&contract, "outputs") {
        let id = field_str(output, "id");
        let class = field_str(output, "class");
        let root = field_str(output, "root");
        let mut reasons: Vec<String> = Vec::new();
        let mut out_blocked = false;
        let mut out_partial = false;

        // Per-output registry assignment: an output
        // assigned to the peer twin joins from the peer
        // store; an unassigned output, or one assigned
        // here, joins from this twin's store.
        let assigned = field_str(output, "registry");
        let joins_peer = !assigned.is_empty() && assigned != crate::registry::HOME_REGISTRY;
        let peer_missing = joins_peer && peer_store.is_none();
        if peer_missing {
            out_blocked = true;
            reasons.push(format!(
                "output {id} is assigned to the '{assigned}' registry, but no peer \
                 store was supplied to join it (pass peer_store_dir): this twin \
                 cannot see the run whole"
            ));
        }
        let join_store: &crate::registry::Store = if joins_peer {
            match &peer_store {
                Some(peer) => peer,
                None => &store,
            }
        } else {
            &store
        };

        match if peer_missing {
            None
        } else {
            find_card(join_store, id)
        } {
            None => {
                out_blocked = true;
                if !peer_missing {
                    reasons.push(format!(
                        "output {id} is not registered: the run claims it, the registry holds nothing behind the claim"
                    ));
                }
            }
            Some(card) => {
                let card_class = field_str(card, "class");
                if card_class != class {
                    out_blocked = true;
                    reasons.push(format!(
                        "output {id} is registered as class '{card_class}', not the declared '{class}'"
                    ));
                }
                let card_root = field_str(card, "root");
                if card_root != root {
                    out_blocked = true;
                    reasons.push(format!(
                        "output {id} is registered at root '{card_root}', not the declared '{root}'"
                    ));
                }
                let card_producer = card.get("producer").cloned().unwrap_or(json!({}));
                if field_str(&card_producer, "identity") != p_identity
                    || field_str(&card_producer, "revision") != p_revision
                {
                    out_blocked = true;
                    reasons.push(format!(
                        "output {id} carries the wrong producer: {}@{}, not the contract's {}@{}",
                        field_str(&card_producer, "identity"),
                        field_str(&card_producer, "revision"),
                        p_identity,
                        p_revision
                    ));
                }
                // Resource bounds against the live
                // manifest of the output root.
                let root_path = PathBuf::from(root);
                match manifest_of(&root_path) {
                    Ok(m) => {
                        let files = m.children.len() as u64;
                        let bytes: u64 = m
                            .children
                            .iter()
                            .filter_map(|c| c.get("bytes").and_then(Value::as_u64))
                            .sum();
                        if m.partial {
                            out_blocked = true;
                            reasons.push(format!(
                                "output {id} manifests only partially (registry bounds exceeded)"
                            ));
                        } else if files > max_files || bytes > max_bytes {
                            out_blocked = true;
                            reasons.push(format!(
                                "output {id} exceeds the contract's resource bounds: {files} files / {bytes} bytes against {max_files} / {max_bytes}"
                            ));
                        }
                    }
                    Err(e) => {
                        out_blocked = true;
                        reasons.push(format!("output {id} is unreadable: {}", e.message));
                    }
                }
                // Admission, derived live by the V1
                // machinery, in the store the output
                // was joined from.
                let (status, admission_reasons) = admission(join_store, card);
                match status.as_str() {
                    "admitted" => {}
                    "held" => {
                        out_partial = true;
                        reasons.extend(admission_reasons);
                    }
                    _ => {
                        out_blocked = true;
                        reasons.extend(admission_reasons);
                    }
                }
            }
        }

        // Unregistered emitted children: directories
        // beside the output root that are neither a
        // registered artefact root nor a declared
        // output root of this contract — and were not
        // already standing there when the contract was
        // first stored (the parent baseline). A legacy
        // stored contract carries no baseline; for it
        // the scan keeps its original, stricter shape.
        let root_path = PathBuf::from(root);
        if let Some(parent) = root_path.parent()
            && scanned_parents.insert(parent.to_path_buf())
        {
            let baseline: Option<Vec<String>> = contract
                .get("parent_baseline")
                .and_then(|b| b.get(parent.display().to_string()))
                .and_then(Value::as_array)
                .map(|names| {
                    names
                        .iter()
                        .filter_map(|n| n.as_str().map(str::to_string))
                        .collect()
                });
            let mut children: Vec<PathBuf> = Vec::new();
            if let Ok(rd) = fs::read_dir(parent) {
                children = rd.flatten().map(|e| e.path()).collect();
            }
            children.sort();
            for child in children {
                let Ok(meta) = fs::metadata(&child) else {
                    continue;
                };
                if !meta.is_dir() {
                    continue;
                }
                let child_name = child
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if child_name == ".git" {
                    continue;
                }
                if registered_roots.contains(&child) || declared_roots.contains(&child) {
                    continue;
                }
                if let Some(names) = &baseline
                    && names.contains(&child_name)
                {
                    continue;
                }
                out_blocked = true;
                reasons.push(format!(
                    "unregistered emitted child {} beside output {id}: appeared after the contract was stored and no card claims it",
                    child.display()
                ));
            }
        }

        let status = if out_blocked {
            "blocked"
        } else if out_partial {
            "partial"
        } else {
            "accepted"
        };
        for reason in &reasons {
            if out_blocked {
                blocked.push(reason.clone());
            } else if out_partial {
                partial.push(reason.clone());
            }
        }
        output_views.push(json!({
            "id": id,
            "class": class,
            "root": root,
            "status": status,
            "reasons": reasons,
        }));
    }

    let holds: Vec<&str> = field_arr(&contract, "review_holds")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if !holds.is_empty() {
        partial.push(format!(
            "contract review holds outstanding: {}",
            holds.join(", ")
        ));
    }

    let verdict = if !blocked.is_empty() {
        "blocked"
    } else if !partial.is_empty() {
        "partial"
    } else {
        "accepted"
    };
    Ok(json!({
        "spec": CONTRACT_SPEC,
        "task_id": task_id,
        "contract_digest": contract_digest(&contract),
        "verdict": verdict,
        "outputs": output_views,
        "blocked_reasons": blocked,
        "partial_reasons": partial,
    }))
}
