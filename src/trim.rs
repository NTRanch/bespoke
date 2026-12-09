//! The trim surface: `skill_trim` and `tree_trim`, bespoke's
//! parity implementation of the gunsmith v1.1 trim spec
//! (TRIM-SPEC-v1.1) over the absorbed `nanolize` library crate.
//!
//! Pipeline, per the spec: **census → freeze-proposal → trim →
//! verify.** Bespoke links the crate and calls
//! `nanolize::ops::{size_census, knockout, freeze, verify,
//! verify_validate_pass, report}` at function grain. There is
//! no nanolize server and bespoke never calls gunsmith.
//!
//! Fail-closed law, carried in full: a leaf no eval detects
//! blocks the freeze — the crate's refusal is surfaced
//! verbatim (BSP-TRIM-REFUSED), never routed around. A skill
//! with thin eval coverage is *untrimmable until evals are
//! written*; that is the correct outcome.
//!
//! Vocabulary discipline: skill trim verdicts are reported in
//! skill-trust confidence vocabulary ("verified (eval-grade)")
//! alongside the protocol's own verdict words, never in
//! language that claims code-grade certainty. `tree_trim`
//! speaks the protocol's vocabulary where the tree carries its
//! own `checks/` suite, and the eval-grade vocabulary where it
//! does not.
//!
//! State: bespoke's own trim-state.json under its state dir —
//! per-tree records (stage, verdict, candidate hash, freeze
//! manifest, dates). No trim, freeze, or eval artefact crosses
//! Bloch's line in either direction.
//!
//! Gate: every run passes `crate::trimgate::decide` first —
//! the tree must canonicalise under an operator-declared
//! root, path arguments must be plain paths, and the checks
//! directory must stay inside the tree (audit E-1 / P-13,
//! cured 2026-12-09). A refusal is returned before any stage
//! runs, so a refused tree's suite is never executed.
//!
//! Divergence note (named): gunsmith v1.1's trim surface has
//! not landed yet — the spec is paper and gunsmith v1.0 ships
//! the six manager tools only. Bespoke implements to the spec;
//! the side-by-side parity check against gunsmith's landed
//! v1.1 trim is a named follow-on, recorded in bespoke's build
//! record.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use nanolize::nano::write_json_file;
use nanolize::ops as nops;

use crate::Config;
use crate::ops::{Failure, OpResult};
use crate::skills;

const TRIM_TIMEOUT_SECS: u64 = 600;

/// One trim workspace per tree, under the state dir.
fn workspace_for(cfg: &Config, tree: &Path) -> PathBuf {
    let slug = tree
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "tree".to_string());
    cfg.state_dir.join("trim").join(slug)
}

fn state_path(cfg: &Config) -> PathBuf {
    cfg.state_dir.join("trim-state.json")
}

/// All trim records (empty when no state file exists yet).
pub fn load_records(cfg: &Config) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(state_path(cfg)) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    value
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn save_record(cfg: &Config, mut record: Value) -> Result<(), Failure> {
    let mut records = load_records(cfg);
    let key = record
        .get("tree")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    record["date"] = json!(crate::today());
    records.retain(|r| r.get("tree").and_then(Value::as_str) != Some(key.as_str()));
    records.push(record);
    let path = state_path(cfg);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| Failure::domain("BSP-IO", format!("mkdir state: {e}")))?;
    }
    let text = serde_json::to_string_pretty(&json!({"records": records}))
        .map_err(|e| Failure::domain("BSP-IO", format!("serialize state: {e}")))?;
    std::fs::write(&path, format!("{text}\n"))
        .map_err(|e| Failure::domain("BSP-IO", format!("write state: {e}")))
}

