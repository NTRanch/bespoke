//! The eight operations, shared verbatim by the MCP server,
//! the CLI, and the TUI. Domain failures carry stable `BSP-*`
//! codes as error content; malformed arguments are params
//! failures (surfaced as `-32602` by the server face).
//!
//! Error-code namespace (named divergence from gunsmith's
//! `GUN-*`): bespoke's failures are its own fleet's — `BSP-*`
//! — so a log line names the manager that produced it.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::Config;
use crate::card;
use crate::client;
use crate::fleet::{self, Fleet, InstallState, Member};
use crate::skills;
use crate::trim;

pub const OWN_TOOLS: [&str; 8] = [
    "fleet_census",
    "card_verify",
    "card_regenerate",
    "skill_census",
    "skill_verify",
    "drift_report",
    "skill_trim",
    "tree_trim",
];

const CLIENT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    pub is_params: bool,
}

impl Failure {
    pub fn params(message: String) -> Failure {
        Failure {
            code: "BSP-PARAMS",
            message,
            is_params: true,
        }
    }
    pub fn domain(code: &'static str, message: String) -> Failure {
        Failure {
            code,
            message,
            is_params: false,
        }
    }
}

pub type OpResult = Result<Value, Failure>;

fn find_member(facts: &Fleet, name: &str) -> Result<Member, Failure> {
    facts
        .members
        .iter()
        .find(|m| m.name == name)
        .cloned()
        .ok_or_else(|| {
            Failure::domain(
                "BSP-NO-SUCH-MEMBER",
                format!("no fleet member named {name}"),
            )
        })
}

/// The invocation a member's card declares: (command, args).
fn card_invocation(member: &Member) -> Option<(String, Vec<String>)> {
    let params = card::extension_params(member.card.value.as_ref()?)?;
    let inv = params.get("invocation")?;
    let command = inv.get("command")?.as_str()?.to_string();
    let args = inv
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some((command, args))
}

