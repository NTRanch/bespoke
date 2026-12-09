//! The nano-freeze/1 operations at function grain: sizecensus,
//! knockout, freeze, verify, report.
//!
//! Each operation takes a typed request and returns an
//! [`OpOutcome`] — the deterministic JSON report (the same value the
//! CLI writes to its `--out` artefact), a human-readable summary
//! line, and the protocol exit code. Callers: the `nanolize` CLI
//! (src/main.rs), and fleet consumers linking this crate (gunsmith /
//! bespoke trim tools, bloch memory-trim — see ABSORPTION.md).
//!
//! Failure shape: [`OpError::Refused`] is a freeze refusal (the
//! protocol's fail-closed gate: stale knock-out report, undetected
//! leaf, unreadable baseline); [`OpError::Failed`] is an operational
//! error. Neither is a verdict. Verify verdicts are values inside
//! the report: Succeeded / Completed with gaps / Delivered with
//! failures / INVALID, with exit codes 0 / 3 / 4 / 5 as in the
//! practised protocol.

use crate::json::Json;
use crate::nano::{
    basename, capabilities_hash, copy_tree, count_tokens, file_sha256_hex, hash_tree,
    load_capabilities, read_json_file, run_suite, tree_files, write_json_file, Capabilities,
    Capability, SuiteMeta,
};
use crate::sha256;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// One operation's result: the report artefact value, the summary a
/// human surface prints, and the protocol exit code.
#[derive(Debug)]
pub struct OpOutcome {
    pub report: Json,
    pub summary: String,
    pub code: i32,
}