/// The recorded trim state for one tree, with the pass-voided
/// check applied: a trimmed tree whose candidate changed after
/// its pass reports `pass-voided`, never the stale verdict.
pub fn trim_state_for(cfg: &Config, tree: &Path) -> Value {
    let key = tree.display().to_string();
    let Some(record) = load_records(cfg)
        .into_iter()
        .find(|r| r.get("tree").and_then(Value::as_str) == Some(key.as_str()))
    else {
        return json!({"state": "never-trimmed"});
    };
    let mut state = record
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("never-trimmed")
        .to_string();
    if state == "trimmed-with-verdict"
        && let (Some(candidate), Some(report)) = (
            record.get("candidate").and_then(Value::as_str),
            record.get("verify_report").and_then(Value::as_str),
        )
    {
        match nops::verify_validate_pass(Path::new(candidate), Path::new(report)) {
            Ok(outcome) if outcome.code == 0 => {}
            _ => state = "pass-voided".to_string(),
        }
    }
    let mut out = record.clone();
    out["state"] = json!(state);
    out
}

/// Persist a nanolize report artefact and read it back as a
/// serde value (the artefact file is the deterministic JSON
/// the crate produces; the read-back is the same bytes).
fn persist_report(outcome: &nops::OpOutcome, path: &Path) -> Result<Value, Failure> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| Failure::domain("BSP-IO", format!("mkdir workspace: {e}")))?;
    }
    write_json_file(path, &outcome.report)
        .map_err(|e| Failure::domain("BSP-TRIM-FAILED", format!("write report: {e}")))?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| Failure::domain("BSP-IO", format!("read report: {e}")))?;
    serde_json::from_str(&text)
        .map_err(|e| Failure::domain("BSP-TRIM-FAILED", format!("report not JSON: {e}")))
}

fn map_op_error(e: nops::OpError) -> Failure {
    match e {
        nops::OpError::Refused(text) => Failure::domain("BSP-TRIM-REFUSED", text),
        nops::OpError::Failed(text) => Failure::domain("BSP-TRIM-FAILED", text),
    }
}

/// Draft a capabilities file for a tree from its structure:
/// one leaf per content file (skills) or per top-level entry
/// (trees). The draft is a proposal artefact — a human (or a
/// later freeze-proposal review) owns merging leaves into
/// semantic capabilities.
fn draft_capabilities(tree: &Path, kind: &str) -> Value {
    let mut leaves: Vec<Value> = Vec::new();
    if kind == "skill" {
        let mut files: Vec<String> = Vec::new();
        collect_files(tree, tree, &mut files);
        files.sort();
        for f in files {
            if f.starts_with("checks/") {
                continue;
            }
            let name = f.trim_end_matches(".md").replace(['/', '_'], "-");
            leaves.push(json!({
                "name": name,
                "paths": [f],
                "disable": {"action": "remove", "paths": [f]},
            }));
        }
    } else {
        let mut entries: Vec<String> = Vec::new();
        if let Ok(read) = std::fs::read_dir(tree) {
            for d in read.flatten() {
                let name = d.file_name().to_string_lossy().to_string();
                if name != "checks" {
                    entries.push(name);
                }
            }
        }
        entries.sort();
        for e in entries {
            leaves.push(json!({
                "name": e.replace(['.', '_'], "-"),
                "paths": [e],
                "disable": {"action": "remove", "paths": [e]},
            }));
        }
    }
    json!({"capabilities": leaves, "whitelist": [], "checks_dir": "checks"})
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    if let Ok(read) = std::fs::read_dir(dir) {
        let mut entries: Vec<PathBuf> = read.flatten().map(|d| d.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                collect_files(root, &p, out);
            } else if let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.display().to_string());
            }
        }
    }
}

