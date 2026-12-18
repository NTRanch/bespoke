//! estate-skill-card/2 emission (NVIDIA standards adaptation
//! plan §3.1; P0's CARD-SCHEMA.md is the schema of record): one
//! card per skill, generated from census facts at census time —
//! never hand-edited, never resident in the skill's tree (D5).
//!
//! State honesty rules, from the schema document:
//! - `governance` is emitted only from a caller-supplied
//!   [`GovernanceData`] record. Census data carries no
//!   governance fields today, so census-emitted cards omit the
//!   block — a generated risk nobody assessed is worse than an
//!   absent one (plan §4.3).
//! - `eval` always carries its state: `dataset` from the evals
//!   checker, `benchmark` `none` — `measured` is issuable only
//!   by the estate eval runner (plan §5.2), which does not
//!   exist yet, so this module never emits it.
//! - `signature` states `oms: absent` until the signing phase
//!   (P2) proves out.
//! - `environment` states tree facts only (flake / lock file
//!   presence); `verification` is `unverified` — set 8's
//!   three-check verification is a separate act this module
//!   does not perform.
//! - `category_state` is `pre-spine` and no category value is
//!   emitted: no category exists in registry data until set
//!   9's spine lands (plan §3.4).
//!
//! Bounds (SEP-2640's limits, plan §1.7): at most
//! `FILES_MAX` files and `FILES_BYTES_MAX` total bytes enter
//! the manifest. A tree past a bound, or one carrying entries
//! that cannot enter a manifest (symlinks, unreadable files),
//! sets the returned truncation flag; the wiring surface
//! reports it beside the card, never silently inside it.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::seal::sha256_hex;

use crate::evals;
use crate::skills::{self, SkillFacts};

/// This twin's Bloch lane-law content label.
pub const CONTENT_LABEL: &str = "nsfw";
/// The no-audit-event sentinel date (see [`build_card`]).
pub const AUDIT_DATE_EPOCH: &str = "1970-01-01";
/// SEP-2640's per-skill resource bound (plan §1.7).
pub const FILES_MAX: usize = 512;
/// SEP-2640's per-skill total size bound, in bytes (16 MiB).
pub const FILES_BYTES_MAX: u64 = 16 * 1024 * 1024;
/// Deepest relative path, in components, that enters a manifest.
pub const PATH_COMPONENTS_MAX: usize = 64;

/// Governance data of record for one skill (plan §3.1). The
/// census has no source for these fields today; a caller that
/// holds them (a registry build with reviewed data) supplies
/// the record, and only then is the block emitted.
#[derive(Debug, Clone)]
pub struct GovernanceData {
    pub owner: String,
    pub license: String,
    pub use_case: String,
    pub geography: String,
    pub risks: Vec<(String, String)>,
    pub output_type: String,
    pub output_format: String,
    pub references: Vec<String>,
}

/// Build the estate-skill-card/2 card for one censused skill.
/// Returns the card and a truncation flag (see module docs).
/// `served_from` is the caller's snapshot identifier, carried
/// verbatim into the card's estate block. `audit_date` is the
/// date stamped into the audit block: the verdict this module
/// emits is always `unaudited` (no audit event exists for the
/// card to date), so the caller supplies the date its own
/// contract allows — a live surface passes the generation
/// date; a surface under a determinism contract (the census
/// export, whose snapshot identity is a hash of content that
/// must not depend on when the export ran) passes
/// `AUDIT_DATE_EPOCH`, the explicit no-audit-event sentinel.
pub fn build_card(
    facts: &SkillFacts,
    served_from: &str,
    audit_date: &str,
    governance: Option<&GovernanceData>,
) -> (Value, bool) {
    let dir = facts.path.parent().map(Path::to_path_buf);
    let (frontmatter, skill_md_sha256) = frontmatter_of(facts);
    let (files, truncated) = match &dir {
        Some(dir) => manifest(dir, &facts.name),
        None => (Vec::new(), true),
    };
    let eval_report = dir
        .as_ref()
        .map(|d| evals::check_evals(d, &facts.name))
        .unwrap_or(Value::Null);
    let dataset = if eval_report["present"] == json!(true) {
        "present"
    } else {
        "absent"
    };
    let mut estate = json!({
        "content_label": CONTENT_LABEL,
        "skill_md_sha256": skill_md_sha256,
        "audit": {"verdict": "unaudited", "date": audit_date},
        "served_from": served_from,
        "category_state": "pre-spine",
        "eval": {"dataset": dataset, "benchmark": "none"},
        "signature": {"oms": "absent"},
        "environment": environment_of(dir.as_deref()),
    });
    if let Some(data) = governance {
        estate["governance"] = governance_json(data);
    }
    let card = json!({
        "uri": format!("skill://{}/SKILL.md", facts.name),
        "frontmatter": frontmatter,
        "files": files,
        "estate": estate,
    });
    (card, truncated)
}

