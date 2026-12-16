//! V1 adversarial battery (ASTRA 6.3 audit §V, the cases
//! V1 owns): a zero-population census pass cannot satisfy
//! a nonempty target; an unregistered emitted child blocks
//! acceptance; a changed toolchain invalidates downstream
//! receipts — each with its successful control — plus the
//! registry's lane/class rules and receipt-binding refusals.

use std::fs;
use std::path::{Path, PathBuf};

use bespoke::Config;
use bespoke::ops;
use serde_json::{Value, json};

fn fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bespoke-registry-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("fixture root");
    dir
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture dirs");
    }
    fs::write(path, text).expect("fixture write");
}

fn cfg_for(dir: &Path) -> Config {
    Config {
        opt_root: dir.join("opt"),
        roster_path: dir.join("roster.md"),
        mirror_root: dir.join("mirror"),
        catalogue_root: dir.join("boudoir"),
        skills_roots: Vec::new(),
        trim_roots: Vec::new(),
        state_dir: dir.join("state"),
        home: dir.to_path_buf(),
    }
}

fn sid(rest: &str) -> String {
    format!("{}:{rest}", bespoke::adapt::LABEL_SCOPE)
}

fn other_label() -> &'static str {
    if bespoke::adapt::LABEL_SCOPE == "sfw" {
        "nsfw"
    } else {
        "sfw"
    }
}

/// Register a census-class artefact rooted at `root`;
/// returns the card view.
fn register_census(cfg: &Config, id: &str, root: &Path) -> Value {
    ops::artifact_register(
        cfg,
        &json!({
            "id": id,
            "class": "census",
            "version": "0.1.0",
            "root": root.display().to_string(),
            "owner": "lane:v1v2-test",
            "origin": "fixture",
            "producer_identity": "test",
            "producer_revision": "1",
            "content_label": bespoke::adapt::LABEL_SCOPE,
        }),
    )
    .expect("register")
}

/// A sealed record binding `id` at `manifest_digest`.
fn sealed_record(dir: &Path, name: &str, id: &str, manifest_digest: &str) -> PathBuf {
    let body = format!(
        "# Gate record\n\n## run\n\nArtefact: {id}\nManifest: {manifest_digest}\n"
    );
    let path = dir.join(name);
    write(&path, &bespoke::seal::seal_text(&body));
    path
}

fn submit_pass(
    cfg: &Config,
    id: &str,
    card: &Value,
    record: &Path,
    examined: u64,
) -> Value {
    ops::artifact_gate_status(
        cfg,
        &json!({
            "id": id,
            "submit": {
                "gate": "census_coverage_check",
                "gate_revision": "1",
                "result": "pass",
                "manifest_digest": card["manifest_digest"],
                "toolchain_digest": card["toolchain_digest"],
                "record_path": record.display().to_string(),
                "population": examined,
                "examined": examined,
                "target_nonempty": true,
            },
        }),
    )
    .expect("gate status")
}