/// Resolve the capabilities file for a run: the caller's file
/// wins; then the workspace's recorded caps; then (census and
/// propose stages only) a fresh draft.
fn resolve_caps(
    cfg: &Config,
    tree: &Path,
    kind: &str,
    args: &Value,
    allow_draft: bool,
) -> Result<PathBuf, Failure> {
    if let Some(p) = args.get("capabilities").and_then(Value::as_str) {
        return Ok(PathBuf::from(p));
    }
    let ws = workspace_for(cfg, tree);
    let caps_path = ws.join("caps.json");
    if caps_path.exists() {
        return Ok(caps_path);
    }
    if !allow_draft {
        return Err(Failure::domain(
            "BSP-TRIM-NO-CAPS",
            format!(
                "no capabilities file for {} (pass `capabilities` or run the census stage first)",
                tree.display()
            ),
        ));
    }
    std::fs::create_dir_all(&ws)
        .map_err(|e| Failure::domain("BSP-IO", format!("mkdir workspace: {e}")))?;
    let draft = draft_capabilities(tree, kind);
    let text = serde_json::to_string_pretty(&draft)
        .map_err(|e| Failure::domain("BSP-IO", format!("serialize caps: {e}")))?;
    std::fs::write(&caps_path, format!("{text}\n"))
        .map_err(|e| Failure::domain("BSP-IO", format!("write caps: {e}")))?;
    Ok(caps_path)
}