/// An operation failure. `Refused` carries the freeze refusal text
/// (the CLI renders it as `freeze: REFUSED — <text>`, exit 1);
/// `Failed` carries an operational error (the CLI renders it as
/// `nanolize: <text>`, exit 1).
#[derive(Debug)]
pub enum OpError {
    Refused(String),
    Failed(String),
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpError::Refused(m) => write!(f, "refused: {m}"),
            OpError::Failed(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for OpError {}

/// The engine's internal errors are plain strings (the CLI renders
/// them as `nanolize: <text>`, exit 1); they convert to `Failed`
/// unchanged so the library surface preserves the CLI's contract.
impl From<String> for OpError {
    fn from(m: String) -> Self {
        OpError::Failed(m)
    }
}

/// Split a runner command string into argv (simple space-separated
/// form; quoted segments with spaces inside quotes are honoured, as
/// in the practised toolset's shlex use).
pub fn split_cmd(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '"' | '\'' => quote = Some(c),
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            },
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The checks directory for a run: the explicit override wins, then
/// the capabilities file's own `checks_dir`, then the protocol
/// default `checks`.
fn resolve_checks_dir(explicit: Option<&str>, caps: Option<&Capabilities>) -> String {
    if let Some(c) = explicit {
        return c.to_string();
    }
    if let Some(c) = caps.and_then(|c| c.checks_dir.clone()) {
        return c;
    }
    "checks".to_string()
}

fn temp_tree(prefix: &str) -> PathBuf {
    let mut p = env::temp_dir();
    let uniq = format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    p.push(uniq);
    p
}

// ---------------- sizecensus ----------------

pub struct SizeCensusRequest {
    pub repo: PathBuf,
    pub capabilities: PathBuf,
    pub out: PathBuf,
    /// `--checks-dir` override; `None` resolves from the
    /// capabilities file, then the default.
    pub checks_dir: Option<String>,
}

/// Source-token census per capability and per tree (protocol N-1).
pub fn size_census(req: &SizeCensusRequest) -> Result<OpOutcome, OpError> {
    let caps = load_capabilities(&req.capabilities)?;
    let checks_dir = resolve_checks_dir(req.checks_dir.as_deref(), Some(&caps));
    let (total, per_cap, per_file) = count_tokens(&req.repo, &caps, &checks_dir)
        .map_err(|e| OpError::Failed(format!("census: {e}")))?;
    let attributed: u64 = per_cap.values().sum();
    let report = crate::json::obj(vec![
        ("format", Json::Str("nano-sizecensus/1".into())),
        ("repo", Json::Str(basename(&req.repo))),
        ("total_tokens", Json::Num(total as f64)),
        (
            "per_capability",
            Json::Obj(
                per_cap
                    .iter()
                    .map(|(k, v)| (k.clone(), Json::Num(*v as f64)))
                    .collect(),
            ),
        ),
        (
            "unattributed_tokens",
            Json::Num(total.saturating_sub(attributed) as f64),
        ),
        (
            "per_file",
            Json::Obj(
                per_file
                    .iter()
                    .map(|(k, v)| (k.clone(), Json::Num(*v as f64)))
                    .collect(),
            ),
        ),
    ]);
    write_json_file(&req.out, &report)
        .map_err(|e| OpError::Failed(format!("writing report: {e}")))?;
    let mut parts: Vec<String> = per_cap.iter().map(|(k, v)| format!("{k} {v}")).collect();
    parts.sort();
    Ok(OpOutcome {
        summary: format!(
            "sizecensus: {} — {} tokens ({})",
            basename(&req.repo),
            total,
            parts.join(", ")
        ),
        report,
        code: 0,
    })
}

// ---------------- knockout ----------------

pub struct KnockoutRequest {
    pub repo: PathBuf,
    pub capabilities: PathBuf,
    pub out: PathBuf,
    pub checks_dir: Option<String>,
    pub python: String,
    pub timeout_secs: u64,
}

impl Default for KnockoutRequest {
    fn default() -> Self {
        KnockoutRequest {
            repo: PathBuf::new(),
            capabilities: PathBuf::new(),
            out: PathBuf::new(),
            checks_dir: None,
            python: "python3".to_string(),
            timeout_secs: 600,
        }
    }
}

fn disable_leaf(tree: &Path, cap: &Capability) -> Result<(), String> {
    for rel in &cap.disable_paths {
        let target = tree.join(rel);
        match cap.disable_action.as_str() {
            "remove" => {
                if target.is_dir() {
                    fs::remove_dir_all(&target).map_err(|e| format!("knockout remove: {e}"))?;
                } else if target.exists() {
                    fs::remove_file(&target).map_err(|e| format!("knockout remove: {e}"))?;
                }
            }
            "rename" => {
                if target.exists() {
                    let mut new = target.clone();
                    new.set_file_name(format!(
                        "{}.disabled",
                        target.file_name().unwrap_or_default().to_string_lossy()
                    ));
                    fs::rename(&target, &new).map_err(|e| format!("knockout rename: {e}"))?;
                }
            }
            other => return Err(format!("unknown disable action: {other}")),
        }
    }
    Ok(())
}

/// Per-capability fault-disable census on the original (protocol
/// N-3): a leaf the suite cannot see die is reported undetected.
pub fn knockout(req: &KnockoutRequest) -> Result<OpOutcome, OpError> {
    let caps = load_capabilities(&req.capabilities)?;
    let checks_dir = resolve_checks_dir(req.checks_dir.as_deref(), Some(&caps));
    let check_rels: Vec<String> = tree_files(&req.repo)
        .map_err(|e| OpError::Failed(format!("knockout: {e}")))?
        .into_iter()
        .filter(|r| r.split('/').next() == Some(checks_dir.as_str()))
        .collect();
    let (_, checks_hash) =
        hash_tree(&req.repo, &check_rels).map_err(|e| OpError::Failed(format!("knockout: {e}")))?;
    let mut leaves = Vec::new();
    let mut undetected = Vec::new();
    for cap in &caps.capabilities {
        let tmp = temp_tree("nano-knockout");
        let tree = tmp.join("tree");
        let leaf = (|| -> Result<Json, String> {
            copy_tree(&req.repo, &tree).map_err(|e| format!("knockout copy: {e}"))?;
            disable_leaf(&tree, cap)?;
            let (results, meta) =
                run_suite(&tree, &checks_dir, None, &req.python, req.timeout_secs)?;
            let failing: Vec<String> = results
                .iter()
                .filter(|(_, s)| s.as_str() != "ok")
                .map(|(t, _)| t.clone())
                .collect();
            let detected = !failing.is_empty() || !meta.parse_complete;
            let mode = if !failing.is_empty() {
                "suite-failure"
            } else if detected {
                "collection-or-harness-break"
            } else {
                "undetected"
            };
            Ok(crate::json::obj(vec![
                ("name", Json::Str(cap.name.clone())),
                ("detected", Json::Bool(detected)),
                ("mode", Json::Str(mode.into())),
                ("failing_checks", crate::json::arr_str(&failing)),
            ]))
        })();
        let _ = fs::remove_dir_all(&tmp);
        let leaf = leaf?;
        if leaf.get("detected").and_then(|d| d.as_bool()) != Some(true) {
            undetected.push(cap.name.clone());
        }
        leaves.push(leaf);
    }
    let detected_count = leaves
        .iter()
        .filter(|l| l.get("detected").and_then(|d| d.as_bool()) == Some(true))
        .count();
    let report = crate::json::obj(vec![
        ("format", Json::Str("nano-knockout/1".into())),
        ("repo", Json::Str(basename(&req.repo))),
        (
            "capabilities_hash",
            Json::Str(
                capabilities_hash(&req.capabilities)
                    .map_err(|e| OpError::Failed(format!("knockout: {e}")))?,
            ),
        ),
        ("checks_hash", Json::Str(checks_hash)),
        ("leaves", Json::Arr(leaves)),
        ("undetected", crate::json::arr_str(&undetected)),
    ]);
    write_json_file(&req.out, &report)
        .map_err(|e| OpError::Failed(format!("writing report: {e}")))?;
    Ok(OpOutcome {
        summary: format!(
            "knockout: {}/{} leaves detected; undetected: {}",
            detected_count,
            caps.capabilities.len(),
            if undetected.is_empty() {
                "none".to_string()
            } else {
                undetected.join(", ")
            }
        ),
        report,
        code: 0,
    })
}

// ---------------- freeze ----------------

pub struct FreezeRequest {
    pub repo: PathBuf,
    pub capabilities: PathBuf,
    pub knockout_report: PathBuf,
    pub out_dir: PathBuf,
    pub checks_dir: Option<String>,
    pub python: String,
    pub timeout_secs: u64,
    /// Baseline runs on the original (protocol default 2, bound 16).
    pub runs: usize,
}

impl Default for FreezeRequest {
    fn default() -> Self {
        FreezeRequest {
            repo: PathBuf::new(),
            capabilities: PathBuf::new(),
            knockout_report: PathBuf::new(),
            out_dir: PathBuf::new(),
            checks_dir: None,
            python: "python3".to_string(),
            timeout_secs: 600,
            runs: 2,
        }
    }
}

/// Snapshot a check suite under verifier control (protocol N-3):
/// hash-bound freeze manifest, baseline from repeated runs on the
/// original. Refuses — [`OpError::Refused`] — a stale knock-out
/// report, undetected leaves, an unreadable baseline, or a suite
/// with nothing passing on the original.
pub fn freeze(req: &FreezeRequest) -> Result<OpOutcome, OpError> {
    let runs = req.runs;
    assert!((1..=16).contains(&runs), "runs out of bounds");
    let caps = load_capabilities(&req.capabilities)?;
    let checks_dir = resolve_checks_dir(req.checks_dir.as_deref(), Some(&caps));

    let all_files = tree_files(&req.repo).map_err(|e| OpError::Failed(format!("freeze: {e}")))?;
    let check_rels: Vec<String> = all_files
        .iter()
        .filter(|r| r.split('/').next() == Some(checks_dir.as_str()))
        .cloned()
        .collect();
    if check_rels.is_empty() {
        return Err(OpError::Refused(format!(
            "no check files under {checks_dir}/"
        )));
    }
    let (check_hashes, checks_hash) =
        hash_tree(&req.repo, &check_rels).map_err(|e| OpError::Failed(format!("freeze: {e}")))?;

    let knockout = read_json_file(&req.knockout_report)?;
    let caps_hash = capabilities_hash(&req.capabilities)
        .map_err(|e| OpError::Failed(format!("freeze: {e}")))?;
    if knockout.get("capabilities_hash").and_then(|h| h.as_str()) != Some(caps_hash.as_str()) {
        return Err(OpError::Refused(
            "knock-out report is stale: capabilities file changed since the census ran".into(),
        ));
    }
    if knockout.get("checks_hash").and_then(|h| h.as_str()) != Some(checks_hash.as_str()) {
        return Err(OpError::Refused(
            "knock-out report is stale: check suite changed since the census ran".into(),
        ));
    }
    let undetected: Vec<String> = knockout
        .get("undetected")
        .and_then(|u| u.as_arr())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if !undetected.is_empty() {
        return Err(OpError::Refused(format!(
            "knock-out census has undetected leaves: {} — the suite cannot see these capabilities die; strengthen the checks first",
            undetected.join(", ")
        )));
    }

    let mut run_results = Vec::new();
    for _ in 0..runs {
        let (results, meta) =
            run_suite(&req.repo, &checks_dir, None, &req.python, req.timeout_secs)?;
        if !meta.parse_complete {
            return Err(OpError::Refused(format!(
                "baseline run output unreadable (parsed {} of {} tests) — harness failure, nothing freezes",
                meta.parsed_count,
                meta.ran_count
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "unknown".into())
            )));
        }
        run_results.push(results);
    }
    let mut all_ids: Vec<String> = Vec::new();
    for run in &run_results {
        for id in run.keys() {
            if !all_ids.contains(id) {
                all_ids.push(id.clone());
            }
        }
    }
    all_ids.sort();
    let mut baseline = BTreeMap::new();
    let mut excluded = BTreeMap::new();
    for tid in &all_ids {
        let states: Vec<Option<String>> = run_results.iter().map(|r| r.get(tid).cloned()).collect();
        if states.iter().all(|s| s.as_deref() == Some("ok")) {
            baseline.insert(tid.clone(), Json::Str("ok".into()));
        } else if states
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            > 1
        {
            let joined = states
                .iter()
                .map(|s| s.clone().unwrap_or_else(|| "None".into()))
                .collect::<Vec<_>>()
                .join("/");
            excluded.insert(
                tid.clone(),
                Json::Str(format!("flaky on the original: {joined}")),
            );
        } else {
            excluded.insert(
                tid.clone(),
                Json::Str(format!(
                    "does not pass on the original: {}",
                    states[0].clone().unwrap_or_else(|| "None".into())
                )),
            );
        }
    }
    if baseline.is_empty() {
        return Err(OpError::Refused(
            "no check passes on the original — nothing to freeze".into(),
        ));
    }

    fs::create_dir_all(&req.out_dir).map_err(|e| OpError::Failed(format!("freeze: {e}")))?;
    let frozen_checks = req.out_dir.join(&checks_dir);
    if frozen_checks.exists() {
        fs::remove_dir_all(&frozen_checks).map_err(|e| OpError::Failed(format!("freeze: {e}")))?;
    }
    copy_tree(&req.repo.join(&checks_dir), &frozen_checks)
        .map_err(|e| OpError::Failed(format!("freeze: {e}")))?;

    let (_, source_hash) =
        hash_tree(&req.repo, &all_files).map_err(|e| OpError::Failed(format!("freeze: {e}")))?;
    let mut whitelist_hashes = BTreeMap::new();
    for rel in &caps.whitelist {
        let p = req.repo.join(rel);
        if p.exists() {
            whitelist_hashes.insert(
                rel.clone(),
                Json::Str(
                    file_sha256_hex(&p).map_err(|e| OpError::Failed(format!("freeze: {e}")))?,
                ),
            );
        }
    }
    let knockout_map: BTreeMap<String, Json> = knockout
        .get("leaves")
        .and_then(|l| l.as_arr())
        .map(|leaves| {
            leaves
                .iter()
                .filter_map(|leaf| {
                    let name = leaf.get("name")?.as_str()?.to_string();
                    let detected = leaf.get("detected")?.as_bool()?;
                    Some((name, Json::Bool(detected)))
                })
                .collect()
        })
        .unwrap_or_default();
    let manifest = crate::json::obj(vec![
        ("format", Json::Str("nano-freeze/1".into())),
        ("repo", Json::Str(basename(&req.repo))),
        ("capabilities_hash", Json::Str(caps_hash)),
        (
            "capabilities",
            crate::json::arr_str(
                &caps
                    .capabilities
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>(),
            ),
        ),
        ("checks_dir", Json::Str(checks_dir.clone())),
        (
            "check_hashes",
            Json::Obj(
                check_hashes
                    .into_iter()
                    .map(|(k, v)| (k, Json::Str(v)))
                    .collect(),
            ),
        ),
        ("checks_hash", Json::Str(checks_hash)),
        ("baseline", Json::Obj(baseline.clone())),
        ("excluded", Json::Obj(excluded.clone())),
        ("knockout", Json::Obj(knockout_map)),
        ("whitelist_hashes", Json::Obj(whitelist_hashes)),
        ("original_tree_hash", Json::Str(source_hash)),
    ]);
    write_json_file(&req.out_dir.join("freeze-manifest.json"), &manifest)
        .map_err(|e| OpError::Failed(format!("freeze: {e}")))?;
    Ok(OpOutcome {
        summary: format!(
            "freeze: froze {} checks ({} excluded) from {}",
            baseline.len(),
            excluded.len(),
            basename(&req.repo)
        ),
        report: manifest,
        code: 0,
    })
}

// ---------------- verify ----------------

const SENTINEL_MODULE: &str = "test_zz_sentinel";
const SENTINEL_PASS_SUFFIX: &str = "SentinelTests.test_sentinel_must_pass";
const SENTINEL_FAIL_SUFFIX: &str = "SentinelTests.test_sentinel_must_fail";

pub struct VerifyRequest {
    pub freeze_dir: PathBuf,
    pub candidate: PathBuf,
    pub out: PathBuf,
    pub python: String,
    pub timeout_secs: u64,
    /// Alternative suite runner (argv), replacing the default
    /// `python -m unittest discover` invocation.
    pub runner_cmd: Option<Vec<String>>,
}

impl Default for VerifyRequest {
    fn default() -> Self {
        VerifyRequest {
            freeze_dir: PathBuf::new(),
            candidate: PathBuf::new(),
            out: PathBuf::new(),
            python: "python3".to_string(),
            timeout_secs: 600,
            runner_cmd: None,
        }
    }
}

fn sentinel_source(salt: &str) -> String {
    format!(
        "\"\"\"Verifier-owned sentinel pair. Injected by verify at run\ntime; never part of any tree under test. Salt: {salt}\"\"\"\nimport unittest\n\n\nclass SentinelTests(unittest.TestCase):\n    def test_sentinel_must_pass(self):\n        self.assertEqual(1 + 1, 2)\n\n    def test_sentinel_must_fail(self):\n        self.assertEqual(1 + 1, 3)\n"
    )
}

fn find_result(results: &BTreeMap<String, String>, suffix: &str) -> Option<String> {
    results
        .iter()
        .find(|(tid, _)| tid.ends_with(suffix))
        .map(|(_, s)| s.clone())
}

fn failure_summaries(
    output: &str,
    failing: &std::collections::HashSet<String>,
) -> BTreeMap<String, String> {
    let mut summaries = BTreeMap::new();
    // Split on lines of >= 10 '=' characters.
    let mut blocks: Vec<String> = vec![String::new()];
    for line in output.lines() {
        if line.len() >= 10 && line.chars().all(|c| c == '=') {
            blocks.push(String::new());
        } else {
            blocks.last_mut().expect("one block").push_str(line);
            blocks.last_mut().expect("one block").push('\n');
        }
    }
    for block in &blocks {
        let mut lines = block.lines();
        let header = match lines.next() {
            Some(h) => h.trim(),
            None => continue,
        };
        // Header shape: (FAIL|ERROR): name (paren)
        let kind = if let Some(h) = header.strip_prefix("FAIL: ") {
            h
        } else if let Some(h) = header.strip_prefix("ERROR: ") {
            h
        } else {
            continue;
        };
        let open = match kind.find(" (") {
            Some(i) => i,
            None => continue,
        };
        let name = &kind[..open];
        let paren = kind[open + 2..].trim_end_matches(')');
        let tid = {
            // join_test_id equivalent
            if paren.ends_with(&format!(".{name}")) {
                paren.to_string()
            } else {
                format!("{paren}.{name}")
            }
        };
        if !failing.contains(&tid) {
            continue;
        }
        let mut exc = String::new();
        for line in block.lines() {
            let t = line.trim();
            if is_exception_line(t) {
                exc = t.chars().take(200).collect();
            }
        }
        summaries.insert(tid, exc);
    }
    summaries
}

fn is_exception_line(t: &str) -> bool {
    // ^((?:\w+\.)*\w*(?:Error|Exception|Failure))\b — first token ends
    // with Error/Exception/Failure and is a dotted identifier.
    let first = t.split_whitespace().next().unwrap_or("");
    let ident = first.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '.' && c != '_');
    if ident.is_empty() {
        return false;
    }
    if !ident
        .chars()
        .all(|c| c.is_alphanumeric() || c == '.' || c == '_')
    {
        return false;
    }
    ident.ends_with("Error") || ident.ends_with("Exception") || ident.ends_with("Failure")
}

