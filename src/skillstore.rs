//! The skill-record store: bespoke's registry of record
//! (twin-registry DESIGN §2), plus the workflow verbs' library
//! machinery (§§3–6, §8): ingest, reconcile, eval, benchmark,
//! validate, sign, export, lifecycle transitions, surface-access
//! bundles, and the plugin artefact class.
//!
//! Bloch lane law (§1) is enforced here in code: this twin's
//! store admits only its own label class (`nsfw`, `nsfw-pure`);
//! any other label is refused at ingest with a named error, and
//! the surface-access bundle generator refuses an Azoth bundle
//! outright (that surface's entitlement is SFW-only, §7).
//!
//! The benchmark bar (DESIGN §4) is enforced in code, not by
//! convention: a `measured` marking below full sufficiency
//! (≥10 cases, ≥1 negative, ≥10 paired cases, Wilson half-width
//! ≤0.20 computed here from the run's per-arm counts) is refused
//! with a named error.
//!
//! Bounds: a store file is read only under `STORE_BYTES_MAX`;
//! a source root census is capped at `ROOT_SKILLS_MAX` skills;
//! per-record runs are capped at `RUNS_MAX`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::evals;
use crate::seal::sha256_hex;
use crate::skillcard;
use crate::skills::{self, SkillFacts};

/// This twin's registry index spec name (DESIGN §5.4).
pub const INDEX_SPEC: &str = "ntranch-skill-index/2";
/// The store file's spec name.
pub const STORE_SPEC: &str = "bespoke-skill-record-store/1";
/// Labels this twin's store admits (Bloch lane law, DESIGN §1).
pub const ADMITTED_LABELS: [&str; 2] = ["nsfw", "nsfw-pure"];
/// The SkillSpector posture string: a constant of the format
/// (DESIGN §2), never a per-record choice.
pub const SKILLSPECTOR_POSTURE: &str = "evidence-for-human-ruling";
/// Hard bound on the store file's size, in bytes (64 MiB).
pub const STORE_BYTES_MAX: u64 = 64 * 1024 * 1024;
/// Hard bound on skills censused from one source root.
pub const ROOT_SKILLS_MAX: usize = 4096;
/// Hard bound on benchmark runs retained per record.
pub const RUNS_MAX: usize = 64;
/// Full-sufficiency bar (DESIGN §4): minimum cases.
pub const SUFFICIENCY_CASES_MIN: u64 = 10;
/// Full-sufficiency bar: minimum paired cases.
pub const SUFFICIENCY_PAIRED_MIN: u64 = 10;
/// Full-sufficiency bar: maximum Wilson half-width.
pub const SUFFICIENCY_WILSON_MAX: f64 = 0.20;
/// Surfaces entitled to this twin's registry (DESIGN §7).
/// Azoth is deliberately absent: its entitlement is SFW-only.
pub const ENTITLED_SURFACES: [&str; 6] = [
    "claude-code",
    "codex",
    "opencode",
    "openshell",
    "phlow",
    "local-models",
];
/// Plugin targets (DESIGN §8).
pub const PLUGIN_TARGETS: [&str; 4] = ["claude-code", "codex", "opencode", "phlow"];

// ---------------------------------------------------------------- store

/// An empty store document.
pub fn empty_store() -> Value {
    json!({"spec": STORE_SPEC, "records": {}})
}

/// Load the store from `path`; a missing file is an empty store.
pub fn load_store(path: &Path) -> Result<Value, String> {
    if !path.is_file() {
        return Ok(empty_store());
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("store stat: {e}"))?;
    if meta.len() > STORE_BYTES_MAX {
        return Err(format!(
            "store-refused: {} bytes exceeds the {}-byte store bound",
            meta.len(),
            STORE_BYTES_MAX
        ));
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("store read: {e}"))?;
    let value: Value = serde_json::from_str(&text).map_err(|e| format!("store parse: {e}"))?;
    if value["spec"] != json!(STORE_SPEC) {
        return Err(format!(
            "store-refused: spec {:?} is not {STORE_SPEC}",
            value["spec"]
        ));
    }
    Ok(value)
}

/// Persist the store (write-then-rename, so a crash never leaves
/// a torn store of record).
pub fn save_store(path: &Path, store: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("store mkdir: {e}"))?;
    }
    let text = serde_json::to_string_pretty(store).map_err(|e| format!("store encode: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("store write: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("store rename: {e}"))?;
    Ok(())
}

fn record_mut<'a>(store: &'a mut Value, name: &str) -> Result<&'a mut Value, String> {
    store["records"]
        .as_object_mut()
        .and_then(|records| records.get_mut(name))
        .ok_or_else(|| format!("no-such-record: {name}"))
}

fn record_ref<'a>(store: &'a Value, name: &str) -> Result<&'a Value, String> {
    store["records"]
        .get(name)
        .ok_or_else(|| format!("no-such-record: {name}"))
}

