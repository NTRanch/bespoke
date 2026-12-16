//! Fleet discovery: who the NTRanch-side members are, what is
//! installed, and what their cards claim — from files only.
//! Live truth is [`crate::client`]'s job; this module never
//! spawns a member.
//!
//! The roster is parsed from bespoke's own roster file
//! (per-member section headings + the closing table), never
//! hardcoded and never read from another fleet's manifest: a
//! member joins the roll by being recorded in bespoke's roster
//! and installed under /opt, not by a code change here.
//!
//! Bloch filter (named divergence from gunsmith, whose roll is
//! the whole fleet): an /opt directory the roster does not name
//! is admitted only when its server.json registry name sits
//! under `io.github.NTRanch/` — bespoke's census can never
//! silently absorb a qompassai-side member.
//!
//! A member root may also host CO-LOCATED servers: further
//! servers installed under the same /opt home, each declared
//! by its own card pair under the root's specs dir
//! (`<root>/specs/<name>/agent-card.json`). Discovery enrols
//! each as a full member hanging off the root (see
//! [`Member::root`]): its own invocation, card, and census,
//! the root's install home and repo of record. Co-located
//! servers are admitted only under roots bespoke already
//! enrols — the root's admission carries them, and bespoke
//! never scans a root it does not enrol. A specs
//! subdirectory without an agent card is not a declaration.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::Config;

/// One roster line parsed from bespoke's roster file.
#[derive(Debug, Clone, PartialEq)]
pub struct RosterEntry {
    pub name: String,
    pub commit: Option<String>,
    pub note: Option<String>,
    /// Named in the roster's closing table — bespoke's own
    /// accounting of record, which lists members that are named
    /// but not (yet) installed; a table row anchors by itself.
    pub table_listed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InstallState {
    Installed,
    DirEmpty,
    NoDir,
}

impl InstallState {
    pub fn as_str(&self) -> &'static str {
        match self {
            InstallState::Installed => "installed",
            InstallState::DirEmpty => "dir-empty",
            InstallState::NoDir => "no-dir",
        }
    }
}

/// File-level facts about one member's agent card.
#[derive(Debug, Clone)]
pub struct CardFacts {
    pub path: Option<PathBuf>,
    /// present | stale-suspect | missing | malformed | disagreeing
    pub state: String,
    pub reasons: Vec<String>,
    pub value: Option<Value>,
    /// The invocation TRANSPORT (stdio | socket-activated | ...),
    /// read transport-first from the card -- or, for a card with
    /// no invocation transport, its declared kind. This field
    /// answers "how do you reach it", never "what kind is it":
    /// testing it against kind values ("mcp" / "cli") is the
    /// F1 defect (see `kind`).
    pub interface: Option<String>,
    /// The card's interface KIND (mcp | cli), from the card's
    /// own kind declarations -- see `card_kind`. Kept separate
    /// from `interface` (the transport) so a kind test can
    /// never silently degrade into a transport test again.
    pub kind: Option<String>,
}

impl CardFacts {
    /// Whether the card declares an MCP member (kind "mcp").
    pub fn is_mcp(&self) -> bool {
        self.kind.as_deref() == Some("mcp")
    }

    /// Whether the card declares a CLI member (kind "cli").
    /// The kind-axis counterpart of `is_mcp`: kind tests belong
    /// on `kind`, never on the transport-carrying `interface`
    /// field (the F1 trap, extended to the cli axis by the
    /// consolidation landing, 2026-12-10).
    pub fn is_cli(&self) -> bool {
        self.kind.as_deref() == Some("cli")
    }
}

#[derive(Debug, Clone)]
pub struct Member {
    pub name: String,
    /// roster | opt-registry | colocated
    pub roster_source: String,
    pub roster_commit: Option<String>,
    pub roster_note: Option<String>,
    pub opt_dir: PathBuf,
    pub install_state: InstallState,
    pub bins: Vec<String>,
    pub card: CardFacts,
    pub server_json: Option<Value>,
    pub server_json_path: Option<PathBuf>,
    /// The member root hosting this member, when this member
    /// is a co-located server declared under that root's specs
    /// dir; None for root members.
    pub root: Option<String>,
    /// The co-located servers this root hosts (root members
    /// only; empty for co-located members themselves).
    pub colocated: Vec<String>,
    /// The directory holding this member's card pair:
    /// `<opt_dir>/specs` for a root member,
    /// `<opt_dir>/specs/<name>` for a co-located server.
    pub specs_dir: PathBuf,
}

pub struct Fleet {
    pub roster_found: bool,
    pub members: Vec<Member>,
}