/// The verbatim frontmatter triple the card carries (name,
/// description, license when the SKILL.md declares one), plus
/// the SKILL.md digest. An unreadable SKILL.md yields the
/// census name, an empty description, and the digest of the
/// empty string — the census entry itself already flags the
/// skill malformed; the card stays faithful, never cosmetic.
fn frontmatter_of(facts: &SkillFacts) -> (Value, String) {
    let bytes = std::fs::read(&facts.path).unwrap_or_default();
    let digest = sha256_hex(&bytes);
    let text = String::from_utf8_lossy(&bytes);
    let mut frontmatter = json!({
        "name": facts.name,
        "description": "",
    });
    if let Some((fm, _body)) = skills::split_frontmatter(&text) {
        if let Some(name) = skills::frontmatter_scalar(&fm, "name") {
            frontmatter["name"] = json!(name);
        }
        if let Some(desc) = skills::frontmatter_scalar(&fm, "description") {
            frontmatter["description"] = json!(desc);
        }
        if let Some(license) = skills::frontmatter_scalar(&fm, "license") {
            frontmatter["license"] = json!(license);
        }
    }
    (frontmatter, digest)
}

/// The files[] digest manifest for one skill tree: every
/// regular file, sorted by relative path, each with its
/// SHA-256 and size. Symlinks and special files never enter
/// the manifest (OMS signs regular files; SEP-2640 serves
/// them); any skip or bound sets the truncation flag.
fn manifest(dir: &Path, skill_name: &str) -> (Vec<Value>, bool) {
    let (found, mut truncated) = collect_files(dir);
    let mut files: Vec<Value> = Vec::new();
    let mut total_bytes: u64 = 0;
    for (rel, path) in found {
        if files.len() >= FILES_MAX {
            truncated = true;
            break;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            truncated = true;
            continue;
        };
        total_bytes = total_bytes.saturating_add(bytes.len() as u64);
        if total_bytes > FILES_BYTES_MAX {
            truncated = true;
            break;
        }
        files.push(json!({
            "uri": format!("skill://{skill_name}/{rel}"),
            "digest": format!("sha256:{}", sha256_hex(&bytes)),
            "size": bytes.len(),
        }));
    }
    (files, truncated)
}

/// Enumerate a skill tree's regular files as (relative path
/// with `/` separators, full path), sorted by relative path.
/// Iterative, so depth is bounded by `PATH_COMPONENTS_MAX`,
/// not by the call stack.
fn collect_files(dir: &Path) -> (Vec<(String, PathBuf)>, bool) {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let mut skipped = false;
    let mut stack: Vec<PathBuf> = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&current) else {
            skipped = true;
            continue;
        };
        let mut entries: Vec<std::fs::DirEntry> = read.flatten().collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let Ok(file_type) = entry.file_type() else {
                skipped = true;
                continue;
            };
            let entry = entry.path();
            if file_type.is_dir() {
                stack.push(entry);
            } else if file_type.is_file() {
                let Ok(rel_path) = entry.strip_prefix(dir) else {
                    skipped = true;
                    continue;
                };
                let components: Vec<String> = rel_path
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                if components.len() > PATH_COMPONENTS_MAX {
                    skipped = true;
                    continue;
                }
                found.push((components.join("/"), entry));
            } else {
                skipped = true;
            }
        }
    }
    found.sort();
    (found, skipped)
}

/// The environment block from tree facts only (see module
/// docs): flake / lock presence, verification unclaimed.
fn environment_of(dir: Option<&Path>) -> Value {
    let has = |name: &str| dir.is_some_and(|d| d.join(name).is_file());
    json!({
        "flake": if has("flake.nix") { "present" } else { "absent" },
        "lock": if has("flake.lock") { "committed" } else { "absent" },
        "verification": "unverified",
    })
}

