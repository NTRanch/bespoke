//! Skill census and verification: every skill in the
//! NSFW-side corpus — the NTRanch mirrors' `skills/` dirs and
//! any configured corpus roots — present, well-formed against
//! the Agent Skills format, and checked for the surfaces it
//! names.
//!
//! Well-formedness (Agent Skills): a `SKILL.md` whose YAML
//! frontmatter carries `name` (lowercase alnum + hyphens, ≤64
//! chars, equal to the parent directory name) and
//! `description` (non-empty, ≤1024 chars).
//!
//! Surface check: a skill "names" a tool when the tool's exact
//! name appears in its body. Referenced tools are resolved
//! against the union of bespoke's fleet's card-declared
//! surfaces; backticked snake_case tokens that resolve to
//! nothing are reported as *candidate* dead references (a
//! candidate, not a verdict — prose names many things that are
//! not tools).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::Config;
use crate::fleet;

#[derive(Debug, Clone)]
pub struct SkillFacts {
    pub name: String,
    pub dir_name: String,
    pub path: PathBuf,
    /// corpus root tag | repo:<repo>
    pub home: String,
    pub frontmatter_ok: bool,
    pub issues: Vec<String>,
    pub description_len: usize,
}

/// Split a SKILL.md into (frontmatter, body). Frontmatter is
/// the `---`-delimited block at the very start of the file.
pub fn split_frontmatter(text: &str) -> Option<(String, String)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    let frontmatter = rest[..end].to_string();
    let body = rest[end + 4..].to_string();
    Some((frontmatter, body))
}

/// Read one top-level scalar from a frontmatter block, joining
/// folded continuation lines (indented lines that follow).
pub fn frontmatter_scalar(frontmatter: &str, key: &str) -> Option<String> {
    let mut lines = frontmatter.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(value) = line.strip_prefix(&format!("{key}:")) {
            let mut value = value.trim().to_string();
            if value == ">" || value == ">-" || value == "|" || value == "|-" {
                value = String::new();
            }
            let mut parts = vec![value];
            while let Some(next) = lines.peek() {
                if next.starts_with(' ') || next.starts_with('\t') {
                    parts.push(lines.next().unwrap().trim().to_string());
                } else {
                    break;
                }
            }
            let joined = parts.join(" ").trim().to_string();
            let unquoted = joined
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| joined.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .map(str::to_string)
                .unwrap_or(joined);
            return Some(unquoted);
        }
    }
    None
}

/// Validate one skill directory's SKILL.md.
pub fn inspect_skill(path: &Path, home: &str) -> SkillFacts {
    let dir_name = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut issues = Vec::new();
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            return SkillFacts {
                name: dir_name.clone(),
                dir_name,
                path: path.to_path_buf(),
                home: home.to_string(),
                frontmatter_ok: false,
                issues: vec![format!("unreadable: {e}")],
                description_len: 0,
            };
        }
    };
    let (name, description_len, ok) = match split_frontmatter(&text) {
        Some((fm, _body)) => {
            let name = frontmatter_scalar(&fm, "name");
            let desc = frontmatter_scalar(&fm, "description");
            let mut ok = true;
            match &name {
                None => {
                    issues.push("frontmatter has no name".to_string());
                    ok = false;
                }
                Some(n) => {
                    if n.len() > 64 {
                        issues.push(format!("name exceeds 64 chars ({})", n.len()));
                        ok = false;
                    }
                    if !n
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                        || n.starts_with('-')
                        || n.ends_with('-')
                        || n.contains("--")
                    {
                        issues.push(format!("name is not Agent Skills charset: {n}"));
                        ok = false;
                    }
                    if *n != dir_name {
                        issues.push(format!("name {n} != directory {dir_name}"));
                        ok = false;
                    }
                }
            }
            let dlen = desc.as_ref().map_or(0, |d| d.len());
            match &desc {
                None => {
                    issues.push("frontmatter has no description".to_string());
                    ok = false;
                }
                Some(d) => {
                    if d.is_empty() {
                        issues.push("description is empty".to_string());
                        ok = false;
                    }
                    if d.len() > 1024 {
                        issues.push(format!("description exceeds 1024 chars ({})", d.len()));
                        ok = false;
                    }
                }
            }
            (name.unwrap_or_else(|| dir_name.clone()), dlen, ok)
        }
        None => {
            issues.push("no YAML frontmatter block".to_string());
            (dir_name.clone(), 0, false)
        }
    };
    SkillFacts {
        name,
        dir_name,
        path: path.to_path_buf(),
        home: home.to_string(),
        frontmatter_ok: ok,
        issues,
        description_len,
    }
}

