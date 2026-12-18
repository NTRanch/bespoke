//! Twin-cure regression battery (bespoke-twin-cure-20261217):
//! one test per structural sub-defect of record in the
//! Modification App consolidation plan, delta 3 — plus
//! sub-defect 5 (receipt submit-shape discoverability,
//! added by the codification lane's gap report,
//! RECORD-CODIFY-ANIM). Each test encodes the CURED
//! semantics and fails on the pre-cure code: (1) the
//! 4,096-child manifest cap, (2) the self-referential
//! receipt digest, (3) the shared-root sibling scan,
//! (4) cross-twin run-check blindness with producer
//! blanking, (5) receipt errors that teach nothing.
//! Fixtures follow the taskgate_v3 battery's shapes
//! (temp-dir roots, sealed records, the ops surface).

use std::fs;
use std::path::{Path, PathBuf};

use bespoke::Config;
use bespoke::ops;
use bespoke::seal::sha256_hex;
use serde_json::{Value, json};

fn fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bespoke-twin-cure-{tag}-{}", std::process::id()));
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

fn cfg_at(dir: &Path, state: &str) -> Config {
    Config {
        opt_root: dir.join("opt"),
        roster_path: dir.join("roster.md"),
        mirror_root: dir.join("mirror"),
        catalogue_root: dir.join("boudoir"),
        skills_roots: Vec::new(),
        trim_roots: Vec::new(),
        state_dir: dir.join(state),
        home: dir.to_path_buf(),
    }
}

fn cfg_for(dir: &Path) -> Config {
    cfg_at(dir, "state")
}

fn sid(rest: &str) -> String {
    format!("{}:{rest}", bespoke::adapt::LABEL_SCOPE)
}