fn card_socket(member: &Member) -> Option<String> {
    let params = card::extension_params(member.card.value.as_ref()?)?;
    params
        .get("invocation")
        .and_then(|i| i.get("socket"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Fetch a member's live surface by its card's own invocation
/// facts — the card alone must be enough to wire the client
/// (that is the profile's whole point).
fn fetch_live(member: &Member) -> Result<client::LiveSurface, Failure> {
    if let Some(socket) = card_socket(member) {
        let mut live = client::fetch_socket(&socket, CLIENT_TIMEOUT).map_err(|e| {
            Failure::domain(
                "BSP-LIVE-FAILED",
                format!("{}: {} ({})", member.name, e.message(), e.kind()),
            )
        })?;
        // The card's command is the service's binary of record.
        if let Some((command, args)) = card_invocation(member) {
            live.invoked_command = command;
            live.invoked_args = args;
        }
        return Ok(live);
    }
    let (command, args) = card_invocation(member).ok_or_else(|| {
        Failure::domain(
            "BSP-NO-INVOCATION",
            format!("{}'s card carries no invocation facts", member.name),
        )
    })?;
    client::fetch_stdio(&command, &args, CLIENT_TIMEOUT).map_err(|e| {
        Failure::domain(
            "BSP-LIVE-FAILED",
            format!("{}: {} ({})", member.name, e.message(), e.kind()),
        )
    })
}

fn member_json(m: &Member) -> Value {
    json!({
        "name": m.name,
        "roster_source": m.roster_source,
        "roster_commit": m.roster_commit,
        "roster_note": m.roster_note,
        "install_state": m.install_state.as_str(),
        "bins": m.bins,
        "card": {
            "state": m.card.state,
            "reasons": m.card.reasons,
            "interface": m.card.interface,
            "version": m.card.value.as_ref().and_then(|c| c.get("version")).and_then(Value::as_str),
            "declared_tools": m.card.value.as_ref().map(|c| card::declared_tools(c).len()),
        },
        "server_json": {
            "present": m.server_json.is_some(),
            "name": m.server_json.as_ref().and_then(|sj| sj.get("name")).and_then(Value::as_str),
            "version": m.server_json.as_ref().and_then(|sj| sj.get("version")).and_then(Value::as_str),
        },
    })
}

/// fleet_census — every member, install state, card state.
pub fn fleet_census(cfg: &Config) -> OpResult {
    let facts = fleet::discover(cfg);
    let members: Vec<Value> = facts.members.iter().map(member_json).collect();
    let mut by_state: BTreeMap<String, usize> = BTreeMap::new();
    for m in &facts.members {
        *by_state.entry(m.card.state.clone()).or_default() += 1;
    }
    Ok(json!({
        "roster": cfg.roster_path.display().to_string(),
        "roster_found": facts.roster_found,
        "opt_root": cfg.opt_root.display().to_string(),
        "member_count": facts.members.len(),
        "card_states": by_state,
        "members": members,
    }))
}

/// card_verify — one member, live surface vs committed card.
pub fn card_verify(cfg: &Config, args: &Value) -> OpResult {
    let name = args
        .get("member")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::params("argument `member` must be a string".to_string()))?;
    let facts = fleet::discover(cfg);
    let member = find_member(&facts, name)?;
    if member.card.value.is_none() {
        return Ok(json!({
            "member": name,
            "verdict": "unverifiable",
            "reason": format!("card state is {}", member.card.state),
            "card_reasons": member.card.reasons,
        }));
    }
    let interface = member.card.interface.as_deref().unwrap_or("");
    if interface == "cli" {
        return Ok(cli_surface_report(&member));
    }
    let live = fetch_live(&member)?;
    let diffs = card::verify(&member, &live);
    let agree = card::agrees(&diffs);
    Ok(json!({
        "member": name,
        "verdict": if agree { "agree" } else { "disagree" },
        "session": live.session,
        "transport": live.transport,
        "live": {
            "server_name": live.server_name,
            "server_version": live.server_version,
            "protocol_version": live.protocol_version,
            "tools": live.tools.iter().map(|t| &t.name).collect::<Vec<_>>(),
        },
        "diffs": diffs.iter().map(|d| d.to_json()).collect::<Vec<_>>(),
    }))
}

/// CLI members are never spoken to as servers: their surface
/// is the binary's own self-report (`--help` / `--version`,
/// bounded), checked against the card's CLI binding.
fn cli_surface_report(member: &Member) -> Value {
    let Some((command, _args)) = card_invocation(member) else {
        return json!({
            "member": member.name,
            "verdict": "unverifiable",
            "reason": "CLI card carries no invocation command",
        });
    };
    // The command may be an interpreter + script ("python3 /x.py").
    let parts: Vec<&str> = command.split_whitespace().collect();
    let (program, fixed) = if parts.len() > 1 {
        (parts[0], parts[1..].to_vec())
    } else {
        (parts[0], Vec::new())
    };
    let mut probes = Vec::new();
    for flag in ["--help", "--version"] {
        let output = run_bounded(program, &fixed, flag, Duration::from_secs(5));
        probes.push(json!({"flag": flag, "result": output}));
    }
    json!({
        "member": member.name,
        "verdict": "cli-surface",
        "interface": "cli",
        "command": command,
        "card_version": member.card.value.as_ref().and_then(|c| c.get("version")).and_then(Value::as_str),
        "declared_tools": member.card.value.as_ref().map(|c| card::declared_tools(c).into_iter().collect::<Vec<_>>()),
        "probes": probes,
    })
}

fn run_bounded(program: &str, fixed: &[&str], flag: &str, timeout: Duration) -> Value {
    let spawned = std::process::Command::new(program)
        .args(fixed)
        .arg(flag)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return json!({"error": format!("spawn: {e}")}),
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = child
                    .wait_with_output()
                    .map(|o| o.stdout)
                    .unwrap_or_default();
                let text = String::from_utf8_lossy(&stdout);
                let first = text.lines().next().unwrap_or("").trim().to_string();
                return json!({"exit": status.code(), "first_line": first});
            }
            Ok(None) => {
                if std::time::Instant::now() > deadline {
                    let _ = child.kill();
                    return json!({"error": "timeout"});
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return json!({"error": format!("wait: {e}")}),
        }
    }
}

/// card_regenerate — rebuild a member's card (and server.json
/// stamp) from its live surface. Writes the /opt specs copy
/// (previous card kept as a dated .bak) and stages the repo
/// copy in the member's mirror without committing.
pub fn card_regenerate(cfg: &Config, args: &Value) -> OpResult {
    let name = args
        .get("member")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::params("argument `member` must be a string".to_string()))?;
    let facts = fleet::discover(cfg);
    let member = find_member(&facts, name)?;
    if member.install_state != InstallState::Installed {
        return Err(Failure::domain(
            "BSP-NOT-INSTALLED",
            format!(
                "{name} is not installed (state: {})",
                member.install_state.as_str()
            ),
        ));
    }
    if member.card.interface.as_deref() == Some("cli") {
        return Err(Failure::domain(
            "BSP-CLI",
            format!(
                "{name} is a CLI member; its card is authored against its CLI binding, not regenerated from a live MCP surface"
            ),
        ));
    }
    let live = fetch_live(&member)?;
    let mirror = fleet::find_mirror(cfg, name);
    let source_commit = mirror_source_commit(mirror.as_deref())
        .or_else(|| member.roster_commit.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let date = crate::today();
    let generator = format!("bespoke {}", env!("CARGO_PKG_VERSION"));
    let new_card = card::build_card(&member, &live, &source_commit, &date, &generator);

    // Field-level account of what the regeneration changes.
    let old_declared = member
        .card
        .value
        .as_ref()
        .map(card::declared_tools)
        .unwrap_or_default();
    let new_declared = card::declared_tools(&new_card);
    let diff = json!({
        "version": {
            "from": member.card.value.as_ref().and_then(|c| c.get("version")).and_then(Value::as_str),
            "to": new_card.get("version").and_then(Value::as_str),
        },
        "tools_added": new_declared.difference(&old_declared).collect::<Vec<_>>(),
        "tools_removed": old_declared.difference(&new_declared).collect::<Vec<_>>(),
        "tools_total": new_declared.len(),
    });

    // Write the /opt specs copy (backup first).
    let specs_dir = member.opt_dir.join("specs");
    std::fs::create_dir_all(&specs_dir)
        .map_err(|e| Failure::domain("BSP-IO", format!("mkdir specs: {e}")))?;
    let card_path = specs_dir.join("agent-card.json");
    if card_path.exists() {
        let bak = specs_dir.join(format!(
            "agent-card.json.bak-{}-bespoke",
            date.replace('-', "")
        ));
        std::fs::copy(&card_path, &bak)
            .map_err(|e| Failure::domain("BSP-IO", format!("backup card: {e}")))?;
    }
    write_json_pretty(&card_path, &new_card)?;

    // server.json: re-stamp where the member ships one.
    let mut server_json_written = false;
    if let (Some(sj), Some(rn)) = (
        &member.server_json,
        new_card
            .pointer("/capabilities/extensions/0/params/registryName")
            .and_then(Value::as_str),
    ) {
        let stamped = card::stamp_server_json(sj, &live, rn, &source_commit, &date, &generator);
        if let Some(path) = &member.server_json_path {
            write_json_pretty(path, &stamped)?;
            server_json_written = true;
        }
        // Stage the repo copy beside the staged card.
        if let Some(m) = &mirror {
            let _ = write_json_pretty(&m.join("server.json"), &stamped);
        }
    }

    // Stage the repo-side card (no git operations at all).
    let mut staged: Option<String> = None;
    if let Some(m) = &mirror {
        let target = m.join(".well-known").join("agent-card.json");
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| Failure::domain("BSP-IO", format!("mkdir .well-known: {e}")))?;
        }
        write_json_pretty(&target, &new_card)?;
        staged = Some(target.display().to_string());
    }

    Ok(json!({
        "member": name,
        "regenerated": true,
        "source_commit": source_commit,
        "date": date,
        "wrote": card_path.display().to_string(),
        "server_json_restamped": server_json_written,
        "staged_repo_card": staged,
        "diff": diff,
        "card": new_card,
    }))
}

