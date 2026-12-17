//! Agent-card law: what a card declares, how a live surface is
//! diffed against it field by field, and how a card is rebuilt
//! from the live surface (the repo standard's derivation
//! clause, mechanised).
//!
//! A card declares its tool surface two ways in the fleet's
//! profile: an explicit `params.tools` array, or tool names
//! grouped in `skills[]` descriptions as parenthetical
//! lists (the docs-pass shape; `parenthetical_tools` states
//! which parentheticals count). Both are read;
//! regeneration writes the explicit array and rebuilds the
//! groupings so the two can never drift apart again.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::client::LiveSurface;
use crate::fleet::Member;

pub const MCP_EXTENSION_URI: &str = "https://qompass.ai/extensions/mcp-interface/v1";
pub const CLI_EXTENSION_URI: &str = "https://qompass.ai/extensions/cli-interface/v1";
const EXTENSION_DESCRIPTION: &str = "This agent's interface is MCP over stdio, not A2A. \
The card is a capability manifest and discovery record, not an A2A endpoint declaration; \
no A2A endpoint exists for this agent. The params carry the invocation facts a client \
config generator needs to wire this server from the card alone.";

/// The extension params object of a card (the fleet profile
/// carries exactly one extension entry).
pub fn extension_params(card: &Value) -> Option<&serde_json::Map<String, Value>> {
    card.get("capabilities")?
        .get("extensions")?
        .as_array()?
        .first()?
        .get("params")?
        .as_object()
}