/// Register one artefact with the flat producer arguments;
/// returns the card view.
fn register(cfg: &Config, id: &str, class: &str, root: &Path) -> Value {
    ops::artifact_register(
        cfg,
        &json!({
            "id": id,
            "class": class,
            "version": "0.1.0",
            "root": root.display().to_string(),
            "owner": "lane:twin-cure-test",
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
    let body = format!("# Gate record\n\nArtefact: {id}\nManifest: {manifest_digest}\n");
    let path = dir.join("records").join(name);
    write(&path, &bespoke::seal::seal_text(&body));
    path
}

/// Submit a passing receipt for one gate of one card.
fn submit_gate(cfg: &Config, id: &str, card: &Value, gate: &str, record: &Path) -> Value {
    ops::artifact_gate_status(
        cfg,
        &json!({
            "id": id,
            "submit": {
                "gate": gate,
                "gate_revision": "1",
                "result": "pass",
                "manifest_digest": card["manifest_digest"],
                "toolchain_digest": card["toolchain_digest"],
                "record_path": record.display().to_string(),
            },
        }),
    )
    .expect("gate status")
}

// ----------------------------------------------------------------
// (1) The manifest cap

#[test]
fn manifest_admits_more_than_4096_files() {
    let dir = fixture("cap");
    let root = dir.join("big-output");
    fs::create_dir_all(&root).expect("output root");
    // 4,200 files: beyond the pre-cure cap of 4,096, in
    // the shape of lane A's 7,001-file texture output.
    for i in 0..4_200 {
        write(&root.join(format!("f{i:05}.txt")), "x\n");
    }
    let manifest = bespoke::registry::manifest_of(&root).expect("manifest");
    assert!(
        !manifest.partial,
        "a 4,200-file output must manifest completely, not partially"
    );
    assert_eq!(manifest.children.len(), 4_200);
    let cfg = cfg_for(&dir);
    let card = register(&cfg, &sid("build:cap"), "build", &root);
    assert_eq!(card["manifest_partial"], json!(false), "{card}");
    assert_ne!(
        card["admission"]["status"],
        json!("partial"),
        "a complete manifest must not park the card at partial: {card}"
    );
    let _ = fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------
// (4a) Producer blanking

#[test]
fn producer_object_and_string_forms_are_carried_not_blanked() {
    let dir = fixture("producer");
    let cfg = cfg_for(&dir);
    let root = dir.join("out");
    write(&root.join("a.txt"), "alpha\n");
    // The card-body shape: a nested producer object, as a
    // task contract itself carries it.
    let card = ops::artifact_register(
        &cfg,
        &json!({
            "id": sid("build:producer-object"),
            "class": "build",
            "root": root.display().to_string(),
            "producer": {"identity": "lane-x", "revision": "r7"},
            "content_label": bespoke::adapt::LABEL_SCOPE,
        }),
    )
    .expect("register object form");
    assert_eq!(card["producer"]["identity"], json!("lane-x"), "{card}");
    assert_eq!(card["producer"]["revision"], json!("r7"), "{card}");
    assert_eq!(
        card["toolchain_digest"],
        json!(sha256_hex("lane-x@r7".as_bytes())),
        "the toolchain fallback binds the carried producer: {card}"
    );
    // The string shape: "identity@revision".
    let card = ops::artifact_register(
        &cfg,
        &json!({
            "id": sid("build:producer-string"),
            "class": "build",
            "root": root.display().to_string(),
            "producer": "lane-y@r9",
            "content_label": bespoke::adapt::LABEL_SCOPE,
        }),
    )
    .expect("register string form");
    assert_eq!(card["producer"]["identity"], json!("lane-y"), "{card}");
    assert_eq!(card["producer"]["revision"], json!("r9"), "{card}");
    let _ = fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------
// (2) The self-referential receipt digest

/// The manifest digest of `root` computed over every file
/// EXCEPT `exclude` (a file inside the root), in the
/// registry's canonical form: per file, rel path + NUL +
/// sha256 + '\n', files in sorted order, digested whole.
fn self_excluded_digest(root: &Path, exclude: &Path) -> String {
    let mut files: Vec<PathBuf> = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .expect("read dir")
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for path in entries {
            let meta = fs::metadata(&path).expect("stat");
            if meta.is_dir() {
                walk(&path, out);
            } else if meta.is_file() {
                out.push(path);
            }
        }
    }
    walk(root, &mut files);
    files.sort();
    let mut canonical = String::new();
    for file in &files {
        if file == exclude {
            continue;
        }
        let rel = file
            .strip_prefix(root)
            .expect("rel")
            .to_string_lossy()
            .replace('\\', "/");
        let digest = sha256_hex(&fs::read(file).expect("read file"));
        canonical.push_str(&rel);
        canonical.push('\0');
        canonical.push_str(&digest);
        canonical.push('\n');
    }
    sha256_hex(canonical.as_bytes())
}

#[test]
fn record_inside_the_output_root_binds_by_its_self_excluded_digest() {
    let dir = fixture("selfbind");
    let cfg = cfg_for(&dir);
    let out_root = dir.join("lane-records").join("some-lane");
    write(&out_root.join("a.txt"), "alpha\n");
    write(&out_root.join("z.txt"), "omega\n");
    let id = sid("run:selfbind");
    // The record lives INSIDE the output root and states
    // the digest of the root excluding itself: the only
    // digest it can truthfully carry before it exists.
    let record_path = out_root.join("RECORD.md");
    let excluded = self_excluded_digest(&out_root, &record_path);
    let body = format!("# Lane record\n\nArtefact: {id}\nManifest: {excluded}\n");
    write(&record_path, &bespoke::seal::seal_text(&body));
    // Register naming the binding record: the response
    // must carry the self-excluded digest the record
    // author needs (the authoring surface of the cure).
    let card = ops::artifact_register(
        &cfg,
        &json!({
            "id": id,
            "class": "task_run",
            "version": "0.1.0",
            "root": out_root.display().to_string(),
            "owner": "lane:twin-cure-test",
            "origin": "fixture",
            "producer_identity": "test",
            "producer_revision": "1",
            "content_label": bespoke::adapt::LABEL_SCOPE,
            "binding_record": record_path.display().to_string(),
        }),
    )
    .expect("register");
    assert_eq!(
        card["binding_manifest_digest"],
        json!(excluded),
        "the register response must teach the binding digest: {card}"
    );
    assert_eq!(card["binding_manifest_partial"], json!(false), "{card}");
    for gate in ["record_seal_check", "task_run_check"] {
        let status = submit_gate(&cfg, &id, &card, gate, &record_path);
        let gates = status["gates"].as_array().expect("gates");
        let mine = gates
            .iter()
            .find(|g| g["gate"] == json!(gate))
            .expect("gate eval");
        assert_eq!(mine["state"], json!("valid"), "{status}");
    }
    let status = ops::artifact_gate_status(&cfg, &json!({"id": id})).expect("status");
    assert_eq!(status["status"], json!("admitted"), "{status}");
    let _ = fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------
// (3) The shared-root sibling scan

fn contract_json(
    task_id: &str,
    output_id: &str,
    output_root: &Path,
    extra_output: Option<Value>,
) -> Value {
    let mut outputs = vec![json!({
        "id": output_id,
        "class": "task_run",
        "root": output_root.display().to_string(),
    })];
    if let Some(extra) = extra_output {
        outputs.push(extra);
    }
    json!({
        "spec": "task-contract/1",
        "task_id": task_id,
        "producer": {"identity": "test", "revision": "1"},
        "inputs": [],
        "outputs": outputs,
        "gate_ids": ["record_seal_check", "task_run_check"],
        "resource_bounds": {"max_output_files": 100_000, "max_output_bytes": 100_000_000},
        "review_holds": [],
    })
}

fn check_contract(cfg: &Config, contract: &Value) -> Value {
    ops::task_contract_check(cfg, &json!({"contract": contract})).expect("contract check")
}

fn run(cfg: &Config, task_id: &str) -> Value {
    ops::task_run_check(cfg, &json!({"task_id": task_id})).expect("run check")
}

/// Register an output and earn both task_run gates with
/// an evidence record held OUTSIDE the output root (the
/// ordinary full-digest binding).
fn receipted(cfg: &Config, dir: &Path, tag: &str, id: &str, root: &Path) -> Value {
    let card = register(cfg, id, "task_run", root);
    for (i, gate) in ["record_seal_check", "task_run_check"].iter().enumerate() {
        let record = sealed_record(
            dir,
            &format!("{tag}-{i}.md"),
            id,
            card["manifest_digest"].as_str().expect("digest"),
        );
        submit_gate(cfg, id, &card, gate, &record);
    }
    card
}

#[test]
fn pre_existing_sibling_beside_an_output_is_not_charged() {
    let dir = fixture("sibling");
    let cfg = cfg_for(&dir);
    // The shared parent, with another lane's directory
    // already standing in it BEFORE this run's contract
    // is filed — lane F's ground, replayed small.
    let parent = dir.join("lane-records");
    let out_root = parent.join("this-lane");
    fs::create_dir_all(&out_root).expect("output root");
    write(&parent.join("other-lane").join("RECORD.md"), "theirs\n");
    let task_id = sid("task:sibling");
    let output_id = sid("run:sibling");
    let declared = contract_json(&task_id, &output_id, &out_root, None);
    assert_eq!(check_contract(&cfg, &declared)["verdict"], json!("pass"));
    write(&out_root.join("result.txt"), "the work\n");
    receipted(&cfg, &dir, "sibling", &output_id, &out_root);
    let accepted = run(&cfg, &task_id);
    assert_eq!(accepted["verdict"], json!("accepted"), "{accepted}");
    // The guard itself survives the cure: a sibling that
    // appears AFTER filing, claimed by no card, blocks.
    let stray = parent.join("stray-child");
    write(&stray.join("b.txt"), "beta\n");
    let blocked = run(&cfg, &task_id);
    assert_eq!(blocked["verdict"], json!("blocked"), "{blocked}");
    assert!(
        blocked["blocked_reasons"][0]
            .as_str()
            .expect("reason")
            .contains("stray-child"),
        "{blocked}"
    );
    let _ = fs::remove_dir_all(&stray);
    let accepted = run(&cfg, &task_id);
    assert_eq!(accepted["verdict"], json!("accepted"), "{accepted}");
    let _ = fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------
// (4b) Cross-twin blindness

#[test]
fn dual_registry_run_joins_the_peer_store() {
    let dir = fixture("dual");
    let home = cfg_at(&dir, "home-state");
    let peer = cfg_at(&dir, "peer-state");
    let home_root = dir.join("home-parent").join("home-out");
    write(&home_root.join("a.txt"), "alpha\n");
    let peer_root = dir.join("peer-parent").join("peer-out");
    write(&peer_root.join("b.txt"), "beta\n");
    let task_id = sid("task:dual");
    let home_id = sid("run:dual-home");
    let peer_id = sid("run:dual-peer");
    // An unknown registry name is refused at filing.
    let bad = contract_json(
        &task_id,
        &home_id,
        &home_root,
        Some(json!({
            "id": peer_id, "class": "task_run",
            "root": peer_root.display().to_string(),
            "registry": "nowhere",
        })),
    );
    let refused = check_contract(&home, &bad);
    assert_eq!(refused["verdict"], json!("fail"), "{refused}");
    assert_eq!(refused["stored"], json!(false), "{refused}");
    // The split contract: one output at home, one
    // assigned to the peer twin's registry.
    let declared = contract_json(
        &task_id,
        &home_id,
        &home_root,
        Some(json!({
            "id": peer_id, "class": "task_run",
            "root": peer_root.display().to_string(),
            "registry": "gunsmith",
        })),
    );
    assert_eq!(check_contract(&home, &declared)["verdict"], json!("pass"));
    receipted(&home, &dir, "dual-home", &home_id, &home_root);
    receipted(&peer, &dir, "dual-peer", &peer_id, &peer_root);
    // Without the peer store the join cannot see the
    // peer output, and the reason names the assignment.
    let blind = run(&home, &task_id);
    assert_eq!(blind["verdict"], json!("blocked"), "{blind}");
    assert!(
        blind["blocked_reasons"]
            .as_array()
            .expect("reasons")
            .iter()
            .any(|r| r.as_str().expect("reason").contains("gunsmith")),
        "{blind}"
    );
    // With the peer store supplied, the run joins whole.
    let joined = ops::task_run_check(
        &home,
        &json!({
            "task_id": task_id,
            "peer_store_dir": peer.state_dir.display().to_string(),
        }),
    )
    .expect("joined run check");
    assert_eq!(joined["verdict"], json!("accepted"), "{joined}");
    let _ = fs::remove_dir_all(&dir);
}

// ----------------------------------------------------------------
// (5) Receipt submit-shape discoverability

/// One malformed submission; returns the error text.
fn submit_err(cfg: &Config, id: &str, submit: Value) -> String {
    let err = ops::artifact_gate_status(cfg, &json!({"id": id, "submit": submit}))
        .expect_err("a malformed receipt must be refused");
    format!("{err:?}")
}

#[test]
fn receipt_errors_teach_the_envelope() {
    let dir = fixture("envelope");
    let cfg = cfg_for(&dir);
    let root = dir.join("out");
    write(&root.join("a.txt"), "alpha\n");
    let id = sid("build:envelope");
    let card = register(&cfg, &id, "build", &root);
    let manifest = card["manifest_digest"]
        .as_str()
        .expect("digest")
        .to_string();
    let toolchain = card["toolchain_digest"]
        .as_str()
        .expect("toolchain")
        .to_string();
    let record = sealed_record(&dir, "env.md", &id, &manifest);
    let record = record.display().to_string();
    let good = json!({
        "gate": "release_manifest_check",
        "result": "pass",
        "manifest_digest": manifest,
        "toolchain_digest": toolchain,
        "record_path": record,
    });

    // Wrapped in a further "submit" key (the ops-layer
    // shape filed as the CLI receipt): the error must
    // name the layer mistake, not one missing field.
    let wrapped = submit_err(&cfg, &id, json!({"submit": good.clone()}));
    assert!(
        wrapped.contains("receipt object itself"),
        "the wrapped-envelope error must teach the layer: {wrapped}"
    );

    // A missing field: the error must state the whole
    // envelope, not just the one field it tripped on.
    let mut no_gate = good.clone();
    no_gate.as_object_mut().expect("obj").remove("gate");
    let missing_gate = submit_err(&cfg, &id, no_gate);
    assert!(missing_gate.contains("submit.gate"), "{missing_gate}");
    assert!(
        missing_gate.contains("toolchain_digest") && missing_gate.contains("record_path"),
        "the error must carry the full envelope: {missing_gate}"
    );

    // No result: the receipt could only ever read as a
    // fail; the refusal must say so and name the field.
    let mut no_result = good.clone();
    no_result.as_object_mut().expect("obj").remove("result");
    let missing_result = submit_err(&cfg, &id, no_result);
    assert!(missing_result.contains("submit.result"), "{missing_result}");

    // No toolchain digest: the receipt could only ever
    // read as stale (lane C's burned round); the refusal
    // must name the field AND this card's expected value.
    let mut no_toolchain = good.clone();
    no_toolchain
        .as_object_mut()
        .expect("obj")
        .remove("toolchain_digest");
    let missing_toolchain = submit_err(&cfg, &id, no_toolchain);
    assert!(
        missing_toolchain.contains("toolchain_digest") && missing_toolchain.contains(&toolchain),
        "the refusal must name the expected toolchain digest: {missing_toolchain}"
    );

    // A wrong toolchain digest: the refusal names both
    // the submitted and the expected value.
    let mut wrong_toolchain = good.clone();
    wrong_toolchain["toolchain_digest"] = json!("0".repeat(64));
    let wrong = submit_err(&cfg, &id, wrong_toolchain);
    assert!(
        wrong.contains(&"0".repeat(64)) && wrong.contains(&toolchain),
        "the refusal must name both toolchain digests: {wrong}"
    );

    // An unknown gate: the error lists the class's
    // required gates.
    let mut bad_gate = good.clone();
    bad_gate["gate"] = json!("nonsense_gate");
    let unknown = submit_err(&cfg, &id, bad_gate);
    assert!(
        unknown.contains("release_manifest_check"),
        "the unknown-gate error must list the required gates: {unknown}"
    );

    // The well-formed receipt — assembled only from
    // values the twin's own surfaces state — is
    // accepted and the gate reads valid.
    let status = ops::artifact_gate_status(&cfg, &json!({"id": id, "submit": good}))
        .expect("well-formed receipt");
    let gates = status["gates"].as_array().expect("gates");
    let mine = gates
        .iter()
        .find(|g| g["gate"] == json!("release_manifest_check"))
        .expect("gate eval");
    assert_eq!(mine["state"], json!("valid"), "{status}");
    let _ = fs::remove_dir_all(&dir);
}