fn census_root(root: &Path, home: &str, out: &mut Vec<SkillFacts>) {
    if let Ok(read) = std::fs::read_dir(root) {
        let mut dirs: Vec<PathBuf> = read.flatten().map(|d| d.path()).collect();
        dirs.sort();
        for dir in dirs {
            let skill_md = dir.join("SKILL.md");
            if skill_md.exists() {
                out.push(inspect_skill(&skill_md, home));
            }
        }
    }
}

/// Every skill in scope: the configured corpus roots, plus
/// every NTRanch mirror repo's `skills/` dir (the NSFW-side
/// corpus lives with its games and members).
pub fn census(cfg: &Config) -> Vec<SkillFacts> {
    let mut out = Vec::new();
    for root in &cfg.skills_roots {
        census_root(root, "custom-skills", &mut out);
    }
    if let Ok(read) = std::fs::read_dir(&cfg.mirror_root) {
        let mut repos: Vec<PathBuf> = read
            .flatten()
            .map(|d| d.path())
            .filter(|p| p.is_dir())
            .collect();
        repos.sort();
        for repo in repos {
            let skills_dir = repo.join("skills");
            if skills_dir.is_dir() {
                let repo_name = repo
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                census_root(&skills_dir, &format!("repo:{repo_name}"), &mut out);
            }
        }
    }
    out
}

/// The fleet's known tool universe: tool name → owning members
/// (from card-declared surfaces), plus bespoke's own tools.
pub fn tool_universe(cfg: &Config) -> BTreeMap<String, BTreeSet<String>> {
    let mut universe: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let fleet_facts = fleet::discover(cfg);
    for member in &fleet_facts.members {
        if let Some(card) = &member.card.value {
            for tool in crate::card::declared_tools(card) {
                universe
                    .entry(tool)
                    .or_default()
                    .insert(member.name.clone());
            }
        }
    }
    for tool in crate::ops::OWN_TOOLS {
        universe
            .entry(tool.to_string())
            .or_default()
            .insert("bespoke".to_string());
    }
    universe
}

/// Backticked tokens that look like tool names (snake_case with
/// at least one underscore) — the candidate-reference scan.
fn backticked_tool_like(body: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for span in body.split('`') {
        let token = span.trim();
        if token.contains('_')
            && token.len() >= 5
            && token.len() <= 80
            && token
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            && token.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        {
            out.insert(token.to_string());
        }
    }
    out
}

/// Verify one skill: format facts + the surfaces it names.
pub fn verify(cfg: &Config, facts: &SkillFacts) -> Value {
    let universe = tool_universe(cfg);
    let body = std::fs::read_to_string(&facts.path).unwrap_or_default();
    let mut referenced: Vec<Value> = Vec::new();
    for (tool, owners) in &universe {
        if body.contains(tool.as_str()) {
            referenced.push(json!({
                "tool": tool,
                "owners": owners.iter().collect::<Vec<_>>(),
            }));
        }
    }
    let candidates: Vec<String> = backticked_tool_like(&body)
        .into_iter()
        .filter(|t| !universe.contains_key(t))
        .collect();
    json!({
        "skill": facts.name,
        "path": facts.path.display().to_string(),
        "home": facts.home,
        "format_ok": facts.frontmatter_ok,
        "issues": facts.issues,
        "referenced_tools": referenced,
        "unresolved_candidates": candidates,
        "verdict": if facts.frontmatter_ok { "well-formed" } else { "malformed" },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_scalars_parse() {
        let fm = "name: local-demo\ndescription: A folded\n  description line.\nversion: 1\n";
        assert_eq!(
            frontmatter_scalar(fm, "name").as_deref(),
            Some("local-demo")
        );
        assert_eq!(
            frontmatter_scalar(fm, "description").as_deref(),
            Some("A folded description line.")
        );
    }

    #[test]
    fn split_requires_leading_block() {
        assert!(split_frontmatter("no frontmatter\n").is_none());
        let (fm, body) = split_frontmatter("---\nname: x\n---\nbody\n").unwrap();
        assert!(fm.contains("name: x"));
        assert!(body.contains("body"));
    }

    #[test]
    fn backticked_scan_finds_tool_like_tokens() {
        let found = backticked_tool_like("call `alpha_one` then `not-a-tool` and `x`");
        assert!(found.contains("alpha_one"));
        assert_eq!(found.len(), 1);
    }
}