fn mirror_source_commit(mirror: Option<&Path>) -> Option<String> {
    let mirror = mirror?;
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(mirror)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sha.is_empty() { None } else { Some(sha) }
}

fn write_json_pretty(path: &Path, value: &Value) -> Result<(), Failure> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| Failure::domain("BSP-IO", format!("serialize: {e}")))?;
    std::fs::write(path, format!("{text}\n"))
        .map_err(|e| Failure::domain("BSP-IO", format!("write {}: {e}", path.display())))
}

/// skill_census — every skill in scope with format facts, its
/// trim state (the trim spec's reporting requirement), and its
/// skillscan gate verdict (see `skillscan`): a BLOCK skill is
/// intake-held — it appears in `held` with its findings and is
/// never reported as a clean intake.
pub fn skill_census(cfg: &Config) -> OpResult {
    let gate = crate::skillscan::Gate::from_env();
    let all = skills::census(cfg);
    let mut malformed = 0usize;
    let mut held: Vec<Value> = Vec::new();
    let mut entries: Vec<Value> = Vec::new();
    for s in &all {
        if !s.frontmatter_ok {
            malformed += 1;
        }
        let tree = s.path.parent().map(Path::to_path_buf);
        let state = tree
            .as_ref()
            .map(|t| trim::trim_state_for(cfg, t))
            .unwrap_or_else(|| json!({"state": "never-trimmed"}));
        let (scan_json, is_held) = match tree.as_ref().map(|t| gate.scan(t)) {
            Some(Ok(scan)) => {
                let is_block = scan.verdict == crate::skillscan::Verdict::Block;
                if is_block {
                    held.push(json!({
                        "name": s.name,
                        "path": s.path.display().to_string(),
                        "score": scan.report["score"],
                        "findings": scan.report["findings"],
                    }));
                }
                (
                    json!({
                        "verdict": match scan.verdict {
                            crate::skillscan::Verdict::Clean => "CLEAN",
                            crate::skillscan::Verdict::Findings => "FINDINGS",
                            crate::skillscan::Verdict::Block => "BLOCK",
                        },
                        "score": scan.report["score"],
                        "findings": scan.report["findings"],
                    }),
                    is_block,
                )
            }
            Some(Err(detail)) => (json!({"verdict": "unavailable", "detail": detail}), false),
            None => (
                json!({"verdict": "unavailable", "detail": "no skill dir"}),
                false,
            ),
        };
        entries.push(json!({
            "name": s.name,
            "home": s.home,
            "path": s.path.display().to_string(),
            "format_ok": s.frontmatter_ok,
            "issues": s.issues,
            "trim_state": state.get("state").cloned().unwrap_or(json!("never-trimmed")),
            "trim_verdict": state.get("verdict").cloned().unwrap_or(Value::Null),
            "skillscan": scan_json,
            "held": is_held,
        }));
    }
    Ok(json!({
        "skill_count": all.len(),
        "malformed_count": malformed,
        "held_count": held.len(),
        "held": held,
        "skills": entries,
    }))
}

