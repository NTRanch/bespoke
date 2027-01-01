//! The eighteen operations, shared verbatim by the MCP server,
//! the CLI, and the TUI. Domain failures carry stable `BSP-*`
//! codes as error content; malformed arguments are params
//! failures (surfaced as `-32602` by the server face).
//!
//! Error-code namespace (named divergence from gunsmith's
//! `GUN-*`): bespoke's failures are its own fleet's — `BSP-*`
//! — so a log line names the manager that produced it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::Config;
use crate::card;
use crate::client;
use crate::fleet::{self, Fleet, InstallState, Member};
use crate::skills;
use crate::trim;

pub const OWN_TOOLS: [&str; 20] = [
    "fleet_census",
    "card_verify",
    "card_regenerate",
    "skill_census",
    "skill_verify",
    "adapt_verify",
    "artifact_register",
    "artifact_card_verify",
    "artifact_gate_status",
    "artifact_reconcile",
    "task_contract_check",
    "task_run_check",
    "extension_conformance_check",
    "xdg_conformance_check",
    "drift_report",
    "skill_trim",
    "tree_trim",
    "catalogue_status",
    "catalogue_queue",
    "catalogue_enrol",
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

pub(crate) fn find_member(facts: &Fleet, name: &str) -> Result<Member, Failure> {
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
pub(crate) fn card_invocation(member: &Member) -> Option<(String, Vec<String>)> {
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

pub(crate) fn card_socket(member: &Member) -> Option<String> {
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
pub(crate) fn fetch_live(member: &Member) -> Result<client::LiveSurface, Failure> {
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
        "root": m.root,
        "colocated": m.colocated,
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
        "root_count": facts.members.iter().filter(|m| m.root.is_none()).count(),
        "colocated_count": facts.members.iter().filter(|m| m.root.is_some()).count(),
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
    if member.card.is_cli() {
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
    if member.card.is_cli() {
        return Err(Failure::domain(
            "BSP-CLI",
            format!(
                "{name} is a CLI member; its card is authored against its CLI binding, not regenerated from a live MCP surface"
            ),
        ));
    }
    let live = fetch_live(&member)?;
    // A co-located member's repo of record is its root's repo:
    // mirror resolution falls back to the root's name.
    let mirror = fleet::find_mirror(cfg, name).or_else(|| {
        member
            .root
            .as_deref()
            .and_then(|r| fleet::find_mirror(cfg, r))
    });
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

    // Write the /opt specs copy (backup first). The specs
    // dir is the member's own: <root>/specs for a root
    // member, <root>/specs/<name> for a co-located server.
    let specs_dir = member.specs_dir.clone();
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
        // Stage the repo copy beside the staged card: the
        // root's own at the repo root, a co-located server's
        // under its .well-known/<name>/ home.
        if let Some(m) = &mirror {
            let target = match &member.root {
                None => m.join("server.json"),
                Some(_) => m.join(".well-known").join(name).join("server.json"),
            };
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = write_json_pretty(&target, &stamped);
        }
    }

    // Stage the repo-side card (no git operations at all).
    let mut staged: Option<String> = None;
    if let Some(m) = &mirror {
        let target = match &member.root {
            None => m.join(".well-known").join("agent-card.json"),
            Some(_) => m.join(".well-known").join(name).join("agent-card.json"),
        };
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

/// skill_census — every skill in scope with format facts,
/// its trim state (the trim spec's reporting requirement),
/// and its ADAPT-CHECK verdict where the skill sits in
/// bespoke's Bloch scope.
pub fn skill_census(cfg: &Config) -> OpResult {
    let all = skills::census(cfg);
    let mut malformed = 0usize;
    let entries: Vec<Value> = all
        .iter()
        .map(|s| {
            if !s.frontmatter_ok {
                malformed += 1;
            }
            let tree = s.path.parent().map(Path::to_path_buf);
            let state = tree
                .as_ref()
                .map(|t| trim::trim_state_for(cfg, t))
                .unwrap_or_else(|| json!({"state": "never-trimmed"}));
            // Adapt verdicts ride the census for skills in
            // this twin's Bloch scope (nsfw —
            // `adapt::LABEL_SCOPE`) and for unlabelled
            // skills: an unlabelled skill fails AC-08 in
            // both twins, which is correct — labelling
            // precedes routing. sfw-labelled skills carry
            // no adapt block here; gunsmith reports them,
            // and the census's `adapt_scope` names the
            // scope so the absence is interpretable, never
            // silent. (Deviation from the placement note,
            // recorded in the build record: bespoke has no
            // census_export op — its census reporting
            // surface is this op, so the verdicts ride it.)
            // No record of record rides the census (it is
            // lane-carried input): AC-03 SKIPs by name,
            // AC-05 falls back to the stated licence.
            let ctx = crate::adapt::AdaptContext {
                home: cfg.home.clone(),
                providers: Vec::new(),
            };
            let adapt_verdict = crate::adapt::verify_facts_ctx(s, &cfg.skills_roots, None, &ctx);
            let adapt_block = match adapt_verdict.bloch_label.as_deref() {
                Some(crate::adapt::LABEL_SCOPE) | None => adapt_verdict.json,
                Some(_) => Value::Null,
            };
            json!({
                "name": s.name,
                "home": s.home,
                "path": s.path.display().to_string(),
                "format_ok": s.frontmatter_ok,
                "issues": s.issues,
                "trim_state": state.get("state").cloned().unwrap_or(json!("never-trimmed")),
                "trim_verdict": state.get("verdict").cloned().unwrap_or(Value::Null),
                "adapt": adapt_block,
                "evals": tree
                    .as_ref()
                    .map(|t| crate::evals::check_evals(t, &s.name))
                    .unwrap_or(Value::Null),
            })
        })
        .collect();
    Ok(json!({
        "skill_count": all.len(),
        "malformed_count": malformed,
        "adapt_scope": crate::adapt::LABEL_SCOPE,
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
    let mut out = skills::verify(cfg, facts);
    let dir = facts.path.parent().map(|p| p.to_path_buf());
    out["evals"] = dir
        .as_ref()
        .map(|d| crate::evals::check_evals(d, &facts.name))
        .unwrap_or(Value::Null);
    let (card, card_truncated) =
        crate::skillcard::build_card(facts, "bespoke-skill-verify", &crate::today(), None);
    out["card"] = card;
    out["card_files_truncated"] = json!(card_truncated);
    // Advisory slice-assessment stamp (SkillSlicer step 3B,
    // see `skillscan`): the deterministic verify above has
    // already decided this skill; the stamp is additive
    // evidence on the output only. It runs only when an
    // assess model is configured and the checker answers
    // `assess`; any failure stamps nothing and is never a
    // verify error.
    let assess_cfg = crate::skillscan::assess_config();
    if let Some(dir) = &dir
        && let Some(stamp) =
            crate::skillscan::stamp_advisory(dir, assess_cfg.as_ref(), &cfg.state_dir, needle)
    {
        out["slice-assessment"] = stamp;
    }
    Ok(out)
}

/// adapt_verify — one skill against the ADAPT-CHECK spec
/// (adapt-check/2): the ten artefact-facing checks (AC-01…
/// AC-10) whose verdicts also ride `skill_census`. The
/// record of record for the licence checks is an explicit
/// input — `record` (a file path) and `source_key` (the key
/// naming the record's section for this artefact's source),
/// given together or not at all; it is lane-carried input,
/// never read from the census roots (PLACEMENT.md). Without
/// it, AC-03 SKIPs by name and AC-05 falls back to the
/// licence the artefact states.
pub fn adapt_verify(cfg: &Config, args: &Value) -> OpResult {
    let needle = args
        .get("skill")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::params("argument `skill` must be a string".to_string()))?;
    let record = match (
        args.get("record").and_then(Value::as_str),
        args.get("source_key").and_then(Value::as_str),
    ) {
        (None, None) => None,
        (Some(path), Some(key)) => Some(crate::adapt::load_record(Path::new(path), key)?),
        _ => {
            return Err(Failure::params(
                "arguments `record` and `source_key` must be given together".to_string(),
            ));
        }
    };
    let providers = match args.get("providers") {
        None => Vec::new(),
        Some(Value::Array(list)) => {
            let mut out = Vec::new();
            for entry in list {
                let provider = entry
                    .get("provider")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        Failure::params(
                            "each `providers` entry must carry a `provider` string".to_string(),
                        )
                    })?;
                let tools = entry
                    .get("tools")
                    .and_then(Value::as_array)
                    .map(|ts| {
                        ts.iter()
                            .filter_map(|t| t.as_str().map(str::to_string))
                            .collect::<Vec<String>>()
                    })
                    .unwrap_or_default();
                out.push(crate::adapt::ProviderList {
                    provider: provider.to_string(),
                    profile: entry
                        .get("profile")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    tools,
                });
            }
            out
        }
        Some(_) => {
            return Err(Failure::params(
                "argument `providers` must be an array of {provider, profile?, tools}".to_string(),
            ));
        }
    };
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
    Ok(crate::adapt::verify_skill_ctx(
        cfg,
        facts,
        record.as_ref(),
        &providers,
    ))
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
            if !mirror.join(".ai").exists() {
                entries.push(json!({
                    "kind": "repo-tier",
                    "member": m.name,
                    "detail": "base tier: .ai/ missing in mirror",
                }));
            }
            let is_mcp = m.card.is_mcp();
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
        // Live verification fold-in. The gate is the card's
        // KIND (is_mcp), never its transport: this gate used
        // to test `interface == "mcp"`, but the parser fills
        // that field with the invocation transport, so the
        // fold-in never fired on a real card (finding F1,
        // 2026-12-10).
        if live && m.install_state == InstallState::Installed && m.card.is_mcp() {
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

/// catalogue_status — the boudoir catalogue's read side:
/// every entry with its pin, the update queue, the
/// enrolment ledger's tail, and the writer-lock state
/// (see [`crate::catalogue`]).
pub fn catalogue_status(cfg: &Config) -> OpResult {
    crate::catalogue::status(cfg)
}

/// catalogue_queue — queue a supersession for a boudoir
/// catalogue entry (evaluate → queue; lanes land it).
pub fn catalogue_queue(cfg: &Config, args: &Value) -> OpResult {
    crate::catalogue::queue(cfg, args)
}

/// catalogue_enrol — land a queued supersession as a
/// pin-move commit in the boudoir tree, with an
/// enrolment-ledger entry.
pub fn catalogue_enrol(cfg: &Config, args: &Value) -> OpResult {
    crate::catalogue::enrol(cfg, args)
}

/// artifact_register — file one typed artefact card in
/// the V1 registry (artifact-registry/1): class, lane
/// label, content manifest over the artefact root, and
/// the class's required gates. Unknown classes and
/// unlabelled cards register as QUARANTINED; the other
/// lane's label is refused (BSP-REG-LANE).
pub fn artifact_register(cfg: &Config, args: &Value) -> OpResult {
    crate::registry::register(&cfg.state_dir, args)
}

/// artifact_card_verify — recompute one registered card
/// against the artefact's current bytes.
pub fn artifact_card_verify(cfg: &Config, args: &Value) -> OpResult {
    crate::registry::card_verify(&cfg.state_dir, args)
}

/// artifact_gate_status — one card's required gates and
/// their live receipt states; with `submit`, record a
/// receipt first (its evidence record must verify under
/// record-seal/1 and bind the artefact at the attested
/// manifest digest). The receipt is the value of the
/// `submit` key, one object with fields: "gate" (string,
/// one of the class's required gates), "result" (string,
/// "pass" to count), "manifest_digest" and
/// "toolchain_digest" (strings, both from the register
/// response — for a record inside the artefact root the
/// record carries the response's
/// "binding_manifest_digest"), "record_path" (string).
/// The full envelope, with a minimal example, is stated
/// by registry::receipt_envelope_help and carried by
/// every submit error.
pub fn artifact_gate_status(cfg: &Config, args: &Value) -> OpResult {
    crate::registry::gate_status(&cfg.state_dir, args)
}

/// artifact_reconcile — discovery against the registry:
/// unregistered child output and missing roots, either of
/// which blocks acceptance.
pub fn artifact_reconcile(cfg: &Config, args: &Value) -> OpResult {
    crate::registry::reconcile(&cfg.state_dir, args)
}

/// task_contract_check — validate one task contract
/// (task-contract/1) against the V1 registry: declared
/// inputs registered at their declared digests, outputs
/// in closed-world classes, gate coverage, producer and
/// resource bounds declared. A passing contract is
/// stored under its task id; a failing one is stored
/// nowhere.
pub fn task_contract_check(cfg: &Config, args: &Value) -> OpResult {
    crate::taskgate::contract_check(&cfg.state_dir, args)
}

/// task_run_check — join the finished state to the
/// stored contract for a task id: every output
/// registered with the contract's class, root and
/// producer, inside its resource bounds, no
/// unregistered emitted child beside it (a sibling
/// that appeared after the contract was stored and is
/// claimed by no card in either registry), and
/// ADMITTED under the V1 receipt machinery. Verdict:
/// accepted | partial | blocked — never a bare "done".
pub fn task_run_check(cfg: &Config, args: &Value) -> OpResult {
    crate::taskgate::run_check(&cfg.state_dir, args)
}

/// extension_conformance_check — V5: probe one target
/// (a fleet member by card invocation, or an explicit
/// command) against the extension-conformance/1 receipt:
/// surface checks plus the advertised extensions'
/// lifecycles. Unknown advertised extensions block
/// conformance. The check owns the processes it spawns;
/// receipts are reported, never registered.
pub fn extension_conformance_check(cfg: &Config, args: &Value) -> OpResult {
    crate::extconf::check(cfg, args)
}
/// The declared `paths` block of a member's card (xdg-standard/1,
/// STANDARD.md §6): looked for on the agent card first, then on the
/// server.json of record. Absent reads as `undeclared` — UNKNOWN,
/// never a failure.
fn declared_paths(member: &Member) -> Option<Value> {
    for doc in [member.card.value.as_ref(), member.server_json.as_ref()] {
        if let Some(v) = doc.and_then(|d| d.get("paths")) {
            return Some(v.clone());
        }
    }
    None
}

/// Pure verdict logic for xdg_conformance_check (receipt
/// xdg-conformance/1): CWD writes are QUARANTINED-class (live
/// scatter, STANDARD.md §5); writes outside the declared XDG homes
/// are drift; no block is undeclared; otherwise conformant.
pub(crate) fn xdg_verdict(
    declared: Option<&Value>,
    trap_writes: &[String],
    outside_writes: &[String],
) -> &'static str {
    if !trap_writes.is_empty() {
        return "quarantined";
    }
    if declared.is_none() {
        return "undeclared";
    }
    if !outside_writes.is_empty() {
        return "drifted";
    }
    "conformant"
}

/// Run the §5 sandbox probe against one member's installed binary
/// and compare its writes against its card's `paths` block.
/// Receipt spec: xdg-conformance/1. Mirror of gunsmith's
/// xdg_conformance_check (gunsmith 3314ee6), with the named BSP
/// divergence of record (see extconf.rs): bespoke has no
/// resolve_invocation_command, so the card's command is used
/// verbatim.
pub fn xdg_conformance_check(cfg: &Config, args: &Value) -> OpResult {
    let name = args
        .get("member")
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::params("argument `member` must be a string".to_string()))?;
    let facts = fleet::discover(cfg);
    let member = find_member(&facts, name)?;
    let declared = declared_paths(&member);
    let Some((command, inv_args)) = card_invocation(&member) else {
        return Ok(json!({
            "spec": "xdg-conformance/1",
            "member": name,
            "verdict": "undeclared",
            "reason": "card carries no invocation; nothing to probe",
            "declared": declared,
        }));
    };
    // BSP: the card's command is used verbatim (no resolve_invocation_command)
    // Sandbox: fresh HOME, all five XDG bases in a scratch tree,
    // CWD = a trap directory that must remain empty (§5 step 1).
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!("bespoke-xdg-{name}-{stamp}"));
    let home = root.join("home");
    let trap = root.join("trap");
    let mut bases: Vec<(String, PathBuf)> = Vec::new();
    for (var, sub) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_RUNTIME_DIR", "runtime"),
    ] {
        let d = root.join("xdg").join(sub);
        bases.push((var.to_string(), d));
    }
    let mut all_dirs = vec![home.clone(), trap.clone()];
    all_dirs.extend(bases.iter().map(|(_, d)| d.clone()));
    for d in &all_dirs {
        std::fs::create_dir_all(d)
            .map_err(|e| Failure::domain("BSP-XDG-PROBE", format!("sandbox setup: {e}")))?;
    }
    // Launch through the member's real invocation, era-probe it,
    // and enumerate every write (§5 steps 2 + 4; user mode only —
    // system mode needs the member's systemd directory env, which
    // the probe reports as not-run rather than faking).
    let mut cmd = std::process::Command::new(&command);
    cmd.args(&inv_args)
        .current_dir(&trap)
        .env("HOME", &home)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    for (var, d) in &bases {
        cmd.env(var, d);
    }
    let tool_count = match cmd.spawn() {
        Ok(mut child) => {
            use std::io::{BufRead, BufReader, Write};
            let meta = json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            });
            let mut n_tools: Option<usize> = None;
            if let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) {
                let _ = writeln!(
                    stdin,
                    "{}",
                    json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":meta}})
                );
                let _ = writeln!(
                    stdin,
                    "{}",
                    json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":meta}})
                );
                let _ = stdin.flush();
                let mut reader = BufReader::new(stdout);
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                let mut line = String::new();
                while std::time::Instant::now() < deadline {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break,
                        Ok(_) => {
                            if let Ok(msg) = serde_json::from_str::<Value>(&line)
                                && msg.get("id") == Some(&json!(2))
                                && let Some(tools) =
                                    msg.pointer("/result/tools").and_then(Value::as_array)
                            {
                                n_tools = Some(tools.len());
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            n_tools
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&root);
            return Ok(json!({
                "spec": "xdg-conformance/1",
                "member": name,
                "verdict": "undeclared",
                "reason": format!("probe launch failed: {e}"),
                "declared": declared,
            }));
        }
    };
    let mut writes: Vec<String> = Vec::new();
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else if let Ok(rel) = p.strip_prefix(base) {
                    out.push(rel.to_string_lossy().into_owned());
                }
            }
        }
    }
    walk(&root, &root, &mut writes);
    writes.sort();
    let trap_writes: Vec<String> = writes
        .iter()
        .filter(|w| w.starts_with("trap/"))
        .cloned()
        .collect();
    let outside_writes: Vec<String> = writes
        .iter()
        .filter(|w| !w.starts_with("xdg/") && !w.starts_with("trap/"))
        .cloned()
        .collect();
    let verdict = xdg_verdict(declared.as_ref(), &trap_writes, &outside_writes);
    let receipt = json!({
        "spec": "xdg-conformance/1",
        "member": name,
        "verdict": verdict,
        "declared": declared,
        "tool_count": tool_count,
        "writes": writes,
        "trap_writes": trap_writes,
        "outside_declared_homes": outside_writes,
        "modes_run": ["user"],
        "modes_not_run": [{"mode": "system", "reason": "requires the member's systemd directory env declarations"}],
    });
    let _ = std::fs::remove_dir_all(&root);
    Ok(receipt)
}

#[cfg(test)]
mod xdg_conformance_tests {
    use super::*;

    #[test]
    fn cwd_write_is_quarantined_even_when_declared() {
        let declared = json!({"spec": "xdg-resolve/1"});
        assert_eq!(
            xdg_verdict(Some(&declared), &["trap/x".to_string()], &[]),
            "quarantined"
        );
    }

    #[test]
    fn missing_block_is_undeclared_not_failure() {
        assert_eq!(xdg_verdict(None, &[], &[]), "undeclared");
    }

    #[test]
    fn write_outside_declared_homes_is_drift() {
        let declared = json!({"spec": "xdg-resolve/1"});
        assert_eq!(
            xdg_verdict(Some(&declared), &[], &["home/scatter".to_string()]),
            "drifted"
        );
    }

    #[test]
    fn clean_probe_with_block_is_conformant() {
        let declared = json!({"spec": "xdg-resolve/1"});
        assert_eq!(xdg_verdict(Some(&declared), &[], &[]), "conformant");
    }
}
