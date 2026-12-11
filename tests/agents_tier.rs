//! Phase 3 of the atomic .agents cutover: the base-tier census
//! check flipped from `.ai/` to `.agents/`.
//!
//! Half validation, half adversarial, over fixture mirrors:
//! - `.agents/` with its memory tree passes as the standard home.
//! - `.ai/` only is a distinct legacy-pending-sweep finding,
//!   never the old "missing" finding.
//! - BOTH present passes (transitional dual presence).
//! - Neither present keeps the missing finding, naming `.agents/`.
//! - Adversarial: an `.agents/` dir without its memory tree does
//!   NOT pass as standard; a `.agents/memory` that is a regular
//!   file does NOT pass either; an `.ai` regular file is not a
//!   legacy tree.

use std::path::{Path, PathBuf};

use bespoke::ops;

fn fixture_root(tag: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("bespoke-agents-tier-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn mkdir(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
}

// ---------- validation half ----------

#[test]
fn agents_with_memory_tree_passes_as_standard() {
    let root = fixture_root("std");
    mkdir(&root.join(".agents").join("memory"));
    assert_eq!(ops::agents_tier_entry("alpha", &root), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ai_only_is_legacy_pending_sweep_not_missing() {
    let root = fixture_root("legacy");
    mkdir(&root.join(".ai").join("memory"));
    let entry = ops::agents_tier_entry("alpha", &root).expect("legacy finding");
    assert_eq!(entry["kind"], "repo-tier-legacy");
    assert_eq!(entry["member"], "alpha");
    let detail = entry["detail"].as_str().unwrap();
    assert!(detail.contains("legacy-pending-sweep"), "{detail}");
    assert!(
        !detail.contains("missing"),
        "legacy is not missing: {detail}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn both_present_passes_as_standard() {
    let root = fixture_root("both");
    mkdir(&root.join(".agents").join("skills"));
    mkdir(&root.join(".ai").join("memory"));
    assert_eq!(ops::agents_tier_entry("alpha", &root), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn neither_present_is_missing_naming_agents() {
    let root = fixture_root("neither");
    let entry = ops::agents_tier_entry("alpha", &root).expect("missing finding");
    assert_eq!(entry["kind"], "repo-tier");
    let detail = entry["detail"].as_str().unwrap();
    assert!(detail.contains(".agents/ missing"), "{detail}");
    assert!(
        !detail.contains(".ai/"),
        "missing names .agents only: {detail}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ---------- adversarial half ----------

#[test]
fn agents_without_memory_tree_does_not_pass() {
    let root = fixture_root("nomem");
    mkdir(&root.join(".agents").join("skills"));
    let entry = ops::agents_tier_entry("alpha", &root).expect("incomplete finding");
    assert_eq!(entry["kind"], "repo-tier");
    let detail = entry["detail"].as_str().unwrap();
    assert!(detail.contains(".agents/memory missing"), "{detail}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn agents_memory_as_a_file_does_not_pass() {
    let root = fixture_root("memfile");
    mkdir(&root.join(".agents"));
    std::fs::write(root.join(".agents").join("memory"), "not a tree").unwrap();
    let entry = ops::agents_tier_entry("alpha", &root).expect("incomplete finding");
    assert_eq!(entry["kind"], "repo-tier");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ai_as_a_file_is_not_a_legacy_tree() {
    let root = fixture_root("aifile");
    std::fs::write(root.join(".ai"), "not a tree").unwrap();
    let entry = ops::agents_tier_entry("alpha", &root).expect("missing finding");
    assert_eq!(entry["kind"], "repo-tier");
    let detail = entry["detail"].as_str().unwrap();
    assert!(detail.contains(".agents/ missing"), "{detail}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn legacy_finding_kind_is_distinct_from_missing_kind() {
    let legacy_root = fixture_root("klegacy");
    mkdir(&legacy_root.join(".ai"));
    let legacy = ops::agents_tier_entry("alpha", &legacy_root).unwrap();
    let missing_root = fixture_root("kmissing");
    let missing = ops::agents_tier_entry("alpha", &missing_root).unwrap();
    assert_ne!(legacy["kind"], missing["kind"]);
    assert_ne!(legacy["detail"], missing["detail"]);
    let _ = std::fs::remove_dir_all(&legacy_root);
    let _ = std::fs::remove_dir_all(&missing_root);
}