fn run_census(
    cfg: &Config,
    tree: &Path,
    kind: &str,
    args: &Value,
) -> Result<(PathBuf, Value), Failure> {
    let caps = resolve_caps(cfg, tree, kind, args, true)?;
    let ws = workspace_for(cfg, tree);
    let out = ws.join("census.json");
    let outcome = nops::size_census(&nops::SizeCensusRequest {
        repo: tree.to_path_buf(),
        capabilities: caps.clone(),
        out: out.clone(),
        checks_dir: args
            .get("checks_dir")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
    .map_err(map_op_error)?;
    let report = persist_report(&outcome, &out)?;
    Ok((caps, report))
}

/// The shared trim pipeline driver for both tools.
fn trim_run(cfg: &Config, kind: &str, tree: &Path, args: &Value) -> OpResult {
    if !tree.is_dir() {
        return Err(Failure::domain(
            "BSP-TRIM-NO-TREE",
            format!("{} is not a directory", tree.display()),
        ));
    }
    // The gate decides before any stage runs — before the
    // workspace exists and before any nanolize op can reach
    // the suite sink. A refused run has no side effects.
    crate::trimgate::decide(cfg, tree, args)?;
    let stage = args
        .get("stage")
        .and_then(Value::as_str)
        .unwrap_or("census");
    let ws = workspace_for(cfg, tree);
    // The crate writes its own artefacts into the workspace
    // and the freeze dir; both must exist before any op runs
    // (a freeze invoked as the first stage has no census to
    // have created them).
    std::fs::create_dir_all(&ws)
        .map_err(|e| Failure::domain("BSP-IO", format!("mkdir workspace: {e}")))?;
    std::fs::create_dir_all(ws.join("freeze"))
        .map_err(|e| Failure::domain("BSP-IO", format!("mkdir freeze dir: {e}")))?;
    match stage {
        "census" => {
            let (caps, report) = run_census(cfg, tree, kind, args)?;
            save_record(
                cfg,
                json!({
                    "tree": tree.display().to_string(),
                    "kind": kind,
                    "state": "censused",
                    "capabilities": caps.display().to_string(),
                }),
            )?;
            Ok(json!({
                "tree": tree.display().to_string(),
                "kind": kind,
                "stage": "census",
                "workspace": ws.display().to_string(),
                "capabilities": caps.display().to_string(),
                "census": report,
            }))
        }
        "propose" => {
            let (caps, census) = run_census(cfg, tree, kind, args)?;
            // Eval coverage per leaf: does any checks file name
            // the leaf? (Honest coverage: text mention is the
            // weakest form of detection evidence, and the
            // proposal says so; the freeze's knock-out is the
            // real test.)
            let caps_text = std::fs::read_to_string(&caps).unwrap_or_default();
            let caps_json: Value = serde_json::from_str(&caps_text).unwrap_or(json!({}));
            let checks_dir = tree.join(
                args.get("checks_dir")
                    .and_then(Value::as_str)
                    .unwrap_or("checks"),
            );
            let mut checks_text = String::new();
            if checks_dir.is_dir() {
                let mut files = Vec::new();
                collect_files(&checks_dir, &checks_dir, &mut files);
                for f in files {
                    if let Ok(t) = std::fs::read_to_string(checks_dir.join(&f)) {
                        checks_text.push_str(&t);
                    }
                }
            }
            let mut coverage: Vec<Value> = Vec::new();
            let mut blocked: Vec<String> = Vec::new();
            if let Some(leaves) = caps_json.get("capabilities").and_then(Value::as_array) {
                for leaf in leaves {
                    let name = leaf
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let mentioned = !name.is_empty() && checks_text.contains(&name);
                    if !mentioned {
                        blocked.push(name.clone());
                    }
                    coverage.push(json!({
                        "leaf": name,
                        "eval_mentions": mentioned,
                    }));
                }
            }
            let proposal = json!({
                "tree": tree.display().to_string(),
                "kind": kind,
                "capabilities": caps.display().to_string(),
                "census_summary": census.get("summary").cloned().unwrap_or(Value::Null),
                "coverage": coverage,
                "undetected_risk_leaves": blocked,
                "note": "Freeze-proposal: bespoke drafts, a reviewer approves. \
                         Leaves with no eval mention are expected to block the \
                         freeze (fail-closed) until evals are written.",
            });
            let proposal_path = ws.join("freeze-proposal.json");
            let text = serde_json::to_string_pretty(&proposal)
                .map_err(|e| Failure::domain("BSP-IO", format!("serialize proposal: {e}")))?;
            std::fs::write(&proposal_path, format!("{text}\n"))
                .map_err(|e| Failure::domain("BSP-IO", format!("write proposal: {e}")))?;
            save_record(
                cfg,
                json!({
                    "tree": tree.display().to_string(),
                    "kind": kind,
                    "state": "freeze-proposed",
                    "capabilities": caps.display().to_string(),
                }),
            )?;
            Ok(json!({
                "tree": tree.display().to_string(),
                "kind": kind,
                "stage": "propose",
                "proposal": proposal_path.display().to_string(),
                "freeze_proposal": proposal,
            }))
        }
        "freeze" => {
            let caps = resolve_caps(cfg, tree, kind, args, false)?;
            let knockout_out = ws.join("knockout.json");
            let ko = nops::knockout(&nops::KnockoutRequest {
                repo: tree.to_path_buf(),
                capabilities: caps.clone(),
                out: knockout_out.clone(),
                checks_dir: args
                    .get("checks_dir")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                python: "python3".to_string(),
                timeout_secs: TRIM_TIMEOUT_SECS,
            })
            .map_err(map_op_error)?;
            let ko_report = persist_report(&ko, &knockout_out)?;
            let freeze_dir = ws.join("freeze");
            let outcome = nops::freeze(&nops::FreezeRequest {
                repo: tree.to_path_buf(),
                capabilities: caps.clone(),
                knockout_report: knockout_out.clone(),
                out_dir: freeze_dir.clone(),
                checks_dir: args
                    .get("checks_dir")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                python: "python3".to_string(),
                timeout_secs: TRIM_TIMEOUT_SECS,
                runs: 2,
            })
            .map_err(map_op_error)?;
            let freeze_report_path = ws.join("freeze-report.json");
            let freeze_report = persist_report(&outcome, &freeze_report_path)?;
            save_record(
                cfg,
                json!({
                    "tree": tree.display().to_string(),
                    "kind": kind,
                    "state": "frozen",
                    "capabilities": caps.display().to_string(),
                    "freeze_dir": freeze_dir.display().to_string(),
                }),
            )?;
            Ok(json!({
                "tree": tree.display().to_string(),
                "kind": kind,
                "stage": "freeze",
                "knockout": ko_report,
                "freeze_dir": freeze_dir.display().to_string(),
                "freeze_report": freeze_report,
                "summary": outcome.summary,
            }))
        }
        "verify" => {
            let candidate = args
                .get("candidate")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .ok_or_else(|| {
                    Failure::params("stage `verify` requires a `candidate` path".to_string())
                })?;
            let freeze_dir = args
                .get("freeze_dir")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| ws.join("freeze"));
            if !freeze_dir.is_dir() {
                return Err(Failure::domain(
                    "BSP-TRIM-NO-FREEZE",
                    format!(
                        "no freeze at {} (run the freeze stage first)",
                        freeze_dir.display()
                    ),
                ));
            }
            let verify_out = ws.join("verify.json");
            let outcome = nops::verify(&nops::VerifyRequest {
                freeze_dir: freeze_dir.clone(),
                candidate: candidate.clone(),
                out: verify_out.clone(),
                python: "python3".to_string(),
                timeout_secs: TRIM_TIMEOUT_SECS,
                runner_cmd: None,
            })
            .map_err(map_op_error)?;
            let verify_report = persist_report(&outcome, &verify_out)?;
            let verdict = verify_report
                .get("verdict")
                .and_then(Value::as_str)
                .or_else(|| verify_report.get("status").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let candidate_hash = verify_report
                .get("candidate_hash")
                .and_then(Value::as_str)
                .map(str::to_string);
            // Delivery report (size comparison alongside the verdict).
            let caps = resolve_caps(cfg, tree, kind, args, false)?;
            let delivery_out = ws.join("delivery.json");
            let delivery = nops::report(&nops::ReportRequest {
                original: tree.to_path_buf(),
                candidate: candidate.clone(),
                capabilities: caps,
                verify_report: verify_out.clone(),
                out: delivery_out.clone(),
                checks_dir: args
                    .get("checks_dir")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
            .map_err(map_op_error)?;
            let delivery_report = persist_report(&delivery, &delivery_out)?;
            // Vocabulary discipline: skills are always
            // eval-grade; trees are code-grade only when they
            // carry their own checks suite.
            let code_grade = kind == "tree" && tree.join("checks").is_dir();
            let confidence = if code_grade {
                "verified (code-grade suite)"
            } else {
                "verified (eval-grade)"
            };
            save_record(
                cfg,
                json!({
                    "tree": tree.display().to_string(),
                    "kind": kind,
                    "state": "trimmed-with-verdict",
                    "verdict": verdict,
                    "confidence": confidence,
                    "candidate": candidate.display().to_string(),
                    "candidate_hash": candidate_hash,
                    "freeze_dir": freeze_dir.display().to_string(),
                    "verify_report": verify_out.display().to_string(),
                }),
            )?;
            Ok(json!({
                "tree": tree.display().to_string(),
                "kind": kind,
                "stage": "verify",
                "verdict": verdict,
                "confidence": confidence,
                "protocol_code": outcome.code,
                "verify": verify_report,
                "delivery": delivery_report,
            }))
        }
        other => Err(Failure::params(format!(
            "unknown trim stage: {other} (census | propose | freeze | verify)"
        ))),
    }
}

/// skill_trim — the trim pipeline over one skill (by name in
/// bespoke's census, or by path).
pub fn skill_trim(cfg: &Config, args: &Value) -> OpResult {
    let needle = args
        .get("skill")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::params("argument `skill` must be a string".to_string()))?;
    let tree = if Path::new(needle).is_dir() {
        PathBuf::from(needle)
    } else {
        let all = skills::census(cfg);
        let facts = all.iter().find(|s| s.name == needle).ok_or_else(|| {
            Failure::domain(
                "BSP-NO-SUCH-SKILL",
                format!("no skill named {needle} in scope"),
            )
        })?;
        facts
            .path
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| Failure::domain("BSP-IO", "skill path has no parent".to_string()))?
    };
    trim_run(cfg, "skill", &tree, args)
}

/// tree_trim — the same pipeline over an arbitrary path.
pub fn tree_trim(cfg: &Config, args: &Value) -> OpResult {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::params("argument `path` must be a string".to_string()))?;
    trim_run(cfg, "tree", Path::new(path), args)
}