fn governance_json(data: &GovernanceData) -> Value {
    let risks: Vec<Value> = data
        .risks
        .iter()
        .map(|(risk, mitigation)| json!({"risk": risk, "mitigation": mitigation}))
        .collect();
    let mut block = json!({
        "owner": data.owner,
        "license": data.license,
        "use_case": data.use_case,
        "geography": data.geography,
        "risks": risks,
        "output": {"type": data.output_type, "format": data.output_format},
    });
    if !data.references.is_empty() {
        block["references"] = json!(data.references);
    }
    block
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SKILL_MD: &str = "---\nname: fixture-skill\ndescription: A fixture skill.\nlicense: Apache-2.0\n---\nBody.\n";

    fn fixture(test: &str, with_evals: bool) -> (PathBuf, SkillFacts) {
        let dir = std::env::temp_dir().join(format!("skillcard-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), SKILL_MD).unwrap();
        std::fs::write(dir.join("notes.txt"), "notes\n").unwrap();
        if with_evals {
            std::fs::create_dir_all(dir.join("evals")).unwrap();
            let cases: Vec<Value> = (1..=5)
                .map(|i| {
                    let mut case = json!({
                        "id": i,
                        "prompt": format!("prompt {i}"),
                        "expected_output": format!("expected {i}"),
                    });
                    if i == 5 {
                        case["expected_skill"] = Value::Null;
                    } else {
                        case["expected_skill"] = json!("fixture-skill");
                    }
                    case
                })
                .collect();
            let doc = json!({"skill_name": "fixture-skill", "evals": cases});
            std::fs::write(
                dir.join("evals").join("evals.json"),
                serde_json::to_string(&doc).unwrap(),
            )
            .unwrap();
        }
        let facts = SkillFacts {
            name: "fixture-skill".to_string(),
            dir_name: "fixture-skill".to_string(),
            path: dir.join("SKILL.md"),
            home: "custom-skills".to_string(),
            frontmatter_ok: true,
            issues: Vec::new(),
            description_len: 17,
        };
        (dir, facts)
    }

    fn governance() -> GovernanceData {
        GovernanceData {
            owner: "fixture programme".to_string(),
            license: "Apache-2.0".to_string(),
            use_case: "fixture users testing card emission".to_string(),
            geography: "local-fleet".to_string(),
            risks: vec![("fixture risk".to_string(), "fixture mitigation".to_string())],
            output_type: "report".to_string(),
            output_format: "markdown".to_string(),
            references: Vec::new(),
        }
    }

    #[test]
    fn full_data_card_carries_every_block() {
        let (dir, facts) = fixture("full", true);
        let (card, truncated) =
            build_card(&facts, "test-snapshot", "2026-12-17", Some(&governance()));
        assert!(!truncated);
        assert_eq!(card["uri"], json!("skill://fixture-skill/SKILL.md"));
        assert_eq!(card["frontmatter"]["license"], json!("Apache-2.0"));
        assert_eq!(card["files"].as_array().unwrap().len(), 3);
        assert_eq!(
            card["estate"]["skill_md_sha256"],
            json!(sha256_hex(SKILL_MD.as_bytes()))
        );
        assert_eq!(card["estate"]["content_label"], json!(CONTENT_LABEL));
        assert_eq!(
            card["estate"]["governance"]["owner"],
            json!("fixture programme")
        );
        assert_eq!(card["estate"]["eval"]["dataset"], json!("present"));
        assert_eq!(card["estate"]["eval"]["benchmark"], json!("none"));
        assert_eq!(card["estate"]["signature"]["oms"], json!("absent"));
        assert_eq!(card["estate"]["environment"]["flake"], json!("absent"));
        assert_eq!(card["estate"]["category_state"], json!("pre-spine"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_data_card_carries_explicit_states() {
        let (dir, facts) = fixture("bare", false);
        let (card, truncated) = build_card(&facts, "test-snapshot", "2026-12-17", None);
        assert!(!truncated);
        assert!(card["estate"].get("governance").is_none(), "{card}");
        assert_eq!(card["estate"]["eval"]["dataset"], json!("absent"));
        assert_eq!(card["estate"]["eval"]["benchmark"], json!("none"));
        assert_eq!(card["estate"]["signature"]["oms"], json!("absent"));
        assert_eq!(
            card["estate"]["environment"]["verification"],
            json!("unverified")
        );
        assert_eq!(card["files"].as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