/// skill_verify — one skill, by name or path.
pub fn skill_verify(cfg: &Config, args: &Value) -> OpResult {
    let needle = args
        .get("skill")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::params("argument `skill` must be a string".to_string()))?;
    let all = skills::census(cfg);
    let facts = all
        .iter()
        .find(|s| s.name == needle || s.path.display().to_string() == needle)
        .ok_or_else(|| {
            Failure::domain(
                "BSP-NO-SUCH-SKILL",
                format!("no skill named {needle} in scope"),
            )
        })?;
    // skillscan intake gate (see `skillscan`): BLOCK refuses the
    // intake; an unavailable checker fails closed.
    let gate = crate::skillscan::Gate::from_env();
    let dir = facts.path.parent().map(Path::to_path_buf).ok_or_else(|| {
        Failure::domain(
            "BSP-SKILLSCAN-UNAVAILABLE",
            format!("skill {needle} has no directory to scan"),
        )
    })?;
    let scan = gate.scan(&dir).map_err(|detail| {
        Failure::domain(
            "BSP-SKILLSCAN-UNAVAILABLE",
            format!("skillscan unavailable; refusing intake of {needle}: {detail}"),
        )
    })?;
    if scan.verdict == crate::skillscan::Verdict::Block {
        return Err(Failure::domain(
            "BSP-SKILLSCAN-BLOCK",
            format!(
                "skillscan BLOCK for {needle}: score {} findings {}",
                scan.report["score"], scan.report["findings"]
            ),
        ));
    }
    let mut out = skills::verify(cfg, facts);
    out["skillscan"] = json!({
        "verdict": match scan.verdict {
            crate::skillscan::Verdict::Clean => "CLEAN",
            crate::skillscan::Verdict::Findings => "FINDINGS",
            crate::skillscan::Verdict::Block => "BLOCK",
        },
        "score": scan.report["score"],
        "findings": scan.report["findings"],
    });
    Ok(out)
}

/// The base-tier agent-home check (.agents cutover, Phase 3).
///
/// The standard home is `.agents/` carrying its memory tree
/// (`.agents/memory/`). A mirror passes when it carries that
/// standard shape, or when it carries BOTH `.agents/` and `.ai/`
/// (dual presence is transitional: the sweep merges the trees,
/// so it is not a defect). A mirror carrying ONLY `.ai/` is not
/// "missing" — it is legacy-pending-sweep, a distinct finding
/// kind. A mirror whose `.agents/` exists but lacks the memory
/// tree (and carries no `.ai/`) does NOT pass as standard: it
/// reports the missing memory tree. A mirror carrying neither
/// keeps the missing finding, reworded to name `.agents/`.
pub fn agents_tier_entry(member: &str, mirror: &Path) -> Option<Value> {
    let agents = mirror.join(".agents");
    let ai = mirror.join(".ai");
    let standard = agents.join("memory").is_dir() || (agents.is_dir() && ai.is_dir());
    if standard {
        return None;
    }
    if ai.is_dir() {
        return Some(json!({
            "kind": "repo-tier-legacy",
            "member": member,
            "detail": "base tier: .ai/ present without a standard .agents/ home - legacy-pending-sweep",
        }));
    }
    if agents.is_dir() {
        return Some(json!({
            "kind": "repo-tier",
            "member": member,
            "detail": "base tier: .agents/memory missing in mirror",
        }));
    }
    Some(json!({
        "kind": "repo-tier",
        "member": member,
        "detail": "base tier: .agents/ missing in mirror",
    }))
}