/// Parse the roster out of the roster text: per-member section
/// headings (`### name — …`, `### 7.2 name — …`, rename arrows)
/// plus the closing table's rows (which carry source commits).
pub fn parse_roster(roster: &str) -> Vec<RosterEntry> {
    let mut entries: Vec<RosterEntry> = Vec::new();
    let mut in_closing_table = false;
    for line in roster.lines() {
        if line.starts_with("## ") {
            in_closing_table = line.starts_with("## 2.");
        }
        if (line.starts_with("### ") || line.starts_with("#### ")) && !in_closing_table {
            if let Some((name, note)) = parse_heading(line) {
                upsert(&mut entries, name, None, note, false);
            }
            continue;
        }
        if in_closing_table
            && line.starts_with('|')
            && let Some((name, commit)) = parse_table_row(line)
        {
            upsert(&mut entries, name, commit, None, true);
        }
    }
    entries
}

fn upsert(
    entries: &mut Vec<RosterEntry>,
    name: String,
    commit: Option<String>,
    note: Option<String>,
    table_listed: bool,
) {
    if let Some(e) = entries.iter_mut().find(|e| e.name == name) {
        if commit.is_some() {
            e.commit = commit;
        }
        if e.note.is_none() {
            e.note = note;
        }
        e.table_listed |= table_listed;
    } else {
        entries.push(RosterEntry {
            name,
            commit,
            note,
            table_listed,
        });
    }
}

/// A plausible member name: lowercase alnum + hyphens.
fn plausible(name: &str) -> bool {
    name.len() >= 3
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
}

/// `### 10.1 member — AWAITING SUDO` → ("member", note).
fn parse_heading(line: &str) -> Option<(String, Option<String>)> {
    let text = line.trim_start_matches('#').trim();
    // Drop leading numbering tokens ("7.2", "10.1", "9.").
    let mut rest = text;
    loop {
        let tok = rest.split_whitespace().next()?;
        let numeric = tok.contains(|c: char| c.is_ascii_digit())
            && tok.chars().all(|c| c.is_ascii_digit() || c == '.');
        if numeric {
            rest = rest[tok.len()..].trim_start();
        } else {
            break;
        }
    }
    // Rename arrows: the member is the name after the arrow.
    if let Some(idx) = rest.rfind('\u{2192}') {
        rest = rest[idx + '\u{2192}'.len_utf8()..].trim_start();
    }
    let raw = rest.split_whitespace().next()?;
    let name = raw.trim_matches(['*', '`', '(', ')']).to_lowercase();
    if !plausible(&name) {
        return None;
    }
    let note = rest[raw.len()..]
        .trim_start_matches(['\u{2014}', '-', ':', ' '])
        .trim()
        .to_string();
    Some((name, if note.is_empty() { None } else { Some(note) }))
}

/// `| mesmer | installed | mesmer | ef97f0a7 |` → ("mesmer", "ef97f0a7").
fn parse_table_row(line: &str) -> Option<(String, Option<String>)> {
    let cells: Vec<&str> = line.split('|').collect();
    if cells.len() < 5 {
        return None;
    }
    let cell = cells[1].trim();
    if cell.eq_ignore_ascii_case("member") || cell.starts_with("---") {
        return None;
    }
    let name = if let Some(open) = cell.find('(') {
        cell[open + 1..].trim_end_matches(')').trim().to_lowercase()
    } else {
        cell.trim_matches(|c| c == '*' || c == '`').to_lowercase()
    };
    if !plausible(&name) {
        return None;
    }
    let commit = cells[4].trim().trim_matches('`').trim().to_string();
    let commit = if commit.is_empty() || commit == "\u{2014}" || commit == "-" {
        None
    } else {
        Some(commit)
    };
    Some((name, commit))
}

/// A member section's status note: the first word after any
/// leading marks is one of the roster's status words.
fn note_is_status(note: Option<&str>) -> bool {
    const STATUS: &[&str] = &[
        "QUEUED",
        "INSTALLED",
        "AWAITING",
        "PENDING",
        "STOPPED",
        "FAILED",
        "NAMED",
        "HELD",
        "COMPLETE",
        "VERIFIED",
        "SMOKED",
        "CONFIRMED",
        "PRESENT",
        "RESOLVED",
        "MIGRATED",
    ];
    let Some(note) = note else { return false };
    let word = note
        .trim_start_matches(|c: char| !c.is_ascii_alphabetic())
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    STATUS.contains(&word.as_str())
}