/// The tool names a card declares: explicit `params.tools`
/// when present, else the parenthetical groups in skill
/// descriptions.
pub fn declared_tools(card: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(tools) = extension_params(card)
        .and_then(|p| p.get("tools"))
        .and_then(Value::as_array)
    {
        for t in tools {
            if let Some(s) = t.as_str() {
                out.insert(s.to_string());
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    if let Some(skills) = card.get("skills").and_then(Value::as_array) {
        for skill in skills {
            if let Some(desc) = skill.get("description").and_then(Value::as_str) {
                for name in parenthetical_tools(desc) {
                    out.insert(name);
                }
            }
        }
    }
    out
}

/// Tool groups as declared by a card: skill id → its tools
/// (from the description parentheticals).
pub fn declared_groups(card: &Value) -> Vec<(String, String, String, BTreeSet<String>)> {
    let mut groups = Vec::new();
    if let Some(skills) = card.get("skills").and_then(Value::as_array) {
        for skill in skills {
            let id = skill
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let name = skill
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let desc = skill
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let tools = parenthetical_tools(&desc).into_iter().collect();
            groups.push((id, name, desc, tools));
        }
    }
    groups
}

/// Extract tool names from a skill description's parenthetical
/// lists: "… (tool_a, tool_b)." → {tool_a, tool_b}.
///
/// A parenthetical counts as a tool list — the docs-pass
/// shape — only when it carries the group's tools and nothing
/// else:
///
/// - it is the description's trailing parenthetical, or
/// - it names a single tool, or
/// - every name in it is a compound snake_case token
///   (contains `_`).
///
/// A multi-name parenthetical sitting mid-prose and mixing
/// bare words enumerates the skill's *objects* — instruments,
/// layer sources, provenance fields — not its tools.
/// Harvesting it invents declared tools the member does not
/// serve (the torori phantom defect, cured 2026-12-09: the
/// DSP instrument list "(impact, wet_layer, friction, bed,
/// room_tone)" and the comp layer sources "(file, generated,
/// library, sfx)" were computed as nine declared tools).
fn parenthetical_tools(desc: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = desc;
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let inner = &rest[open + 1..open + close];
        let after = &rest[open + close + 1..];
        let candidates: Vec<&str> = inner.split(',').map(str::trim).collect();
        if !candidates.is_empty()
            && candidates
                .iter()
                .all(|c| is_tool_name(c.trim_end_matches('.')))
        {
            let names: Vec<String> = candidates
                .iter()
                .map(|c| c.trim_end_matches('.').to_string())
                .collect();
            let trailing = after.trim().trim_end_matches('.').trim().is_empty();
            if trailing || names.len() == 1 || names.iter().all(|n| n.contains('_')) {
                out.extend(names);
            }
        }
        rest = &rest[open + close + 1..];
    }
    out
}

fn is_tool_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 80
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
}

/// One field of a verify diff.
#[derive(Debug, Clone)]
pub struct FieldDiff {
    pub field: String,
    pub card: Option<String>,
    pub live: Option<String>,
    /// match | disagree | card-only | live-only
    pub verdict: String,
}

impl FieldDiff {
    pub fn to_json(&self) -> Value {
        json!({
            "field": self.field,
            "card": self.card,
            "live": self.live,
            "verdict": self.verdict,
        })
    }
}

fn diff(field: &str, card: Option<String>, live: Option<String>) -> FieldDiff {
    let verdict = match (&card, &live) {
        (Some(c), Some(l)) if c == l => "match",
        (Some(_), Some(_)) => "disagree",
        (Some(_), None) => "card-only",
        (None, Some(_)) => "live-only",
        (None, None) => "match",
    };
    FieldDiff {
        field: field.to_string(),
        card,
        live,
        verdict: verdict.to_string(),
    }
}

/// Diff a member's committed card against its live surface,
/// field by field. Pure: the caller fetches the surface.
pub fn verify(member: &Member, live: &LiveSurface) -> Vec<FieldDiff> {
    let mut out = Vec::new();
    let Some(card) = member.card.value.as_ref() else {
        return out;
    };
    let params = extension_params(card);
    // Server identity. Card names are display titles ("Ache")
    // where serverInfo names are machine names ("ache"): the
    // comparison is case-insensitive, the reported values are
    // the originals.
    let card_name = card.get("name").and_then(Value::as_str).map(str::to_string);
    let live_name = if live.server_name.is_empty() {
        None
    } else {
        Some(live.server_name.clone())
    };
    let name_verdict = match (&card_name, &live_name) {
        (Some(c), Some(l)) if c.eq_ignore_ascii_case(l) => "match",
        (Some(_), Some(_)) => "disagree",
        (Some(_), None) => "card-only",
        (None, Some(_)) => "live-only",
        (None, None) => "match",
    };
    out.push(FieldDiff {
        field: "server.name".to_string(),
        card: card_name,
        live: live_name,
        verdict: name_verdict.to_string(),
    });
    // Version: card vs live serverInfo, and card vs server.json.
    let live_version = if live.server_version.is_empty() {
        None
    } else {
        Some(live.server_version.clone())
    };
    out.push(diff(
        "version (card vs live)",
        card.get("version")
            .and_then(Value::as_str)
            .map(str::to_string),
        live_version.clone(),
    ));
    if let Some(sj) = &member.server_json {
        out.push(diff(
            "version (card vs server.json)",
            card.get("version")
                .and_then(Value::as_str)
                .map(str::to_string),
            sj.get("version")
                .and_then(Value::as_str)
                .map(str::to_string),
        ));
        out.push(diff(
            "registryName (card vs server.json)",
            params
                .and_then(|p| p.get("registryName"))
                .and_then(Value::as_str)
                .map(str::to_string),
            sj.get("name").and_then(Value::as_str).map(str::to_string),
        ));
    }
    // Invocation command must be the binary actually spawned.
    out.push(diff(
        "invocation.command",
        params
            .and_then(|p| p.get("invocation"))
            .and_then(|i| i.get("command"))
            .and_then(Value::as_str)
            .map(str::to_string),
        Some(live.invoked_command.clone()),
    ));
    out.push(diff(
        "invocation.protocolEra",
        params
            .and_then(|p| p.get("invocation"))
            .and_then(|i| i.get("protocolEra"))
            .and_then(Value::as_str)
            .map(str::to_string),
        Some(live.protocol_version.clone()),
    ));
    // Tool surface: set diff in both directions.
    let declared = declared_tools(card);
    let live_tools: BTreeSet<String> = live.tools.iter().map(|t| t.name.clone()).collect();
    for t in live_tools.difference(&declared) {
        out.push(FieldDiff {
            field: format!("tool {t}"),
            card: None,
            live: Some("served".to_string()),
            verdict: "live-only".to_string(),
        });
    }
    for t in declared.difference(&live_tools) {
        out.push(FieldDiff {
            field: format!("tool {t}"),
            card: Some("declared".to_string()),
            live: None,
            verdict: "card-only".to_string(),
        });
    }
    if declared == live_tools {
        out.push(FieldDiff {
            field: "tools (set)".to_string(),
            card: Some(format!("{} tools", declared.len())),
            live: Some(format!("{} tools", live_tools.len())),
            verdict: "match".to_string(),
        });
    }
    out
}

/// Whether a verify diff set counts as agreement: every field
/// a match.
pub fn agrees(diffs: &[FieldDiff]) -> bool {
    diffs.iter().all(|d| d.verdict == "match")
}

/// Rebuild a member's card from its live surface. The existing
/// card (when present) donates its prose — description,
/// provider, documentationUrl, skill groupings for surviving
/// tools; every machine-checked field is regenerated and the
/// result is stamped per the repo standard §5.
pub fn build_card(
    member: &Member,
    live: &LiveSurface,
    source_commit: &str,
    date: &str,
    generator: &str,
) -> Value {
    let existing = member.card.value.clone().unwrap_or_else(|| json!({}));
    let live_tools: BTreeSet<String> = live.tools.iter().map(|t| t.name.clone()).collect();
    let tool_desc: BTreeMap<String, String> = live
        .tools
        .iter()
        .map(|t| (t.name.clone(), t.description.clone()))
        .collect();

    // Skill groupings: keep the existing groups for surviving
    // tools; ungrouped live tools collect into one named group.
    let mut skills: Vec<Value> = Vec::new();
    let mut grouped: BTreeSet<String> = BTreeSet::new();
    for (id, name, desc, tools) in declared_groups(&existing) {
        let surviving: Vec<String> = tools.intersection(&live_tools).cloned().collect();
        if surviving.is_empty() {
            continue;
        }
        for t in &surviving {
            grouped.insert(t.clone());
        }
        let prose = desc.split('(').next().unwrap_or("").trim().to_string();
        let prose = if prose.is_empty() {
            format!("Tools: {}", surviving.join(", "))
        } else {
            format!(
                "{} ({}).",
                prose.trim_end_matches('.'),
                surviving.join(", ")
            )
        };
        skills.push(json!({
            "id": id,
            "name": name,
            "description": prose,
            "tags": ["mcp"],
        }));
    }
    let ungrouped: Vec<String> = live_tools.difference(&grouped).cloned().collect();
    if !ungrouped.is_empty() {
        let desc = ungrouped
            .iter()
            .map(|t| {
                let d = tool_desc.get(t).cloned().unwrap_or_default();
                let first = d.split('.').next().unwrap_or("").trim();
                if first.is_empty() {
                    t.clone()
                } else {
                    format!("{t}: {first}")
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
        skills.push(json!({
            "id": format!("{}-surface", member.name),
            "name": format!("{} surface", member.name),
            "description": format!("{} ({}).", desc, ungrouped.join(", ")),
            "tags": ["mcp"],
        }));
    }
    if skills.is_empty() {
        // A server with live tools but no prior grouping: one
        // group per tool keeps the card honest and complete.
        for t in &live_tools {
            let d = tool_desc.get(t).cloned().unwrap_or_default();
            skills.push(json!({
                "id": t,
                "name": t,
                "description": format!("{} ({}).", d.split('.').next().unwrap_or(t), t),
                "tags": ["mcp"],
            }));
        }
    }

    let version = if !live.server_version.is_empty() {
        live.server_version.clone()
    } else {
        member
            .server_json
            .as_ref()
            .and_then(|sj| sj.get("version"))
            .and_then(Value::as_str)
            .unwrap_or("0.0.0")
            .to_string()
    };
    let registry_name = member
        .server_json
        .as_ref()
        .and_then(|sj| sj.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            extension_params(&existing)
                .and_then(|p| p.get("registryName"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let mut params = json!({
        "implementation": "rmcp",
        "interface": "mcp",
        "invocation": {
            "args": live.invoked_args,
            "command": live.invoked_command,
            "protocolEra": live.protocol_version,
            "transport": live.transport,
        },
        "tools": live_tools.iter().collect::<Vec<_>>(),
        "generatedFrom": {
            "sourceCommit": source_commit,
            "date": date,
            "generator": generator,
        },
    });
    if let Some(rn) = &registry_name {
        params["registryName"] = json!(rn);
    }
    if live.transport == "socket-activated"
        && let Some(sock) = &live.socket_path
    {
        params["invocation"]["socket"] = json!(sock);
    }
    // Every other key in the existing params is hand-authored
    // (an a2a block, a profiles list): carry it over unchanged.
    if let (Some(old), Some(new)) = (extension_params(&existing), params.as_object_mut()) {
        for (key, value) in old {
            new.entry(key.as_str()).or_insert_with(|| value.clone());
        }
    }
    let name = existing
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            let mut n = live.server_name.clone();
            if let Some(first) = n.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            n
        });
    let description = existing
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            member
                .server_json
                .as_ref()
                .and_then(|sj| sj.get("description"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("{name} — NTRanch fleet member (card regenerated by bespoke)."));
    let mut card = json!({
        "name": name,
        "description": description,
        "version": version,
        "capabilities": {
            "extensions": [{
                "uri": MCP_EXTENSION_URI,
                "required": false,
                "description": EXTENSION_DESCRIPTION,
                "params": params,
            }],
            "pushNotifications": false,
            "streaming": false,
        },
        "defaultInputModes": ["application/json"],
        "defaultOutputModes": ["application/json"],
        "skills": skills,
        "supportedInterfaces": [{
            "url": live.invoked_command,
            "protocolBinding": MCP_EXTENSION_URI,
            "protocolVersion": "1.0",
        }],
    });
    if let Some(provider) = existing.get("provider") {
        card["provider"] = provider.clone();
    }
    if let Some(doc) = existing.get("documentationUrl") {
        card["documentationUrl"] = doc.clone();
    }
    card
}

/// Stamp (or re-stamp) a server.json with the generated-from
/// provenance object (repo standard §5). Both the top-level
/// version and `packages[0].version` follow the live surface
/// when known, so the package entry cannot drift from the
/// binary that was actually inspected.
pub fn stamp_server_json(
    existing: &Value,
    live: &LiveSurface,
    registry_name: &str,
    source_commit: &str,
    date: &str,
    generator: &str,
) -> Value {
    let mut out = existing.clone();
    if !live.server_version.is_empty() {
        out["version"] = json!(live.server_version);
        if let Some(package) = out
            .get_mut("packages")
            .and_then(Value::as_array_mut)
            .and_then(|packages| packages.first_mut())
            .and_then(Value::as_object_mut)
        {
            package.insert("version".to_string(), json!(live.server_version));
        }
    }
    let key = format!("{registry_name}/generated-from");
    let stamp = json!({
        "sourceCommit": source_commit,
        "date": date,
        "generator": generator,
    });
    let meta = out
        .as_object_mut()
        .expect("server.json is an object")
        .entry("_meta".to_string())
        .or_insert_with(|| json!({}));
    let meta = meta.as_object_mut().expect("_meta is an object");
    let provided = meta
        .entry("io.modelcontextprotocol.registry/publisher-provided".to_string())
        .or_insert_with(|| json!({}));
    if let Some(obj) = provided.as_object_mut() {
        obj.insert(key, stamp);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_tools_from_parentheticals() {
        let card = json!({
            "skills": [
                {"id": "a", "name": "A", "description": "Do things (alpha_one, alpha_two)."},
                {"id": "b", "name": "B", "description": "Other (beta_one)."},
                {"id": "c", "name": "C", "description": "No tools here (just prose, really)."}
            ]
        });
        let tools = declared_tools(&card);
        assert!(tools.contains("alpha_one"));
        assert!(tools.contains("alpha_two"));
        assert!(tools.contains("beta_one"));
        assert_eq!(tools.len(), 3);
    }

    #[test]
    fn declared_tools_prefers_explicit_array() {
        let card = json!({
            "capabilities": {"extensions": [{"params": {"tools": ["x_one", "x_two"]}}]},
            "skills": [{"id": "a", "name": "A", "description": "Prose (ignored_tool)."}]
        });
        let tools = declared_tools(&card);
        assert_eq!(tools.len(), 2);
        assert!(tools.contains("x_one"));
    }

    #[test]
    fn declared_tools_ignores_prose_parentheticals() {
        // Regression fixture for the torori phantom defect: the
        // dsp-sfx and comp-assembly descriptions enumerate the
        // skills' *objects* in mid-prose parentheticals; only
        // the trailing tool lists are declarations.
        let card = json!({
            "skills": [
                {"id": "dsp-sfx", "name": "DSP SFX", "description": "Render deterministic DSP instruments (impact, wet_layer, friction, bed, room_tone) to 48 kHz master WAVs with manifests (torori_sfx_render)."},
                {"id": "comp", "name": "Comp", "description": "Route C composition assembly: base plus gained/offset layers (file, generated, library, sfx), deterministic 48 kHz mix (torori_comp_assemble)."},
                {"id": "gov", "name": "Gov", "description": "Governed enrolment: manifest-grade provenance required (source_workflow, record, date), the document must match a cell already in the tree."}
            ]
        });
        let tools = declared_tools(&card);
        assert_eq!(tools.len(), 2, "declared: {tools:?}");
        assert!(tools.contains("torori_sfx_render"));
        assert!(tools.contains("torori_comp_assemble"));
    }

    #[test]
    fn declared_tools_keeps_mid_text_tool_lists() {
        // The cure must not starve cards whose groups carry
        // several lists per description: a mid-text list of
        // compound snake_case names, and a single-name
        // parenthetical, are both declarations.
        let card = json!({
            "skills": [
                {"id": "cfg", "name": "Cfg", "description": "Parse, validate, plan, and apply configs (config_parse, config_validate, config_plan, config_apply). Planning is a pure dry run."},
                {"id": "scene", "name": "Scene", "description": "Render a config as a 3D graph (scene3d) and run the composed positive control (selftest)."}
            ]
        });
        let tools = declared_tools(&card);
        assert_eq!(tools.len(), 6, "declared: {tools:?}");
        assert!(tools.contains("config_parse"));
        assert!(tools.contains("scene3d"));
        assert!(tools.contains("selftest"));
    }

    fn live_with_version(version: &str) -> LiveSurface {
        LiveSurface {
            server_name: "netorare".to_string(),
            server_version: version.to_string(),
            protocol_version: "2025-06-18".to_string(),
            session: "initialize".to_string(),
            transport: "stdio".to_string(),
            invoked_command: "/opt/netorare/bin/netorare".to_string(),
            invoked_args: Vec::new(),
            socket_path: None,
            tools: Vec::new(),
        }
    }

    #[test]
    fn stamp_restamps_package_version_from_live() {
        // The netorare finding (TASKS-BUILD-RECORD, 2026-12-10):
        // regeneration restamped the top-level version from the
        // live binary but carried packages[0].version from the
        // seed, so the pair drifted until corrected by hand in
        // three copies. The stamp must source BOTH version fields
        // from the live surface.
        let sj = json!({
            "name": "io.github.NTRanch/netorare",
            "version": "0.4.0",
            "packages": [{
                "identifier": "netorare",
                "registryType": "cargo",
                "transport": {"type": "stdio"},
                "version": "0.4.0"
            }]
        });
        let live = live_with_version("0.6.0");
        let out = stamp_server_json(
            &sj,
            &live,
            "io.github.NTRanch/netorare",
            "abc1234",
            "2026-12-10",
            "bespoke test",
        );
        assert_eq!(out["version"], json!("0.6.0"));
        assert_eq!(out["packages"][0]["version"], json!("0.6.0"));
    }

    #[test]
    fn stamp_without_live_version_leaves_versions_untouched() {
        // No live surface, no invention: both version fields keep
        // the seed values rather than being rewritten or dropped.
        let sj = json!({
            "name": "io.github.NTRanch/netorare",
            "version": "0.4.0",
            "packages": [{"identifier": "netorare", "registryType": "cargo", "version": "0.4.0"}]
        });
        let live = live_with_version("");
        let out = stamp_server_json(
            &sj,
            &live,
            "io.github.NTRanch/netorare",
            "abc1234",
            "2026-12-10",
            "bespoke test",
        );
        assert_eq!(out["version"], json!("0.4.0"));
        assert_eq!(out["packages"][0]["version"], json!("0.4.0"));
    }

    #[test]
    fn stamp_without_packages_still_restamps_top_level() {
        // Members whose server.json carries no packages array
        // (bespoke itself) stamp exactly as before.
        let sj = json!({"name": "io.github.NTRanch/bespoke", "version": "0.3.0"});
        let live = live_with_version("0.4.0");
        let out = stamp_server_json(
            &sj,
            &live,
            "io.github.NTRanch/bespoke",
            "abc1234",
            "2026-12-10",
            "bespoke test",
        );
        assert_eq!(out["version"], json!("0.4.0"));
        assert!(out.get("packages").is_none());
    }
}