/// drift_report — every disagreement as one list. File-level
/// by default; `live: true` folds in a card_verify per
/// installed MCP member. Trim records fold in always: a
/// trimmed candidate edited after its pass reports
/// pass-voided here, never the stale verdict.
pub fn drift_report(cfg: &Config, args: &Value) -> OpResult {
    let live = args.get("live").and_then(Value::as_bool).unwrap_or(false);
    let facts = fleet::discover(cfg);
    let mut entries: Vec<Value> = Vec::new();
    for m in &facts.members {
        // Card file-level disagreements.
        if m.card.state == "disagreeing"
            || m.card.state == "malformed"
            || m.card.state == "missing" && m.install_state == InstallState::Installed
        {
            entries.push(json!({
                "kind": "card",
                "member": m.name,
                "detail": format!("card {}: {}", m.card.state, m.card.reasons.join("; ")),
            }));
        }
        if m.card.state == "stale-suspect" {
            entries.push(json!({
                "kind": "card-stale",
                "member": m.name,
                "detail": m.card.reasons.join("; "),
            }));
        }
        // Repo-standard tier gaps in the member's mirror.
        if let Some(mirror) = fleet::find_mirror(cfg, &m.name) {
            if !mirror.join("AGENTS.md").exists() {
                entries.push(json!({
                    "kind": "repo-tier",
                    "member": m.name,
                    "detail": "base tier: AGENTS.md missing in mirror",
                }));
            }
            if let Some(entry) = agents_tier_entry(&m.name, &mirror) {
                entries.push(entry);
            }
            let is_mcp = m.card.interface.as_deref() == Some("mcp") || m.server_json.is_some();
            if is_mcp {
                if !mirror.join("server.json").exists() {
                    entries.push(json!({
                        "kind": "repo-tier",
                        "member": m.name,
                        "detail": "MCP tier: server.json missing at repo root",
                    }));
                }
                if !mirror.join(".well-known").join("agent-card.json").exists() {
                    entries.push(json!({
                        "kind": "repo-tier",
                        "member": m.name,
                        "detail": "MCP tier: .well-known/agent-card.json missing in mirror",
                    }));
                }
            }
        }
        // Live verification fold-in.
        if live
            && m.install_state == InstallState::Installed
            && m.card.interface.as_deref() == Some("mcp")
        {
            match card_verify(cfg, &json!({"member": m.name})) {
                Ok(report) => {
                    if report.get("verdict").and_then(Value::as_str) == Some("disagree") {
                        entries.push(json!({
                            "kind": "card-live",
                            "member": m.name,
                            "detail": "live tools/list disagrees with the committed card",
                            "report": report,
                        }));
                    }
                }
                Err(e) => {
                    entries.push(json!({
                        "kind": "card-live",
                        "member": m.name,
                        "detail": format!("live verify failed: {} ({})", e.message, e.code),
                    }));
                }
            }
        }
    }
    // Skill drift: malformed skills.
    let all_skills = skills::census(cfg);
    for s in &all_skills {
        if !s.frontmatter_ok {
            entries.push(json!({
                "kind": "skill",
                "member": s.home,
                "detail": format!("{}: {}", s.name, s.issues.join("; ")),
            }));
        }
    }
    // Trim drift: pass-voided records.
    for record in trim::load_records(cfg) {
        if let Some(tree) = record.get("tree").and_then(Value::as_str) {
            let state = trim::trim_state_for(cfg, Path::new(tree));
            if state.get("state").and_then(Value::as_str) == Some("pass-voided") {
                entries.push(json!({
                    "kind": "trim-voided",
                    "member": record.get("kind").and_then(Value::as_str).unwrap_or("tree"),
                    "detail": format!("{tree}: candidate changed after its trim pass; the verdict is void"),
                }));
            }
        }
    }
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    for e in &entries {
        *by_kind
            .entry(
                e.get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .to_string(),
            )
            .or_default() += 1;
    }
    Ok(json!({
        "live": live,
        "entry_count": entries.len(),
        "by_kind": by_kind,
        "entries": entries,
    }))
}