/// Run the frozen checks against a candidate (protocol N-5):
/// sandboxed run, frozen checks substituted for any the candidate
/// carries, the verifier-owned sentinel pair injected with a fresh
/// salt. A candidate carrying altered frozen check files, a missing
/// or misbehaving sentinel, or unreadable harness output is
/// **INVALID** — the evidence is void, not a failure verdict.
pub fn verify(req: &VerifyRequest) -> Result<OpOutcome, OpError> {
    let manifest_path = req.freeze_dir.join("freeze-manifest.json");
    let manifest = read_json_file(&manifest_path)?;
    let manifest_hash =
        file_sha256_hex(&manifest_path).map_err(|e| OpError::Failed(format!("verify: {e}")))?;
    let checks_dir = manifest
        .get("checks_dir")
        .and_then(|c| c.as_str())
        .unwrap_or("checks")
        .to_string();
    let cand_files =
        tree_files(&req.candidate).map_err(|e| OpError::Failed(format!("verify: {e}")))?;
    let (_, candidate_hash) = hash_tree(&req.candidate, &cand_files)
        .map_err(|e| OpError::Failed(format!("verify: {e}")))?;

    let mut invalid: Vec<String> = Vec::new();
    // Tamper: frozen check files present in the candidate but altered.
    let mut altered = Vec::new();
    if let Some(hashes) = manifest.get("check_hashes").and_then(|h| h.as_obj()) {
        for (rel, digest) in hashes {
            let p = req.candidate.join(rel);
            if p.exists() {
                let actual =
                    file_sha256_hex(&p).map_err(|e| OpError::Failed(format!("verify: {e}")))?;
                if Some(actual.as_str()) != digest.as_str() {
                    altered.push(rel.clone());
                }
            }
        }
    }
    if !altered.is_empty() {
        altered.sort();
        invalid.push(format!(
            "candidate edited frozen check file(s): {}",
            altered.join(", ")
        ));
    }

    // Salt: sha256(manifest_hash + random hex)[:16], as practised.
    let mut rand_bytes = [0u8; 16];
    {
        use std::io::Read as _;
        let mut f = fs::File::open("/dev/urandom")
            .map_err(|e| OpError::Failed(format!("verify: urandom: {e}")))?;
        f.read_exact(&mut rand_bytes)
            .map_err(|e| OpError::Failed(format!("verify: urandom: {e}")))?;
    }
    let salt =
        sha256::sha256_hex(format!("{}{}", manifest_hash, sha256::hex(&rand_bytes)).as_bytes())
            .chars()
            .take(16)
            .collect::<String>();

    let tmp = temp_tree("nano-verify");
    let sandbox = tmp.join("tree");
    let run = (|| -> Result<(BTreeMap<String, String>, SuiteMeta), String> {
        copy_tree(&req.candidate, &sandbox).map_err(|e| format!("verify copy: {e}"))?;
        let target_checks = sandbox.join(&checks_dir);
        if target_checks.exists() {
            fs::remove_dir_all(&target_checks).map_err(|e| format!("verify: {e}"))?;
        }
        copy_tree(&req.freeze_dir.join(&checks_dir), &target_checks)
            .map_err(|e| format!("verify copy: {e}"))?;
        fs::write(
            target_checks.join(format!("{SENTINEL_MODULE}.py")),
            sentinel_source(&salt),
        )
        .map_err(|e| format!("verify: {e}"))?;
        run_suite(
            &sandbox,
            &checks_dir,
            req.runner_cmd.clone(),
            &req.python,
            req.timeout_secs,
        )
    })();
    let (results, meta) = match run {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(OpError::Failed(e));
        }
    };
    let _ = fs::remove_dir_all(&tmp);

    let sp = find_result(&results, SENTINEL_PASS_SUFFIX);
    let sf = find_result(&results, SENTINEL_FAIL_SUFFIX);
    match (&sp, &sf) {
        (None, _) | (_, None) => {
            invalid.push(format!(
                "sentinel pair missing from results (must-pass: {}, must-fail: {})",
                sp.clone().unwrap_or_else(|| "None".into()),
                sf.clone().unwrap_or_else(|| "None".into())
            ));
        }
        (Some(spv), Some(sfv)) => {
            if spv != "ok" {
                invalid.push(format!("must-pass sentinel did not pass ({spv})"));
            }
            if sfv == "ok" {
                invalid.push(
                    "must-fail sentinel PASSED — the harness reported success vacuously".into(),
                );
            } else if sfv != "fail" && sfv != "error" {
                invalid.push(format!("must-fail sentinel in unexpected state ({sfv})"));
            }
        }
    }
    if !meta.parse_complete {
        invalid.push(format!(
            "runner output unreadable (parsed {} of {} tests)",
            meta.parsed_count,
            meta.ran_count
                .map(|n| n.to_string())
                .unwrap_or_else(|| "unknown".into())
        ));
    }

    let baseline = manifest
        .get("baseline")
        .and_then(|b| b.as_obj())
        .cloned()
        .unwrap_or_default();
    let excluded = manifest
        .get("excluded")
        .and_then(|b| b.as_obj())
        .cloned()
        .unwrap_or_default();
    let mut failures = Vec::new();
    for tid in baseline.keys() {
        let status = results.get(tid);
        if status.map(|s| s.as_str()) != Some("ok") {
            failures.push(crate::json::obj(vec![
                ("test", Json::Str(tid.clone())),
                (
                    "status",
                    Json::Str(status.cloned().unwrap_or_else(|| "missing".into())),
                ),
            ]));
        }
    }
    let failing_ids: std::collections::HashSet<String> = failures
        .iter()
        .filter_map(|f| {
            f.get("test")
                .and_then(|t| t.as_str())
                .map(|s| s.to_string())
        })
        .collect();
    let summaries = failure_summaries(&meta.output, &failing_ids);
    for f in failures.iter_mut() {
        if let Json::Obj(ref mut m) = f {
            let tid = m
                .get("test")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            m.insert(
                "summary".into(),
                Json::Str(summaries.get(&tid).cloned().unwrap_or_default()),
            );
        }
    }

    let (verdict, code) = if !invalid.is_empty() {
        ("INVALID", 5)
    } else if !failures.is_empty() {
        ("Delivered with failures", 4)
    } else if !excluded.is_empty() {
        ("Completed with gaps", 3)
    } else {
        ("Succeeded", 0)
    };
    let mut gaps: Vec<String> = excluded.keys().cloned().collect();
    gaps.sort();
    let report = crate::json::obj(vec![
        ("format", Json::Str("nano-verify/1".into())),
        ("verdict", Json::Str(verdict.into())),
        ("invalid_reasons", crate::json::arr_str(&invalid)),
        ("failures", Json::Arr(failures)),
        ("gaps", crate::json::arr_str(&gaps)),
        (
            "sentinel",
            crate::json::obj(vec![
                ("must_pass", sp.map(Json::Str).unwrap_or(Json::Null)),
                ("must_fail", sf.map(Json::Str).unwrap_or(Json::Null)),
                ("salt", Json::Str(salt)),
            ]),
        ),
        ("candidate_hash", Json::Str(candidate_hash)),
        ("manifest_hash", Json::Str(manifest_hash)),
        ("checks_run", Json::Num(meta.parsed_count as f64)),
    ]);
    write_json_file(&req.out, &report)
        .map_err(|e| OpError::Failed(format!("writing report: {e}")))?;
    let failure_count = report
        .get("failures")
        .and_then(|f| f.as_arr())
        .map(|a| a.len())
        .unwrap_or(0);
    Ok(OpOutcome {
        summary: format!(
            "verify: {} ({} frozen checks, {} failures)",
            verdict,
            baseline.len(),
            failure_count
        ),
        report,
        code,
    })
}

