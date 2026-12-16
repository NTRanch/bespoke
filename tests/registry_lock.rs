//! G1 store-lock battery (ASTRA 6.3 audit G1, 2026-12-16): the
//! registry store is one JSON document mutated by
//! load→modify→save. The lifecycle G1 wires sends every lane's
//! close-out into that one store, and lane closes cluster —
//! concurrent writers must not lose each other's registrations
//! or receipts. These tests race writers against one store and
//! read the store document back: every writer's work must
//! survive. Plus the fail-closed contract: a held lock refuses
//! a writer with BSP-REG-LOCK, named, after a bounded wait —
//! never a silent wait, never a torn store.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};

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
            "owner": "lane:g1-lock-test",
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

fn submit_pass(cfg: &Config, id: &str, card: &Value, record: &Path) -> Value {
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
                "population": 5,
                "examined": 5,
                "target_nonempty": true,
            },
        }),
    )
    .expect("gate status")
}

/// The store document itself, read back from disk.
fn store_doc(dir: &Path) -> Value {
    let text = fs::read_to_string(dir.join("state").join("artifact-registry.json"))
        .expect("store doc");
    serde_json::from_str(&text).expect("store json")
}

#[test]
fn concurrent_registrations_all_survive() {
    let dir = fixture("lock-race");
    let cfg = cfg_for(&dir);
    let root = dir.join("art");
    write(&root.join("a.txt"), "alpha\n");
    // Prefill: a fat store makes each load→modify→save cycle
    // slow, which is exactly when the race bites.
    for i in 0..150 {
        register_census(&cfg, &sid(&format!("census:pre-{i}")), &root);
    }
    const THREADS: usize = 16;
    const PER_THREAD: usize = 6;
    let barrier = Arc::new(Barrier::new(THREADS));
    let cfg = Arc::new(cfg);
    let mut handles = Vec::new();
    for t in 0..THREADS {
        let cfg = Arc::clone(&cfg);
        let barrier = Arc::clone(&barrier);
        let root = root.clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for i in 0..PER_THREAD {
                register_census(&cfg, &sid(&format!("census:race-{t}-{i}")), &root);
            }
        }));
    }
    for h in handles {
        h.join().expect("writer thread");
    }
    let doc = store_doc(&dir);
    let ids: Vec<&str> = doc["artefacts"]
        .as_array()
        .expect("artefacts")
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert_eq!(
        ids.len(),
        150 + THREADS * PER_THREAD,
        "the store must hold every registration exactly once"
    );
    for t in 0..THREADS {
        for i in 0..PER_THREAD {
            let id = sid(&format!("census:race-{t}-{i}"));
            assert!(
                ids.contains(&id.as_str()),
                "registration {id} was lost to a concurrent writer"
            );
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_receipt_submissions_all_survive() {
    let dir = fixture("lock-receipts");
    let cfg = cfg_for(&dir);
    let root = dir.join("art");
    write(&root.join("a.txt"), "alpha\n");
    const N: usize = 12;
    // Register N artefacts and their binding records up front
    // (single-threaded), then race the receipt submissions.
    let mut jobs = Vec::new();
    for i in 0..N {
        let id = sid(&format!("census:rc-{i}"));
        let card = register_census(&cfg, &id, &root);
        let record = sealed_record(
            &dir,
            &format!("rc-{i}.md"),
            &id,
            card["manifest_digest"].as_str().unwrap(),
        );
        jobs.push((id, card, record));
    }
    let barrier = Arc::new(Barrier::new(N));
    let cfg = Arc::new(cfg);
    let mut handles = Vec::new();
    for (id, card, record) in jobs {
        let cfg = Arc::clone(&cfg);
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            submit_pass(&cfg, &id, &card, &record)
        }));
    }
    for h in handles {
        let status = h.join().expect("receipt thread");
        assert_eq!(status["status"], json!("admitted"), "{status}");
    }
    let doc = store_doc(&dir);
    assert_eq!(
        doc["receipts"].as_array().expect("receipts").len(),
        N,
        "every submitted receipt must survive in the store"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn held_lock_refuses_writer_with_named_error() {
    let dir = fixture("lock-held");
    let cfg = cfg_for(&dir);
    let root = dir.join("art");
    write(&root.join("a.txt"), "alpha\n");
    // Plant a held lock, as a live writer in another process
    // would hold it.
    let state = dir.join("state");
    fs::create_dir_all(&state).expect("state dir");
    write(&state.join("artifact-registry.lock"), "999999\n");
    let err = ops::artifact_register(
        &cfg,
        &json!({
            "id": sid("census:held"),
            "class": "census",
            "version": "0.1.0",
            "root": root.display().to_string(),
            "owner": "lane:g1-lock-test",
            "origin": "fixture",
            "producer_identity": "test",
            "producer_revision": "1",
            "content_label": bespoke::adapt::LABEL_SCOPE,
        }),
    )
    .expect_err("register must refuse while the store lock is held");
    assert_eq!(err.code, "BSP-REG-LOCK", "{}", err.message);
    let _ = fs::remove_dir_all(&dir);
}