#[test]
fn valid_receipt_admits_and_zero_population_does_not() {
    let dir = fixture("admit");
    let cfg = cfg_for(&dir);
    let root = dir.join("art");
    write(&root.join("a.txt"), "alpha\n");

    // Control: a real pass over a nonempty examined set.
    let card = register_census(&cfg, &sid("census:one"), &root);
    assert_eq!(card["admission"]["status"], json!("registered"));
    let record = sealed_record(&dir, "r1.md", &sid("census:one"), card["manifest_digest"].as_str().unwrap());
    let status = submit_pass(&cfg, &sid("census:one"), &card, &record, 12);
    assert_eq!(status["status"], json!("admitted"), "{status}");
    assert_eq!(status["gates"][0]["state"], json!("valid"));

    // The adversarial case: examined = 0 against a nonempty
    // target can never satisfy the gate.
    let card2 = register_census(&cfg, &sid("census:two"), &root);
    let record2 = sealed_record(&dir, "r2.md", &sid("census:two"), card2["manifest_digest"].as_str().unwrap());
    let status2 = submit_pass(&cfg, &sid("census:two"), &card2, &record2, 0);
    assert_eq!(status2["status"], json!("registered"), "{status2}");
    assert_eq!(status2["gates"][0]["state"], json!("invalid"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unregistered_child_blocks_acceptance() {
    let dir = fixture("reconcile");
    let cfg = cfg_for(&dir);
    let parent = dir.join("outputs");
    let root = parent.join("art-a");
    write(&root.join("a.txt"), "alpha\n");
    let _ = register_census(&cfg, &sid("census:a"), &root);
    let clean = ops::artifact_reconcile(&cfg, &json!({"roots": [parent.display().to_string()]}))
        .expect("reconcile");
    assert_eq!(clean["blocked"], json!(false), "{clean}");
    // A lane emits a child nobody registered.
    write(&parent.join("stray-child").join("b.txt"), "beta\n");
    let blocked = ops::artifact_reconcile(&cfg, &json!({"roots": [parent.display().to_string()]}))
        .expect("reconcile");
    assert_eq!(blocked["blocked"], json!(true), "{blocked}");
    assert!(
        blocked["unregistered_children"]
            .as_array()
            .expect("list")
            .iter()
            .any(|c| c.as_str().unwrap_or("").contains("stray-child")),
        "{blocked}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn changed_toolchain_invalidates_the_receipt() {
    let dir = fixture("toolchain");
    let cfg = cfg_for(&dir);
    let root = dir.join("art");
    write(&root.join("a.txt"), "alpha\n");
    let toolchain = dir.join("toolchain.txt");
    write(&toolchain, "toolchain v1\n");
    let card = ops::artifact_register(
        &cfg,
        &json!({
            "id": sid("census:tc"),
            "class": "census",
            "root": root.display().to_string(),
            "producer_identity": "test",
            "producer_revision": "1",
            "content_label": bespoke::adapt::LABEL_SCOPE,
            "toolchain_path": toolchain.display().to_string(),
        }),
    )
    .expect("register");
    let record = sealed_record(&dir, "r.md", &sid("census:tc"), card["manifest_digest"].as_str().unwrap());
    let admitted = submit_pass(&cfg, &sid("census:tc"), &card, &record, 5);
    assert_eq!(admitted["status"], json!("admitted"), "{admitted}");
    // The toolchain moves: the receipt was earned under
    // other bytes and stops counting.
    write(&toolchain, "toolchain v2\n");
    let after = ops::artifact_gate_status(&cfg, &json!({"id": sid("census:tc")})).expect("status");
    assert_eq!(after["status"], json!("registered"), "{after}");
    assert_eq!(after["gates"][0]["state"], json!("stale"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unknown_class_and_unlabelled_quarantine_and_other_lane_refused() {
    let dir = fixture("lanes");
    let cfg = cfg_for(&dir);
    let root = dir.join("art");
    write(&root.join("a.txt"), "alpha\n");
    let unknown = ops::artifact_register(
        &cfg,
        &json!({
            "id": sid("mystery:x"),
            "class": "no-such-class",
            "root": root.display().to_string(),
            "content_label": bespoke::adapt::LABEL_SCOPE,
        }),
    )
    .expect("register unknown class");
    assert_eq!(unknown["admission"]["status"], json!("quarantined"));
    let unlabelled = ops::artifact_register(
        &cfg,
        &json!({
            "id": sid("census:unlabelled"),
            "class": "census",
            "root": root.display().to_string(),
        }),
    )
    .expect("register unlabelled");
    assert_eq!(unlabelled["admission"]["status"], json!("quarantined"));
    let refused = ops::artifact_register(
        &cfg,
        &json!({
            "id": sid("census:wronglane"),
            "class": "census",
            "root": root.display().to_string(),
            "content_label": other_label(),
        }),
    );
    assert!(refused.is_err(), "the other lane's label must be refused");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn receipt_evidence_must_bind_and_verify() {
    let dir = fixture("binding");
    let cfg = cfg_for(&dir);
    let root = dir.join("art");
    write(&root.join("a.txt"), "alpha\n");
    let card = register_census(&cfg, &sid("census:bind"), &root);
    let submit = |record: &Path| {
        ops::artifact_gate_status(
            &cfg,
            &json!({
                "id": sid("census:bind"),
                "submit": {
                    "gate": "census_coverage_check",
                    "gate_revision": "1",
                    "result": "pass",
                    "manifest_digest": card["manifest_digest"],
                    "toolchain_digest": card["toolchain_digest"],
                    "record_path": record.display().to_string(),
                    "examined": 3,
                    "target_nonempty": true,
                },
            }),
        )
    };
    // A sealed record that does not carry the digest does
    // not bind: refused at intake, nothing stored.
    let unbound_body = format!("# Gate record\n\n## run\n\nArtefact: {}\nManifest: 0000\n", sid("census:bind"));
    let unbound = dir.join("unbound.md");
    write(&unbound, &bespoke::seal::seal_text(&unbound_body));
    assert!(submit(&unbound).is_err());
    // A record whose seal is tampered with does not verify.
    let good = sealed_record(&dir, "good.md", &sid("census:bind"), card["manifest_digest"].as_str().unwrap());
    let text = fs::read_to_string(&good).expect("read");
    let tampered = dir.join("tampered.md");
    write(&tampered, &text.replacen("Artefact:", "Artefact :", 1));
    assert!(submit(&tampered).is_err());
    // Control: the intact, binding record submits and admits.
    let ok = submit(&good).expect("submit");
    assert_eq!(ok["status"], json!("admitted"), "{ok}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn drifted_bytes_are_not_admitted() {
    let dir = fixture("drift");
    let cfg = cfg_for(&dir);
    let root = dir.join("art");
    write(&root.join("a.txt"), "alpha\n");
    let card = register_census(&cfg, &sid("census:drift"), &root);
    let record = sealed_record(&dir, "r.md", &sid("census:drift"), card["manifest_digest"].as_str().unwrap());
    let admitted = submit_pass(&cfg, &sid("census:drift"), &card, &record, 4);
    assert_eq!(admitted["status"], json!("admitted"));
    write(&root.join("a.txt"), "alpha changed\n");
    let verify = ops::artifact_card_verify(&cfg, &json!({"id": sid("census:drift")})).expect("verify");
    assert_eq!(verify["admission"]["status"], json!("drifted"), "{verify}");
    let _ = fs::remove_dir_all(&dir);
}