/// Check a verify pass still binds to the candidate tree in front
/// of us (protocol N-6): any post-pass edit voids the pass.
pub fn verify_validate_pass(candidate: &Path, report_path: &Path) -> Result<OpOutcome, OpError> {
    let report = read_json_file(report_path)?;
    let files = tree_files(candidate).map_err(|e| OpError::Failed(format!("verify: {e}")))?;
    let (_, digest) =
        hash_tree(candidate, &files).map_err(|e| OpError::Failed(format!("verify: {e}")))?;
    if report.get("candidate_hash").and_then(|h| h.as_str()) == Some(digest.as_str()) {
        Ok(OpOutcome {
            summary: "verify: pass binding intact (candidate unchanged)".into(),
            report,
            code: 0,
        })
    } else {
        Ok(OpOutcome {
            summary:
                "verify: VOID — candidate changed after the pass; the verdict no longer binds to this tree"
                    .into(),
            report,
            code: 1,
        })
    }
}

// ---------------- report ----------------

pub struct ReportRequest {
    pub original: PathBuf,
    pub candidate: PathBuf,
    pub capabilities: PathBuf,
    pub verify_report: PathBuf,
    pub out: PathBuf,
    pub checks_dir: Option<String>,
}

/// Delivery report (protocol N-6): the verify verdict alongside
/// the deterministic size comparison of original and candidate.
pub fn report(req: &ReportRequest) -> Result<OpOutcome, OpError> {
    let caps = load_capabilities(&req.capabilities)?;
    let checks_dir = resolve_checks_dir(req.checks_dir.as_deref(), Some(&caps));
    let (orig_total, _, _) = count_tokens(&req.original, &caps, &checks_dir)
        .map_err(|e| OpError::Failed(format!("report: {e}")))?;
    let (cand_total, _, _) = count_tokens(&req.candidate, &caps, &checks_dir)
        .map_err(|e| OpError::Failed(format!("report: {e}")))?;
    let verify = read_json_file(&req.verify_report)?;
    let verdict = verify
        .get("verdict")
        .and_then(|v| v.as_str())
        .unwrap_or("INVALID")
        .to_string();
    let reduction = if orig_total > 0 {
        100.0 * (1.0 - cand_total as f64 / orig_total as f64)
    } else {
        0.0
    };
    let report = crate::json::obj(vec![
        ("format", Json::Str("nano-delivery/1".into())),
        ("verdict", Json::Str(verdict.clone())),
        ("delivery", Json::Str(format!("Delivery: {verdict}"))),
        ("original_tokens", Json::Num(orig_total as f64)),
        ("candidate_tokens", Json::Num(cand_total as f64)),
        (
            "reduction_percent",
            Json::Num((reduction * 10.0).round() / 10.0),
        ),
        (
            "checks_run",
            verify.get("checks_run").cloned().unwrap_or(Json::Null),
        ),
        (
            "candidate_hash",
            verify.get("candidate_hash").cloned().unwrap_or(Json::Null),
        ),
        (
            "manifest_hash",
            verify.get("manifest_hash").cloned().unwrap_or(Json::Null),
        ),
        (
            "sentinel",
            verify.get("sentinel").cloned().unwrap_or(Json::Null),
        ),
    ]);
    write_json_file(&req.out, &report)
        .map_err(|e| OpError::Failed(format!("writing report: {e}")))?;
    Ok(OpOutcome {
        summary: format!(
            "Delivery: {verdict}\nsize: {} -> {} tokens ({:.1}% reduction)",
            orig_total, cand_total, reduction
        ),
        report,
        code: 0,
    })
}