/// Locate a member's repo mirror under the NTRanch mirror
/// root: exact name, then first-letter capitalised.
pub fn find_mirror(cfg: &Config, name: &str) -> Option<PathBuf> {
    let mut variants = vec![name.to_string()];
    let mut cap = name.to_string();
    if let Some(first) = cap.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    if cap != name {
        variants.push(cap);
    }
    for v in &variants {
        let p = cfg.mirror_root.join(v);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("read: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("parse: {e}"))
}

fn file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

/// Kind fallback when no readable card declares a kind: an
/// /opt-registered server.json marks an MCP server (the
/// heuristic drift_report's repo-tier check already used).
fn kind_fallback(server_json: &Option<Value>) -> Option<String> {
    server_json.as_ref().map(|_| "mcp".to_string())
}

/// The card's interface KIND -- "mcp" or "cli" -- from the
/// places the card itself declares kind, in order: the
/// extension entry's uri (card::MCP_EXTENSION_URI /
/// card::CLI_EXTENSION_URI), then the params' `interface`
/// field (the generator writes "mcp"; CLI cards are authored
/// with "cli"). When the card declares neither,
/// `kind_fallback` applies.
///
/// This exists because `CardFacts.interface` cannot carry the
/// kind: the parser fills it transport-first
/// (`params.invocation.transport`), so on every generated
/// card it holds "stdio" / "socket-activated", never "mcp".
/// drift_report's live fold-in gated on `interface == "mcp"`
/// and therefore never fired on any real card (finding F1,
/// 2026-12-10).
fn card_kind(value: &Value, server_json: &Option<Value>) -> Option<String> {
    let ext = value
        .get("capabilities")
        .and_then(|c| c.get("extensions"))
        .and_then(Value::as_array)
        .and_then(|a| a.first());
    if let Some(uri) = ext.and_then(|e| e.get("uri")).and_then(Value::as_str) {
        if uri == crate::card::MCP_EXTENSION_URI {
            return Some("mcp".to_string());
        }
        if uri == crate::card::CLI_EXTENSION_URI {
            return Some("cli".to_string());
        }
    }
    if let Some(kind) = crate::card::extension_params(value)
        .and_then(|p| p.get("interface"))
        .and_then(Value::as_str)
    {
        return Some(kind.to_string());
    }
    kind_fallback(server_json)
}

/// File-level card checks (the census's view; live disagreement
/// is card_verify's deeper check).
fn card_facts(
    specs_dir: &Path,
    opt_dir: &Path,
    bins: &[String],
    server_json: &Option<Value>,
) -> CardFacts {
    let path = specs_dir.join("agent-card.json");
    if !path.exists() {
        return CardFacts {
            path: None,
            state: "missing".to_string(),
            reasons: vec!["no specs/agent-card.json".to_string()],
            value: None,
            interface: None,
            kind: kind_fallback(server_json),
        };
    }
    let value = match read_json(&path) {
        Ok(v) => v,
        Err(e) => {
            return CardFacts {
                path: Some(path),
                state: "malformed".to_string(),
                reasons: vec![e],
                value: None,
                interface: None,
                kind: kind_fallback(server_json),
            };
        }
    };
    let mut reasons: Vec<String> = Vec::new();
    let mut disagreeing = false;
    let params = crate::card::extension_params(&value);
    let interface = params
        .and_then(|p| p.get("invocation"))
        .and_then(|i| i.get("transport"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            params
                .and_then(|p| p.get("interface"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let kind = card_kind(&value, server_json);
    // Invocation paths named in the card must exist.
    if let Some(cmd) = params
        .and_then(|p| p.get("invocation"))
        .and_then(|i| i.get("command"))
        .and_then(Value::as_str)
    {
        for tok in cmd.split_whitespace() {
            if tok.starts_with('/') && !Path::new(tok).exists() {
                disagreeing = true;
                reasons.push(format!("invocation path does not exist: {tok}"));
            }
        }
    }
    // Card version vs server.json version (the join invariant).
    if let (Some(cv), Some(sj)) = (value.get("version").and_then(Value::as_str), server_json)
        && let Some(sv) = sj.get("version").and_then(Value::as_str)
        && cv != sv
    {
        disagreeing = true;
        reasons.push(format!("card version {cv} != server.json version {sv}"));
    }
    // Registry name vs server.json name.
    if let (Some(rn), Some(sj)) = (
        params
            .and_then(|p| p.get("registryName"))
            .and_then(Value::as_str),
        server_json,
    ) && let Some(sn) = sj.get("name").and_then(Value::as_str)
        && rn != sn
    {
        disagreeing = true;
        reasons.push(format!("card registryName {rn} != server.json name {sn}"));
    }
    // Staleness suspect: the card predates the newest binary.
    let mut state = if disagreeing {
        "disagreeing"
    } else {
        "present"
    };
    if state == "present"
        && let (Some(card_t), Some(bin_t)) = (
            file_mtime(&path),
            bins.iter()
                .filter_map(|b| file_mtime(&opt_dir.join("bin").join(b)))
                .max(),
        )
        && card_t < bin_t
    {
        state = "stale-suspect";
        reasons.push("card is older than the newest binary in bin/".to_string());
    }
    CardFacts {
        path: Some(path),
        state: state.to_string(),
        reasons,
        value: Some(value),
        interface,
        kind,
    }
}

/// Whether an /opt dir's server.json places it on the NTRanch
/// side of Bloch's line (the opt-registry admission test).
fn is_ntranch_registered(opt_dir: &Path) -> bool {
    let sj_path = opt_dir.join("specs").join("server.json");
    let Ok(sj) = read_json(&sj_path) else {
        return false;
    };
    sj.get("name")
        .and_then(Value::as_str)
        .is_some_and(|n| n.starts_with("io.github.NTRanch/"))
}

/// Discover bespoke's fleet from files.
pub fn discover(cfg: &Config) -> Fleet {
    let roster_text = std::fs::read_to_string(&cfg.roster_path).ok();
    let mut roster: Vec<RosterEntry> = roster_text.as_deref().map(parse_roster).unwrap_or_default();
    // Keep only roster names anchored in reality (an /opt dir, a
    // mirror, a source commit from the closing table, a row in
    // the closing table itself, or a status-bearing section
    // heading) — section prose is not a member.
    let anchored: BTreeSet<String> = roster
        .iter()
        .filter(|e| {
            e.commit.is_some()
                || e.table_listed
                || note_is_status(e.note.as_deref())
                || cfg.opt_root.join(&e.name).is_dir()
                || find_mirror(cfg, &e.name).is_some()
        })
        .map(|e| e.name.clone())
        .collect();
    roster.retain(|e| anchored.contains(&e.name));

    let mut members: Vec<Member> = Vec::new();
    let mut rostered: BTreeSet<String> = BTreeSet::new();
    for entry in &roster {
        rostered.insert(entry.name.clone());
        members.push(member_facts(cfg, entry, "roster"));
    }
    // /opt dirs the roster does not name — admitted only
    // through the Bloch filter (NTRanch-registered server.json).
    if let Ok(read) = std::fs::read_dir(&cfg.opt_root) {
        let mut extra: Vec<String> = read
            .flatten()
            .filter_map(|d| {
                let name = d.file_name().to_string_lossy().to_string();
                if rostered.contains(&name) {
                    return None;
                }
                if is_ntranch_registered(&d.path()) {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        extra.sort();
        for name in extra {
            let entry = RosterEntry {
                name,
                commit: None,
                note: None,
                table_listed: false,
            };
            members.push(member_facts(cfg, &entry, "opt-registry"));
        }
    }
    // Co-located servers declared under the enrolled roots'
    // specs dirs. A name already enrolled (any source) wins:
    // a co-located declaration of the same name is skipped,
    // never duplicated.
    let root_count = members.len();
    let mut enrolled: BTreeSet<String> = members.iter().map(|m| m.name.clone()).collect();
    let mut colocated: Vec<Member> = Vec::new();
    for root in members.iter().take(root_count) {
        if root.install_state == InstallState::NoDir {
            continue;
        }
        let specs = root.opt_dir.join("specs");
        let Ok(read) = std::fs::read_dir(&specs) else {
            continue;
        };
        let mut subs: Vec<String> = read
            .flatten()
            .filter_map(|d| {
                if !d.path().is_dir() {
                    return None;
                }
                let name = d.file_name().to_string_lossy().to_string();
                if !plausible(&name) || enrolled.contains(&name) {
                    return None;
                }
                if d.path().join("agent-card.json").exists() {
                    Some(name)
                } else {
                    None
                }
            })
            .collect();
        subs.sort();
        for name in subs {
            enrolled.insert(name.clone());
            colocated.push(colocated_facts(root, &name));
        }
    }
    // Roots name their co-located servers: the root is
    // enrolled once, the servers hang off it.
    for member in members.iter_mut().take(root_count) {
        let root_name = member.name.clone();
        member.colocated = colocated
            .iter()
            .filter(|m| m.root.as_deref() == Some(root_name.as_str()))
            .map(|m| m.name.clone())
            .collect();
    }
    members.extend(colocated);
    Fleet {
        roster_found: roster_text.is_some(),
        members,
    }
}

fn member_facts(cfg: &Config, entry: &RosterEntry, source: &str) -> Member {
    let opt_dir = cfg.opt_root.join(&entry.name);
    let dir_present = opt_dir.is_dir();
    let mut bins: Vec<String> = Vec::new();
    if dir_present && let Ok(read) = std::fs::read_dir(opt_dir.join("bin")) {
        bins = read
            .flatten()
            .filter(|d| d.path().is_file())
            .map(|d| d.file_name().to_string_lossy().to_string())
            .collect();
        bins.sort();
    }
    let install_state = if !dir_present {
        InstallState::NoDir
    } else if bins.is_empty() {
        InstallState::DirEmpty
    } else {
        InstallState::Installed
    };
    let specs_dir = opt_dir.join("specs");
    let server_json_path = specs_dir.join("server.json");
    let server_json = if server_json_path.exists() {
        read_json(&server_json_path).ok()
    } else {
        None
    };
    let card = card_facts(&specs_dir, &opt_dir, &bins, &server_json);
    Member {
        name: entry.name.clone(),
        roster_source: source.to_string(),
        roster_commit: entry.commit.clone(),
        roster_note: entry.note.clone(),
        opt_dir,
        install_state,
        bins,
        card,
        server_json,
        server_json_path: if server_json_path.exists() {
            Some(server_json_path)
        } else {
            None
        },
        root: None,
        colocated: Vec::new(),
        specs_dir,
    }
}

/// Facts for one co-located server: a server declared by a
/// card pair under a member root's specs dir
/// (`<root>/specs/<name>/`). It shares the root's install home
/// (opt_dir, bin/) but carries its own card, server.json, and
/// invocation; its repo of record is the root's repo.
fn colocated_facts(root: &Member, name: &str) -> Member {
    let specs_dir = root.opt_dir.join("specs").join(name);
    let server_json_path = specs_dir.join("server.json");
    let server_json = if server_json_path.exists() {
        read_json(&server_json_path).ok()
    } else {
        None
    };
    // The server's own binary: the basename of its card's
    // invocation command, when that file sits in the root's
    // bin/. No binary -> no bins -> dir-empty, so regeneration
    // refuses by name and the card facts flag the missing
    // invocation path: a declaration pointing at a missing
    // binary fails closed at both gates.
    let mut bins: Vec<String> = Vec::new();
    if let Ok(card) = read_json(&specs_dir.join("agent-card.json"))
        && let Some(base) = crate::card::extension_params(&card)
            .and_then(|p| p.get("invocation"))
            .and_then(|i| i.get("command"))
            .and_then(Value::as_str)
            .and_then(|c| Path::new(c).file_name())
    {
        let base = base.to_string_lossy().to_string();
        if root.opt_dir.join("bin").join(&base).is_file() {
            bins.push(base);
        }
    }
    let install_state = if bins.is_empty() {
        InstallState::DirEmpty
    } else {
        InstallState::Installed
    };
    let card = card_facts(&specs_dir, &root.opt_dir, &bins, &server_json);
    Member {
        name: name.to_string(),
        roster_source: "colocated".to_string(),
        roster_commit: None,
        roster_note: None,
        opt_dir: root.opt_dir.clone(),
        install_state,
        bins,
        card,
        server_json,
        server_json_path: if server_json_path.exists() {
            Some(server_json_path)
        } else {
            None
        },
        root: Some(root.name.clone()),
        colocated: Vec::new(),
        specs_dir,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE_ROSTER: &str = "\
# BESPOKE — NTRanch FLEET ROSTER

## 1. Per-member sections

### alpha — QUEUED (chain 2)
### 7.2 beta — INSTALLED + VERIFIED
## 2. Closing table

| Member | State | Binary(ies) in /opt | Source commit |
|---|---|---|---|
| alpha | installed + smoked | alpha | aaaa1111 |
| beta | installed | beta | cccc3333 |

## 3. Notes
";

    #[test]
    fn roster_parses_headings_and_table() {
        let roster = parse_roster(FIXTURE_ROSTER);
        let names: Vec<&str> = roster.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"alpha"), "{names:?}");
        assert!(names.contains(&"beta"), "{names:?}");
        let alpha = roster.iter().find(|e| e.name == "alpha").unwrap();
        assert_eq!(alpha.commit.as_deref(), Some("aaaa1111"));
    }

    #[test]
    fn plausible_rejects_prose() {
        assert!(!plausible("Harvest"));
        assert!(!plausible("two words"));
        assert!(plausible("gguf-radar"));
    }
}