/// The content label a skill tree declares, read from its
/// SKILL.md frontmatter `metadata.content_label` (falling back
/// to a top-level `content_label`). `None` when undeclared.
pub fn tree_label(skill_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(skill_dir.join("SKILL.md")).ok()?;
    let (fm, _body) = skills::split_frontmatter(&text)?;
    if let Some(label) = skills::frontmatter_scalar(&fm, "content_label") {
        return Some(label);
    }
    // metadata: block form — scan the frontmatter lines for an
    // indented content_label under a metadata: key.
    let mut in_metadata = false;
    for line in fm.lines() {
        if line.starts_with("metadata:") {
            in_metadata = true;
            continue;
        }
        if in_metadata {
            if !line.starts_with(char::is_whitespace) && !line.trim().is_empty() {
                in_metadata = false;
            } else if let Some(rest) = line.trim().strip_prefix("content_label:") {
                let value = rest.trim().trim_matches('"').trim_matches('\'');
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

/// SHA-256 of a tree's SKILL.md; empty-string digest when absent.
pub fn skill_md_digest(skill_dir: &Path) -> String {
    let bytes = std::fs::read(skill_dir.join("SKILL.md")).unwrap_or_default();
    sha256_hex(&bytes)
}

fn blank_record(name: &str, label: &str, class: &str, today: &str) -> Value {
    json!({
        "name": name,
        "content_label": label,
        "class": class,
        "sources": {},
        "provenance": {"origin": "", "first_recorded": today, "last_reconciled": today},
        "card": null,
        "eval": {"dataset": "absent", "cases": 0, "negatives": 0,
                 "estate_minimum_met": false, "sufficiency_structure_met": false,
                 "last_checked": today},
        "benchmark": {"state": "none", "runs": []},
        "validation": {"format": "not-run", "card": "not-run", "audit": "unaudited",
                       "skillspector": {"state": "not-run", "score": null,
                                        "findings_by_severity": {},
                                        "report_ref": null,
                                        "posture": SKILLSPECTOR_POSTURE}},
        "signature": {"oms": "absent", "method": null, "signer": null,
                      "anchor": null, "signed_snapshot": null, "verified_date": null},
        "lifecycle": {"state": "recorded",
                      "log": [{"from": null, "to": "recorded", "date": today,
                               "actor": "skill-ingest", "reason": "first recorded"}]},
    })
}

fn push_log(
    record: &mut Value,
    from: Option<&str>,
    to: &str,
    today: &str,
    actor: &str,
    reason: &str,
) {
    let entry = json!({"from": from, "to": to, "date": today, "actor": actor, "reason": reason});
    if let Some(log) = record["lifecycle"]["log"].as_array_mut() {
        log.push(entry);
    }
}

// ---------------------------------------------------------------- ingest

/// Ingest one skill tree into the store (DESIGN §3). Refuses a
/// tree whose declared label is outside this twin's label class
/// — the refusal is named and is a unit-tested sentinel.
pub fn ingest_skill(
    store: &mut Value,
    skill_dir: &Path,
    source: &str,
    provenance_origin: &str,
    today: &str,
) -> Result<Value, String> {
    let name = skill_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if name.is_empty() || !skill_dir.join("SKILL.md").is_file() {
        return Err(format!(
            "ingest-refused: {} is not a skill tree",
            skill_dir.display()
        ));
    }
    let label = tree_label(skill_dir).unwrap_or_default();
    if !ADMITTED_LABELS.contains(&label.as_str()) {
        return Err(format!(
            "cross-label-ingest-refused: {name} declares content_label {label:?}; \
             this twin admits only {ADMITTED_LABELS:?} (Bloch lane law)"
        ));
    }
    let digest = skill_md_digest(skill_dir);
    let exists = store["records"].get(&name).is_some();
    if !exists {
        let record = blank_record(&name, &label, "skill", today);
        if let Some(records) = store["records"].as_object_mut() {
            records.insert(name.clone(), record);
        }
    }
    let record = record_mut(store, &name)?;
    let prior_digest = record["sources"][source]["skill_md_sha256"]
        .as_str()
        .map(str::to_string);
    record["sources"][source] = json!({
        "presence": "present",
        "skill_md_sha256": digest,
        "tree_dir": skill_dir.to_string_lossy(),
    });
    record["provenance"]["last_reconciled"] = json!(today);
    if !provenance_origin.is_empty() && record["provenance"]["origin"] == json!("") {
        record["provenance"]["origin"] = json!(provenance_origin);
    }
    // A changed SKILL.md hash holds the record at `recorded`
    // until the D2 bar for its state is re-met (DESIGN §4).
    let changed = prior_digest
        .as_deref()
        .is_some_and(|prior| prior != digest.as_str());
    if changed && record["lifecycle"]["state"] != json!("recorded") {
        let from = record["lifecycle"]["state"]
            .as_str()
            .unwrap_or("")
            .to_string();
        record["lifecycle"]["state"] = json!("recorded");
        push_log(
            record,
            Some(&from),
            "recorded",
            today,
            "skill-ingest",
            "SKILL.md hash changed since last reconcile; held at recorded per D2",
        );
    }
    Ok(
        json!({"name": name, "content_label": label, "skill_md_sha256": record["sources"][source]["skill_md_sha256"], "changed": changed}),
    )
}

/// Ingest every skill tree under a source root. Cross-label
/// trees are refused individually and named in the report.
pub fn ingest_root(
    store: &mut Value,
    root: &Path,
    source: &str,
    provenance_origin: &str,
    today: &str,
) -> Value {
    let mut ingested = Vec::new();
    let mut refused: Vec<Value> = Vec::new();
    let mut unreadable = false;
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => {
            return json!({"source": source, "root": root.to_string_lossy(),
                          "unreadable": format!("{e}"), "ingested": [], "refused": []});
        }
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p.join("SKILL.md").is_file())
        .collect();
    dirs.sort();
    if dirs.len() > ROOT_SKILLS_MAX {
        unreadable = true;
        dirs.truncate(ROOT_SKILLS_MAX);
    }
    for dir in &dirs {
        match ingest_skill(store, dir, source, provenance_origin, today) {
            Ok(report) => ingested.push(report),
            Err(e) => refused.push(json!({"tree": dir.to_string_lossy(), "error": e})),
        }
    }
    json!({"source": source, "root": root.to_string_lossy(),
           "count": ingested.len(), "ingested": ingested,
           "refused": refused, "truncated": unreadable})
}

/// Census one source root without touching the store:
/// name → {label, skill_md_sha256}. An unreadable root is
/// reported as such, never omitted (DESIGN §2).
pub fn census_source(root: &Path) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p.join("SKILL.md").is_file())
        .collect();
    dirs.sort();
    for dir in dirs.iter().take(ROOT_SKILLS_MAX) {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        out.insert(
            name,
            json!({"content_label": tree_label(dir).unwrap_or_default(),
                   "skill_md_sha256": skill_md_digest(dir),
                   "tree_dir": dir.to_string_lossy()}),
        );
    }
    out
}

/// Reconcile the store against named sources (DESIGN §3):
/// drift named per class, label disagreements named and never
/// silently resolved.
pub fn reconcile(store: &mut Value, sources: &[(String, PathBuf)], today: &str) -> Value {
    let mut censuses: Vec<(String, BTreeMap<String, Value>)> = Vec::new();
    let mut unreadable_sources: Vec<String> = Vec::new();
    for (name, root) in sources {
        if root.is_dir() {
            censuses.push((name.clone(), census_source(root)));
        } else {
            unreadable_sources.push(name.clone());
        }
    }
    let store_names: Vec<String> = store["records"]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let mut in_source_not_in_store: Vec<Value> = Vec::new();
    let mut hash_drift: Vec<Value> = Vec::new();
    let mut label_disagreements: Vec<Value> = Vec::new();
    // Per-name view across sources.
    let mut by_name: BTreeMap<String, Vec<(String, Value)>> = BTreeMap::new();
    for (source, census) in &censuses {
        for (name, facts) in census {
            by_name
                .entry(name.clone())
                .or_default()
                .push((source.clone(), facts.clone()));
            if !store_names.contains(name) {
                in_source_not_in_store.push(json!({"name": name, "source": source}));
            }
        }
    }
    for (name, seen) in &by_name {
        // Hash drift: any pair of sources disagreeing.
        let digests: Vec<(&String, &str)> = seen
            .iter()
            .map(|(s, f)| (s, f["skill_md_sha256"].as_str().unwrap_or("")))
            .collect();
        if digests.len() > 1 && digests.iter().any(|(_, d)| *d != digests[0].1) {
            hash_drift.push(json!({"name": name,
                "digests": digests.iter().map(|(s, d)| json!({"source": s, "skill_md_sha256": d})).collect::<Vec<_>>()}));
        }
        // Label disagreements across sources, and vs the store.
        let mut labels: Vec<(String, String)> = seen
            .iter()
            .map(|(s, f)| {
                (
                    s.clone(),
                    f["content_label"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        if let Some(record) = store["records"].get(name) {
            labels.push((
                "store".to_string(),
                record["content_label"].as_str().unwrap_or("").to_string(),
            ));
        }
        let first = labels.first().map(|(_, l)| l.clone()).unwrap_or_default();
        if labels.iter().any(|(_, l)| *l != first) {
            label_disagreements.push(json!({"name": name,
                "labels": labels.iter().map(|(s, l)| json!({"source": s, "content_label": l})).collect::<Vec<_>>()}));
        }
    }
    let in_store_not_in_source: Vec<Value> = store_names
        .iter()
        .filter(|name| !by_name.contains_key(*name))
        .map(|name| json!({"name": name}))
        .collect();
    // Refresh per-record source presence from the censuses.
    for (source, census) in &censuses {
        for (name, facts) in census {
            if let Some(record) = store["records"]
                .as_object_mut()
                .and_then(|o| o.get_mut(name))
            {
                record["sources"][source] = json!({
                    "presence": "present",
                    "skill_md_sha256": facts["skill_md_sha256"],
                    "tree_dir": facts["tree_dir"],
                });
                record["provenance"]["last_reconciled"] = json!(today);
            }
        }
    }
    json!({
        "store_count": store_names.len(),
        "sources": censuses.iter().map(|(n, c)| json!({"source": n, "count": c.len()})).collect::<Vec<_>>(),
        "unreadable_sources": unreadable_sources,
        "in_source_not_in_store": in_source_not_in_store,
        "in_store_not_in_source": in_store_not_in_source,
        "hash_drift": hash_drift,
        "label_disagreements": label_disagreements,
    })
}

// ---------------------------------------------------------------- eval

/// The eval leg (DESIGN §5.1): run the P1 structural checker
/// over the recorded skill's tree, record the outcome, and
/// drive the `eval-recorded` transition when the bar is met.
pub fn eval_skill(store: &mut Value, name: &str, today: &str) -> Result<Value, String> {
    let tree = record_ref(store, name)?["tree_dir_hint"]
        .as_str()
        .map(str::to_string);
    let tree = tree.or_else(|| {
        record_ref(store, name).ok().and_then(|r| {
            r["sources"].as_object().and_then(|sources| {
                sources
                    .values()
                    .find_map(|s| s["tree_dir"].as_str().map(str::to_string))
            })
        })
    });
    let Some(tree) = tree else {
        return Err(format!("eval-refused: {name} has no recorded tree"));
    };
    let report = evals::check_evals(Path::new(&tree), name);
    let record = record_mut(store, name)?;
    record["eval"] = json!({
        "dataset": if report["present"] == json!(true) { "present" } else { "absent" },
        "cases": report["case_count"],
        "negatives": report["negative_count"],
        "estate_minimum_met": report["estate_minimum_met"],
        "sufficiency_structure_met": report["sufficiency_structure_met"],
        "last_checked": today,
    });
    if report["estate_minimum_met"] == json!(true) {
        let state = record["lifecycle"]["state"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if state == "recorded" || state == "validated" {
            record["lifecycle"]["state"] = json!("eval-recorded");
            push_log(
                record,
                Some(&state),
                "eval-recorded",
                today,
                "skill-eval",
                "eval dataset present and estate minimum met",
            );
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------- benchmark

/// Wilson score interval half-width for a binomial proportion
/// (z = 1.96), computed in code from the arm's counts — the
/// report's own arithmetic is never trusted (DESIGN §5.2).
pub fn wilson_half_width(passed: u64, total: u64) -> f64 {
    if total == 0 {
        return 1.0;
    }
    let n = total as f64;
    let p = passed as f64 / n;
    let z = 1.96_f64;
    let denom = 1.0 + z * z / n;
    let centre = (p + z * z / (2.0 * n)) / denom;
    let margin = (z / denom) * ((p * (1.0 - p) / n) + (z * z / (4.0 * n * n))).sqrt();
    let lo = (centre - margin).max(0.0);
    let hi = (centre + margin).min(1.0);
    (hi - lo) / 2.0
}

/// Does a recorded run meet full sufficiency (DESIGN §4)?
pub fn run_meets_sufficiency(run: &Value) -> bool {
    run["cases"].as_u64().unwrap_or(0) >= SUFFICIENCY_CASES_MIN
        && run["negatives"].as_u64().unwrap_or(0) >= 1
        && run["paired_cases"].as_u64().unwrap_or(0) >= SUFFICIENCY_PAIRED_MIN
        && run["wilson_half_width"].as_f64().unwrap_or(1.0) <= SUFFICIENCY_WILSON_MAX
}

/// Set a record's benchmark state, enforcing the §4 bar in
/// code: `measured` is refused, by name, when no recorded run
/// meets full sufficiency.
pub fn set_benchmark_state(store: &mut Value, name: &str, state: &str) -> Result<(), String> {
    let record = record_mut(store, name)?;
    if state == "measured" {
        let runs = record["benchmark"]["runs"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !runs.iter().any(run_meets_sufficiency) {
            return Err(format!(
                "benchmark-state-refused: {name} cannot be marked measured — no recorded \
                 run meets full sufficiency (>= {SUFFICIENCY_CASES_MIN} cases, >= 1 negative, \
                 >= {SUFFICIENCY_PAIRED_MIN} paired cases, Wilson half-width <= {SUFFICIENCY_WILSON_MAX})"
            ));
        }
    } else if state != "none" && state != "provisional" {
        return Err(format!("benchmark-state-refused: unknown state {state:?}"));
    }
    record["benchmark"]["state"] = json!(state);
    Ok(())
}

/// Ingest a pilot-runner report (DESIGN §5.2): recompute the
/// Wilson half-width from the per-arm counts, record the run,
/// and set the benchmark state per §4. A run below full
/// sufficiency records state `provisional`, never `measured`.
pub fn record_benchmark(
    store: &mut Value,
    name: &str,
    report: &Value,
    today: &str,
) -> Result<Value, String> {
    let with = &report["arms"]["with_skill"];
    let passed = with["passed"]
        .as_u64()
        .ok_or("benchmark-report-refused: arms.with_skill.passed missing")?;
    let total = with["total"]
        .as_u64()
        .ok_or("benchmark-report-refused: arms.with_skill.total missing")?;
    let wilson = wilson_half_width(passed, total);
    let run = json!({
        "date": today,
        "cases": report["cases"],
        "paired_cases": report["paired_cases"],
        "negatives": report["negatives"],
        "wilson_half_width": wilson,
        "verdict": report["verdict"],
        "report_ref": report["report_ref"],
    });
    let meets = run_meets_sufficiency(&run);
    {
        let record = record_mut(store, name)?;
        if let Some(runs) = record["benchmark"]["runs"].as_array_mut() {
            if runs.len() >= RUNS_MAX {
                runs.remove(0);
            }
            runs.push(run.clone());
        }
    }
    set_benchmark_state(store, name, if meets { "measured" } else { "provisional" })?;
    let record = record_mut(store, name)?;
    let state = record["lifecycle"]["state"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if state == "recorded" || state == "validated" || state == "eval-recorded" {
        record["lifecycle"]["state"] = json!("benchmark-recorded");
        push_log(
            record,
            Some(&state),
            "benchmark-recorded",
            today,
            "skill-benchmark",
            "benchmark run recorded",
        );
    }
    Ok(
        json!({"recorded_run": run, "benchmark_state": if meets { "measured" } else { "provisional" }}),
    )
}

// ---------------------------------------------------------------- validate

/// The format gate (DESIGN §5.3 step 1): name charset, name ==
/// directory, description 1–1024, frontmatter parses.
pub fn format_gate(skill_dir: &Path) -> Value {
    let facts = skills::inspect_skill(&skill_dir.join("SKILL.md"), "validate");
    let name_ok = !facts.name.is_empty()
        && facts
            .name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    let pass = facts.frontmatter_ok && name_ok && facts.name == facts.dir_name;
    json!({"pass": pass, "name": facts.name, "issues": facts.issues,
           "description_len": facts.description_len})
}

/// Rust-side estate-skill-card/2 checks mirroring P0's
/// `validate_card.py` rules: required blocks present; a
/// governance block, when present, must carry its license —
/// the failure names `estate.governance.license`, matching
/// the P0 sentinel pair's contract.
pub fn validate_card_json(card: &Value) -> Vec<String> {
    let mut issues = Vec::new();
    if card["uri"]
        .as_str()
        .is_none_or(|u| !u.starts_with("skill://"))
    {
        issues.push("uri".to_string());
    }
    if card["frontmatter"]["name"]
        .as_str()
        .is_none_or(str::is_empty)
    {
        issues.push("frontmatter.name".to_string());
    }
    if card["frontmatter"]["description"]
        .as_str()
        .is_none_or(str::is_empty)
    {
        issues.push("frontmatter.description".to_string());
    }
    if !card["files"].is_array() {
        issues.push("files".to_string());
    }
    let estate = &card["estate"];
    if estate.is_null() {
        issues.push("estate".to_string());
        return issues;
    }
    if estate["content_label"].as_str().is_none_or(str::is_empty) {
        issues.push("estate.content_label".to_string());
    }
    if estate["audit"]["verdict"]
        .as_str()
        .is_none_or(str::is_empty)
    {
        issues.push("estate.audit.verdict".to_string());
    }
    if estate["eval"]["dataset"].as_str().is_none_or(str::is_empty) {
        issues.push("estate.eval.dataset".to_string());
    }
    if estate["signature"]["oms"]
        .as_str()
        .is_none_or(str::is_empty)
    {
        issues.push("estate.signature.oms".to_string());
    }
    if let Some(governance) = estate.get("governance").filter(|g| !g.is_null()) {
        if governance["license"].as_str().is_none_or(str::is_empty) {
            issues.push("estate.governance.license".to_string());
        }
        if governance["owner"].as_str().is_none_or(str::is_empty) {
            issues.push("estate.governance.owner".to_string());
        }
    }
    issues
}

/// Build the card for a recorded skill from its tree, via the
/// P1 emission module. Returns (card, truncated).
pub fn build_record_card(
    record: &Value,
    served_from: &str,
    audit_date: &str,
) -> Result<(Value, bool), String> {
    let tree = record["sources"]
        .as_object()
        .and_then(|sources| {
            sources
                .values()
                .find_map(|s| s["tree_dir"].as_str().map(PathBuf::from))
        })
        .ok_or_else(|| "card-refused: record has no recorded tree".to_string())?;
    let facts: SkillFacts = skills::inspect_skill(&tree.join("SKILL.md"), "store");
    Ok(skillcard::build_card(&facts, served_from, audit_date, None))
}

/// The validate leg (DESIGN §5.3), in order: format gate, card
/// validation, audit state recorded as-is, SkillSpector
/// evidence recorded under the constant posture (its score
/// gates nothing). Drives `→ validated` when format + card pass.
pub fn validate_skill(
    store: &mut Value,
    name: &str,
    today: &str,
    skillspector_report: Option<&Value>,
    audit_date: &str,
) -> Result<Value, String> {
    let tree = record_ref(store, name)?["sources"]
        .as_object()
        .and_then(|sources| {
            sources
                .values()
                .find_map(|s| s["tree_dir"].as_str().map(str::to_string))
        })
        .ok_or_else(|| format!("validate-refused: {name} has no recorded tree"))?;
    let format = format_gate(Path::new(&tree));
    let record_snapshot = record_ref(store, name)?.clone();
    let (card, _truncated) =
        build_record_card(&record_snapshot, "bespoke-skill-validate", audit_date)?;
    let card_issues = validate_card_json(&card);
    let card_pass = card_issues.is_empty();
    let record = record_mut(store, name)?;
    record["card"] = card;
    record["validation"]["format"] = json!(if format["pass"] == json!(true) {
        "pass"
    } else {
        "fail"
    });
    record["validation"]["card"] = json!(if card_pass { "pass" } else { "fail" });
    if let Some(report) = skillspector_report {
        record["validation"]["skillspector"] = json!({
            "state": "recorded",
            "score": report["score"],
            "findings_by_severity": report["findings_by_severity"],
            "report_ref": report["report_ref"],
            "posture": SKILLSPECTOR_POSTURE,
        });
    }
    let format_pass = record["validation"]["format"] == json!("pass");
    let card_ok = record["validation"]["card"] == json!("pass");
    if format_pass && card_ok {
        let state = record["lifecycle"]["state"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if state == "recorded" {
            record["lifecycle"]["state"] = json!("validated");
            push_log(
                record,
                Some(&state),
                "validated",
                today,
                "skill-validate",
                "format gate and card validation pass",
            );
        }
    }
    Ok(json!({"format": format, "card_issues": card_issues, "card_pass": card_pass}))
}

// ---------------------------------------------------------------- transitions

/// Lifecycle transitions with the §4 prerequisites enforced in
/// code. `published` is an export act, never a hand transition.
pub fn transition(
    store: &mut Value,
    name: &str,
    to: &str,
    actor: &str,
    reason: &str,
    today: &str,
) -> Result<Value, String> {
    let record = record_mut(store, name)?;
    let from = record["lifecycle"]["state"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let refuse = |why: &str| format!("transition-refused: {name} {from} -> {to}: {why}");
    match to {
        "validated" => {
            if record["validation"]["format"] != json!("pass")
                || record["validation"]["card"] != json!("pass")
            {
                return Err(refuse("format gate and card validation must both pass"));
            }
        }
        "eval-recorded" => {
            if record["eval"]["estate_minimum_met"] != json!(true) {
                return Err(refuse(
                    "eval dataset present and estate minimum met required",
                ));
            }
        }
        "benchmark-recorded" => {
            if record["benchmark"]["runs"]
                .as_array()
                .is_none_or(Vec::is_empty)
            {
                return Err(refuse("at least one benchmark run must be recorded"));
            }
        }
        "signed" => {
            if record["signature"]["oms"] != json!("present")
                || record["signature"]["verified_date"].is_null()
            {
                return Err(refuse("a verified signature must be recorded first"));
            }
        }
        "published" => {
            return Err(refuse(
                "publication is an export act (skill-export), not a hand transition",
            ));
        }
        "superseded" | "revoked" => {
            if reason.is_empty() {
                return Err(refuse("a reason is required"));
            }
        }
        other => {
            return Err(format!("transition-refused: unknown state {other:?}"));
        }
    }
    record["lifecycle"]["state"] = json!(to);
    push_log(record, Some(&from), to, today, actor, reason);
    Ok(json!({"name": name, "from": from, "to": to}))
}

// ---------------------------------------------------------------- export

/// The export leg (DESIGN §5.4): regenerate every published
/// record's card (cards exist only as generated here — D5),
/// emit the registry index + skills snapshot FROM the store,
/// and the llms.txt state lines (C11). Publication is this
/// act: exported records transition to `published`.
pub fn export_store(store: &mut Value, export_dir: &Path, today: &str) -> Result<Value, String> {
    std::fs::create_dir_all(export_dir).map_err(|e| format!("export mkdir: {e}"))?;
    let cards_dir = export_dir.join("cards");
    std::fs::create_dir_all(&cards_dir).map_err(|e| format!("export mkdir cards: {e}"))?;
    let names: Vec<String> = store["records"]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    let mut index_entries: Vec<Value> = Vec::new();
    let mut snapshot_skills: Vec<Value> = Vec::new();
    let mut llms_lines: Vec<String> = Vec::new();
    let mut published = 0usize;
    for name in &names {
        let state = store["records"][name]["lifecycle"]["state"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if state == "superseded" || state == "revoked" {
            continue;
        }
        let record_snapshot = store["records"][name].clone();
        // Cards regenerate only here (D5). A record with no
        // tree (registry-repo-tree class) exports without a
        // card and is named as such in the index.
        let card_state = match build_record_card(&record_snapshot, "bespoke-skill-export", today) {
            Ok((card, _truncated)) => {
                let card_path = cards_dir.join(format!("{name}.json"));
                let text = serde_json::to_string_pretty(&card)
                    .map_err(|e| format!("export card encode: {e}"))?;
                std::fs::write(&card_path, text).map_err(|e| format!("export card write: {e}"))?;
                if let Some(record) = store["records"]
                    .as_object_mut()
                    .and_then(|o| o.get_mut(name))
                {
                    record["card"] = card;
                }
                "generated"
            }
            Err(_) => "no-tree",
        };
        let record = &store["records"][name];
        index_entries.push(json!({
            "name": name,
            "content_label": record["content_label"],
            "class": record["class"],
            "lifecycle": "published",
            "card": card_state,
            "eval": record["eval"],
            "benchmark_state": record["benchmark"]["state"],
            "signature": record["signature"],
        }));
        snapshot_skills.push(json!({
            "uri": format!("skill://{name}/SKILL.md"),
            "name": name,
            "content_label": record["content_label"],
        }));
        llms_lines.push(format!(
            "{name}: audit={} eval={} benchmark={} signature={}",
            record["validation"]["audit"]
                .as_str()
                .unwrap_or("unaudited"),
            record["eval"]["dataset"].as_str().unwrap_or("absent"),
            record["benchmark"]["state"].as_str().unwrap_or("none"),
            record["signature"]["oms"].as_str().unwrap_or("absent"),
        ));
        if let Some(record) = store["records"]
            .as_object_mut()
            .and_then(|o| o.get_mut(name))
        {
            let from = record["lifecycle"]["state"]
                .as_str()
                .unwrap_or("")
                .to_string();
            if from != "published" {
                record["lifecycle"]["state"] = json!("published");
                push_log(
                    record,
                    Some(&from),
                    "published",
                    today,
                    "skill-export",
                    "emitted in the registry export",
                );
            }
        }
        published += 1;
    }
    let index = json!({"spec": INDEX_SPEC, "generated": today,
                       "count": index_entries.len(), "entries": index_entries});
    std::fs::write(
        export_dir.join("skill-index.json"),
        serde_json::to_string_pretty(&index).map_err(|e| format!("export encode: {e}"))?,
    )
    .map_err(|e| format!("export write index: {e}"))?;
    let snapshot = json!({"spec": "skills-snapshot/1", "generated": today,
                          "count": snapshot_skills.len(), "skills": snapshot_skills});
    std::fs::write(
        export_dir.join("skills-snapshot.json"),
        serde_json::to_string_pretty(&snapshot).map_err(|e| format!("export encode: {e}"))?,
    )
    .map_err(|e| format!("export write snapshot: {e}"))?;
    std::fs::write(
        export_dir.join("llms-state.txt"),
        llms_lines.join("\n") + "\n",
    )
    .map_err(|e| format!("export write llms: {e}"))?;
    Ok(json!({"index_spec": INDEX_SPEC, "published": published,
              "export_dir": export_dir.to_string_lossy()}))
}

// ---------------------------------------------------------------- access bundles

/// One surface's access bundle (DESIGN §7), generated from the
/// store. The Azoth surface is refused by name, in code: its
/// entitlement is SFW-only and no bundle from this twin may
/// name it.
pub fn access_bundle(store: &Value, surface: &str) -> Result<Value, String> {
    if surface == "azoth" || surface == "grokbot-azoth" {
        return Err(
            "access-bundle-refused: azoth is entitled to the SFW registry only; \
             no bundle from the NSFW twin may name it (Bloch lane law)"
                .to_string(),
        );
    }
    if !ENTITLED_SURFACES.contains(&surface) {
        return Err(format!(
            "access-bundle-refused: unknown surface {surface:?}"
        ));
    }
    let published: Vec<Value> = store["records"]
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(_, r)| {
                    !matches!(
                        r["lifecycle"]["state"].as_str(),
                        Some("superseded") | Some("revoked")
                    )
                })
                .map(|(name, r)| json!({"name": name, "content_label": r["content_label"]}))
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "spec": "surface-access-bundle/1",
        "surface": surface,
        "registry": "bespoke",
        "index_spec": INDEX_SPEC,
        "mcp_server": {"name": "bespoke", "transport": "stdio",
                       "surface": "skills-over-MCP (SEP-2640)"},
        "published_count": published.len(),
        "skills": published,
    }))
}

/// Emit every entitled surface's bundle into `out_dir`.
pub fn export_access_bundles(store: &Value, out_dir: &Path) -> Result<Value, String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("bundle mkdir: {e}"))?;
    let mut emitted = Vec::new();
    for surface in ENTITLED_SURFACES {
        let bundle = access_bundle(store, surface)?;
        std::fs::write(
            out_dir.join(format!("bundle-{surface}.json")),
            serde_json::to_string_pretty(&bundle).map_err(|e| format!("bundle encode: {e}"))?,
        )
        .map_err(|e| format!("bundle write: {e}"))?;
        emitted.push(json!({"surface": surface, "published_count": bundle["published_count"]}));
    }
    Ok(json!({"bundles": emitted, "azoth_bundle": "absent-by-law"}))
}

// ---------------------------------------------------------------- plugins

/// Scaffold one plugin per target format (DESIGN §8), from
/// this twin's template shapes. Formats were read from the
/// live primo surfaces at lane time.
pub fn scaffold_plugin(out_dir: &Path, name: &str, target: &str) -> Result<Value, String> {
    if !PLUGIN_TARGETS.contains(&target) {
        return Err(format!(
            "plugin-scaffold-refused: unknown target {target:?}"
        ));
    }
    let root = out_dir.join(name).join(target);
    std::fs::create_dir_all(&root).map_err(|e| format!("scaffold mkdir: {e}"))?;
    let mut files: Vec<String> = Vec::new();
    let mut write = |rel: &str, text: String| -> Result<(), String> {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("scaffold mkdir: {e}"))?;
        }
        std::fs::write(&path, text).map_err(|e| format!("scaffold write: {e}"))?;
        files.push(rel.to_string());
        Ok(())
    };
    match target {
        "claude-code" => {
            write(
                ".claude-plugin/plugin.json",
                serde_json::to_string_pretty(&json!({
                    "name": name, "version": "0.1.0",
                    "description": format!("{name} — scaffolded by bespoke plugin-scaffold"),
                }))
                .map_err(|e| format!("scaffold encode: {e}"))?,
            )?;
            for dir in ["commands", "agents", "skills"] {
                std::fs::create_dir_all(root.join(dir))
                    .map_err(|e| format!("scaffold mkdir: {e}"))?;
                files.push(format!("{dir}/"));
            }
        }
        "codex" => {
            write(
                ".codex-plugin/plugin.json",
                serde_json::to_string_pretty(&json!({
                    "name": name, "version": "0.1.0",
                    "description": format!("{name} — scaffolded by bespoke plugin-scaffold"),
                }))
                .map_err(|e| format!("scaffold encode: {e}"))?,
            )?;
        }
        "opencode" => {
            write(
                "plugin.ts",
                format!(
                    "// {name} — scaffolded by bespoke plugin-scaffold (OpenCode module form).\n\
                     export const Plugin = async () => {{ return {{}} }};\n"
                ),
            )?;
        }
        "phlow" => {
            // phlow's plugin template of record
            // (`plugins/example_tool.py` in the phlow repo): a
            // Python module carrying TOOL_SPEC + run(). phlow's
            // Rust runtime disables executable plugins by
            // construction, so the twin-side act is scaffold +
            // record + card only.
            let module = name.replace('-', "_");
            write(
                &format!("{module}.py"),
                format!(
                    "\"\"\"\n{name} -- scaffolded by bespoke plugin-scaffold, in the form of phlow's plugin template of record (TOOL_SPEC + run()).\n\"\"\"\n\nTOOL_SPEC = {{\"name\": \"{module}\", \"description\": \"{name} -- scaffolded plugin tool.\", \"parameters\": {{\"type\": \"object\", \"properties\": {{}}, \"required\": []}}}}\n\n\ndef run() -> str:\n    return \"{name}: scaffolded, not yet implemented\"\n"
                ),
            )?;
        }
        _ => unreachable!(),
    }
    Ok(json!({"name": name, "target": target, "root": root.to_string_lossy(), "files": files}))
}

/// A plugin record (DESIGN §8): same legs as a skill, class
/// `plugin`, with its target list.
pub fn register_plugin(
    store: &mut Value,
    name: &str,
    label: &str,
    targets: &[String],
    today: &str,
) -> Result<Value, String> {
    if !ADMITTED_LABELS.contains(&label) {
        return Err(format!(
            "cross-label-ingest-refused: plugin {name} declares content_label {label:?}; \
             this twin admits only {ADMITTED_LABELS:?} (Bloch lane law)"
        ));
    }
    let mut record = blank_record(name, label, "plugin", today);
    record["targets"] = json!(targets);
    if let Some(records) = store["records"].as_object_mut() {
        records.insert(name.to_string(), record);
    }
    Ok(json!({"name": name, "class": "plugin", "targets": targets}))
}

/// The plugin card: the same generator shape as a skill card,
/// with the `estate.plugin` block (DESIGN §8). Plugin-card
/// validation is this twin's own ([`validate_plugin_card`]).
pub fn build_plugin_card(record: &Value) -> Value {
    json!({
        "uri": format!("plugin://{}/plugin.json", record["name"].as_str().unwrap_or("")),
        "frontmatter": {"name": record["name"], "description": "scaffolded plugin"},
        "files": [],
        "estate": {
            "content_label": record["content_label"],
            "audit": {"verdict": "unaudited", "date": "1970-01-01"},
            "eval": record["eval"],
            "signature": {"oms": "absent"},
            "plugin": {"targets": record["targets"], "entrypoints": {}, "format": "per-target"},
        },
    })
}

/// Twin-side plugin-card validation (DESIGN §8).
pub fn validate_plugin_card(card: &Value) -> Vec<String> {
    // The plugin card shares the skill card's shape except the
    // uri scheme (`plugin://`), so it runs the shared checks
    // minus that one rule.
    let mut issues: Vec<String> = validate_card_json(card)
        .into_iter()
        .filter(|issue| issue != "uri")
        .collect();
    if card["uri"]
        .as_str()
        .is_none_or(|u| !u.starts_with("plugin://"))
    {
        issues.push("uri".to_string());
    }
    let plugin = &card["estate"]["plugin"];
    if plugin.is_null() {
        issues.push("estate.plugin".to_string());
    } else if plugin["targets"].as_array().is_none_or(Vec::is_empty) {
        issues.push("estate.plugin.targets".to_string());
    }
    issues
}

// ---------------------------------------------------------------- signing

/// Assemble the published directory form (DESIGN §6): the
/// skill's files + generated `skill-card.md` + generated
/// `BENCHMARK.md` (honest no-live-results form where no run
/// exists). Returns the assembled directory.
pub fn assemble_published_form(record: &Value, out_root: &Path) -> Result<PathBuf, String> {
    let tree = record["sources"]
        .as_object()
        .and_then(|sources| {
            sources
                .values()
                .find_map(|s| s["tree_dir"].as_str().map(PathBuf::from))
        })
        .ok_or_else(|| "sign-refused: record has no recorded tree".to_string())?;
    let name = record["name"].as_str().unwrap_or("");
    let dest = out_root.join(name);
    std::fs::create_dir_all(&dest).map_err(|e| format!("sign mkdir: {e}"))?;
    copy_tree(&tree, &dest)?;
    let card = record["card"].clone();
    let card_md = format!(
        "# skill-card — {name}\n\n```json\n{}\n```\n",
        serde_json::to_string_pretty(&card).map_err(|e| format!("sign card encode: {e}"))?
    );
    std::fs::write(dest.join("skill-card.md"), card_md)
        .map_err(|e| format!("sign write card: {e}"))?;
    let bench_state = record["benchmark"]["state"].as_str().unwrap_or("none");
    let bench_md = if bench_state == "none" {
        format!(
            "# BENCHMARK — {name}\n\nNo live benchmark run exists for this skill. \
                 Benchmark state: none. This file is the honest no-live-results form.\n"
        )
    } else {
        format!(
            "# BENCHMARK — {name}\n\nBenchmark state: {bench_state}.\n\n```json\n{}\n```\n",
            serde_json::to_string_pretty(&record["benchmark"])
                .map_err(|e| format!("sign bench encode: {e}"))?
        )
    };
    std::fs::write(dest.join("BENCHMARK.md"), bench_md)
        .map_err(|e| format!("sign write bench: {e}"))?;
    Ok(dest)
}

fn copy_tree(src: &Path, dest: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(src).map_err(|e| format!("sign read tree: {e}"))? {
        let entry = entry.map_err(|e| format!("sign read tree: {e}"))?;
        let path = entry.path();
        let target = dest.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| format!("sign stat: {e}"))?;
        if kind.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| format!("sign mkdir: {e}"))?;
            copy_tree(&path, &target)?;
        } else if kind.is_file() {
            std::fs::copy(&path, &target).map_err(|e| format!("sign copy: {e}"))?;
        }
    }
    Ok(())
}

/// The anchor a chain earns (DESIGN §6): `estate-root` ONLY
/// when the chain's root fingerprint is registered in the
/// twin's config; otherwise `pilot`. No code path in this
/// commission can emit `estate-root` for an unregistered root.
pub fn anchor_for(root_fingerprint: &str, registered_roots: &[String]) -> &'static str {
    if registered_roots.iter().any(|r| r == root_fingerprint) {
        "estate-root"
    } else {
        "pilot"
    }
}

/// Refuse an `estate-root` claim for an unregistered root —
/// the named refusal the §6 unit test proves.
pub fn require_anchor(
    requested: &str,
    root_fingerprint: &str,
    registered_roots: &[String],
) -> Result<&'static str, String> {
    let earned = anchor_for(root_fingerprint, registered_roots);
    if requested == "estate-root" && earned != "estate-root" {
        return Err(
            "anchor-refused: estate-root is issuable only when the signing chain's root \
             fingerprint is registered in the twin's config; no such registration exists — \
             the estate root ceremony is the Owner's pending act (CEREMONY.md)"
                .to_string(),
        );
    }
    Ok(earned)
}

fn run_model_signing(binary: &Path, args: &[String]) -> Result<String, String> {
    let output = Command::new(binary)
        .args(args)
        .output()
        .map_err(|e| format!("model-signing-exec-failed: {e}"))?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if output.status.success() {
        Ok(text)
    } else {
        Err(format!("model-signing-failed: {text}"))
    }
}

/// Sign a record's published form and verify it in the same
/// act (DESIGN §6): `verified_date` is restamped ONLY from the
/// verify run's result, never from the sign act's assertion.
#[allow(clippy::too_many_arguments)]
pub fn sign_record(
    store: &mut Value,
    name: &str,
    model_signing: &Path,
    private_key: &Path,
    signing_cert: &Path,
    chain: &Path,
    root_fingerprint: &str,
    registered_roots: &[String],
    out_root: &Path,
    today: &str,
) -> Result<Value, String> {
    if !model_signing.is_file() {
        return Err(format!(
            "sign-refused: model_signing not found at {} — the sign leg runs only on the \
             flake-pinned 1.1.1 from the qompass-wt dev shell (DESIGN FC-5)",
            model_signing.display()
        ));
    }
    let anchor = require_anchor("pilot", root_fingerprint, registered_roots)?;
    let record_snapshot = record_ref(store, name)?.clone();
    let dir = assemble_published_form(&record_snapshot, out_root)?;
    let sig = dir.join("skill.oms.sig");
    let signer = std::process::Command::new("openssl")
        .args([
            "x509",
            "-noout",
            "-subject",
            "-in",
            &signing_cert.to_string_lossy(),
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    run_model_signing(
        model_signing,
        &[
            "sign".into(),
            "certificate".into(),
            dir.to_string_lossy().to_string(),
            "--private_key".into(),
            private_key.to_string_lossy().to_string(),
            "--signing_certificate".into(),
            signing_cert.to_string_lossy().to_string(),
            "--certificate_chain".into(),
            chain.to_string_lossy().to_string(),
            "--signature".into(),
            sig.to_string_lossy().to_string(),
            "--ignore-paths".into(),
            "skill.oms.sig".into(),
        ],
    )?;
    let verify_out = verify_signature(model_signing, &dir, &sig, chain)?;
    let record = record_mut(store, name)?;
    record["signature"] = json!({
        "oms": "present", "method": "certificate", "signer": signer,
        "anchor": anchor, "signed_snapshot": dir.to_string_lossy(),
        "verified_date": today,
    });
    let state = record["lifecycle"]["state"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if state != "published" && state != "superseded" && state != "revoked" {
        record["lifecycle"]["state"] = json!("signed");
        push_log(
            record,
            Some(&state),
            "signed",
            today,
            "skill-sign",
            "signature over the published form verifies clean",
        );
    }
    Ok(json!({"signed_dir": dir.to_string_lossy(), "anchor": anchor, "verify": verify_out}))
}

/// Verify a published form's signature against an anchor chain
/// (DESIGN §6). This is the only source of a `verified_date`.
pub fn verify_signature(
    model_signing: &Path,
    dir: &Path,
    sig: &Path,
    chain: &Path,
) -> Result<String, String> {
    run_model_signing(
        model_signing,
        &[
            "verify".into(),
            "certificate".into(),
            dir.to_string_lossy().to_string(),
            "--signature".into(),
            sig.to_string_lossy().to_string(),
            "--certificate_chain".into(),
            chain.to_string_lossy().to_string(),
            "--ignore-paths".into(),
            "skill.oms.sig".into(),
        ],
    )
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "bespoke-skillstore-{tag}-{}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_skill(root: &Path, name: &str, label: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).expect("skill dir");
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: A test skill.\nmetadata:\n  content_label: {label}\n---\n\nBody.\n"),
        )
        .expect("skill write");
        dir
    }

    #[test]
    fn cross_label_ingest_is_refused_named() {
        let root = temp_dir("cross");
        let dir = write_skill(&root, "sfw-skill", "sfw");
        let mut store = empty_store();
        let err = ingest_skill(&mut store, &dir, "hatch", "test", "2026-12-18")
            .expect_err("sfw must be refused");
        assert!(err.contains("cross-label-ingest-refused"), "{err}");
        assert!(store["records"].as_object().expect("records").is_empty());
    }

    #[test]
    fn ingest_is_idempotent_apart_from_reconcile_stamps() {
        let root = temp_dir("idem");
        let dir = write_skill(&root, "local-test", "nsfw");
        let mut store = empty_store();
        ingest_skill(&mut store, &dir, "hatch", "test", "2026-12-18").expect("ingest");
        let first = store["records"]["local-test"].clone();
        ingest_skill(&mut store, &dir, "hatch", "test", "2026-12-18").expect("re-ingest");
        let second = store["records"]["local-test"].clone();
        assert_eq!(
            first, second,
            "double ingest of an unchanged tree must not drift the record"
        );
    }

    #[test]
    fn measured_below_full_sufficiency_is_refused_named() {
        let root = temp_dir("bench");
        let dir = write_skill(&root, "local-bench", "nsfw-pure");
        let mut store = empty_store();
        ingest_skill(&mut store, &dir, "hatch", "test", "2026-12-18").expect("ingest");
        // A provisional-grade run: 6 cases, 6 paired — below bar.
        let report = json!({"cases": 6, "negatives": 1, "paired_cases": 6,
                            "arms": {"with_skill": {"passed": 6, "total": 6},
                                     "without_skill": {"passed": 2, "total": 6}},
                            "verdict": "provisional", "report_ref": "fixture"});
        let outcome =
            record_benchmark(&mut store, "local-bench", &report, "2026-12-18").expect("record");
        assert_eq!(outcome["benchmark_state"], json!("provisional"));
        let err = set_benchmark_state(&mut store, "local-bench", "measured")
            .expect_err("measured below the bar must be refused");
        assert!(err.contains("benchmark-state-refused"), "{err}");
        assert_eq!(
            store["records"]["local-bench"]["benchmark"]["state"],
            json!("provisional")
        );
    }

    #[test]
    fn measured_at_full_sufficiency_is_admitted() {
        let root = temp_dir("benchfull");
        let dir = write_skill(&root, "local-full", "nsfw");
        let mut store = empty_store();
        ingest_skill(&mut store, &dir, "hatch", "test", "2026-12-18").expect("ingest");
        let report = json!({"cases": 12, "negatives": 2, "paired_cases": 12,
                            "arms": {"with_skill": {"passed": 12, "total": 12},
                                     "without_skill": {"passed": 3, "total": 12}},
                            "verdict": "measured", "report_ref": "fixture"});
        let outcome =
            record_benchmark(&mut store, "local-full", &report, "2026-12-18").expect("record");
        assert_eq!(outcome["benchmark_state"], json!("measured"));
    }

    #[test]
    fn tier3_scenario_records_provisional_with_true_wilson() {
        // The gunsmith-side defective-ingest scenario of
        // record (RECORD-RESUMPTION-20261218 §6), pinned on
        // this twin too: 10/12 with-skill passes is
        // provisional (Wilson 0.2005 > 0.20), never measured.
        let root = temp_dir("bencht3");
        let dir = write_skill(&root, "local-t3", "nsfw");
        let mut store = empty_store();
        ingest_skill(&mut store, &dir, "hatch", "test", "2026-12-18").expect("ingest");
        let report = json!({"cases": 12, "negatives": 1, "paired_cases": 12,
                            "arms": {"with_skill": {"passed": 10, "total": 12},
                                     "without_skill": {"passed": 7, "total": 12}},
                            "verdict": {"state": "provisional"}, "report_ref": "tier3-proof"});
        let outcome =
            record_benchmark(&mut store, "local-t3", &report, "2026-12-18").expect("record");
        assert_eq!(outcome["benchmark_state"], json!("provisional"));
        let hw = outcome["recorded_run"]["wilson_half_width"]
            .as_f64()
            .unwrap();
        assert!((hw - 0.2005).abs() < 0.001, "{hw}");
    }

    #[test]
    fn missing_arm_count_refused_named() {
        let root = temp_dir("benchmiss");
        let dir = write_skill(&root, "local-miss", "nsfw");
        let mut store = empty_store();
        ingest_skill(&mut store, &dir, "hatch", "test", "2026-12-18").expect("ingest");
        let report = json!({"cases": 12, "negatives": 1, "paired_cases": 12,
                            "arms": {"with_skill": {"total": 12},
                                     "without_skill": {"passed": 7, "total": 12}},
                            "verdict": "provisional", "report_ref": "fixture"});
        let err = record_benchmark(&mut store, "local-miss", &report, "2026-12-18")
            .expect_err("a missing arm count must be refused, never defaulted");
        assert!(err.contains("benchmark-report-refused"), "{err}");
    }

    #[test]
    fn wilson_half_width_shrinks_with_n() {
        let small = wilson_half_width(9, 10);
        let large = wilson_half_width(90, 100);
        assert!(large < small, "{large} !< {small}");
        assert!(wilson_half_width(0, 0) == 1.0);
    }

    #[test]
    fn card_sentinel_fail_names_governance_license() {
        let mut card = json!({
            "uri": "skill://x/SKILL.md",
            "frontmatter": {"name": "x", "description": "d"},
            "files": [],
            "estate": {"content_label": "nsfw",
                       "audit": {"verdict": "unaudited", "date": "1970-01-01"},
                       "eval": {"dataset": "absent"},
                       "signature": {"oms": "absent"},
                       "governance": {"owner": "o"}},
        });
        let issues = validate_card_json(&card);
        assert!(
            issues.iter().any(|i| i == "estate.governance.license"),
            "{issues:?}"
        );
        card["estate"]["governance"]["license"] = json!("Apache-2.0");
        assert!(validate_card_json(&card).is_empty());
    }

    #[test]
    fn azoth_bundle_is_refused_named() {
        let store = empty_store();
        let err = access_bundle(&store, "azoth").expect_err("azoth must be refused");
        assert!(err.contains("access-bundle-refused"), "{err}");
        for surface in ENTITLED_SURFACES {
            assert!(access_bundle(&store, surface).is_ok(), "{surface}");
        }
    }

    #[test]
    fn estate_root_anchor_is_refused_without_registration() {
        let err = require_anchor("estate-root", "AA:BB", &[])
            .expect_err("unregistered estate-root must be refused");
        assert!(err.contains("anchor-refused"), "{err}");
        assert_eq!(
            require_anchor("pilot", "AA:BB", &[]).expect("pilot"),
            "pilot"
        );
        assert_eq!(
            require_anchor("estate-root", "AA:BB", &["AA:BB".to_string()]).expect("registered"),
            "estate-root"
        );
    }

    #[test]
    fn published_is_not_a_hand_transition() {
        let root = temp_dir("trans");
        let dir = write_skill(&root, "local-trans", "nsfw");
        let mut store = empty_store();
        ingest_skill(&mut store, &dir, "hatch", "test", "2026-12-18").expect("ingest");
        let err = transition(
            &mut store,
            "local-trans",
            "published",
            "test",
            "",
            "2026-12-18",
        )
        .expect_err("published must be refused as a hand transition");
        assert!(err.contains("transition-refused"), "{err}");
        let err = transition(
            &mut store,
            "local-trans",
            "revoked",
            "test",
            "",
            "2026-12-18",
        )
        .expect_err("revoke without reason must be refused");
        assert!(err.contains("transition-refused"), "{err}");
        transition(
            &mut store,
            "local-trans",
            "revoked",
            "test",
            "named reason",
            "2026-12-18",
        )
        .expect("revoke with reason");
    }

    #[test]
    fn reconcile_names_label_disagreements() {
        let root_a = temp_dir("reca");
        let root_b = temp_dir("recb");
        write_skill(&root_a, "local-x", "nsfw");
        write_skill(&root_b, "local-x", "nsfw-pure");
        let mut store = empty_store();
        ingest_root(&mut store, &root_a, "hatch", "test", "2026-12-18");
        let report = reconcile(
            &mut store,
            &[
                ("hatch".to_string(), root_a),
                ("primo-home".to_string(), root_b),
            ],
            "2026-12-18",
        );
        assert_eq!(
            report["label_disagreements"].as_array().map(Vec::len),
            Some(1)
        );
        assert_eq!(report["label_disagreements"][0]["name"], json!("local-x"));
        // The store keeps its own label; the disagreement is
        // reported, never silently resolved.
        assert_eq!(store["records"]["local-x"]["content_label"], json!("nsfw"));
    }

    #[test]
    fn plugin_scaffold_and_card_validate() {
        let out = temp_dir("plugin");
        for target in PLUGIN_TARGETS {
            let report = scaffold_plugin(&out, "local-plug", target).expect("scaffold");
            assert_eq!(report["target"], json!(target));
        }
        let mut store = empty_store();
        register_plugin(
            &mut store,
            "local-plug",
            "nsfw",
            &["claude-code".to_string()],
            "2026-12-18",
        )
        .expect("register plugin");
        let card = build_plugin_card(&store["records"]["local-plug"]);
        assert!(validate_plugin_card(&card).is_empty());
        let err = register_plugin(&mut store, "sfw-plug", "sfw", &[], "2026-12-18")
            .expect_err("sfw plugin must be refused");
        assert!(err.contains("cross-label-ingest-refused"), "{err}");
    }
}
