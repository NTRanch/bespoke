//! V3 adversarial battery (ASTRA 6.3 audit §V3): the
//! task/run gate over the V1 registry. The headline
//! corpus is the audit's C2 census — tracker entries
//! marked done with no citation (ache 8/8 uncited,
//! broadside 19/19, slipway 2/2, tackle 5/5, twilight
//! 6/6) while `overclaims` read empty. Fixtures built
//! from it: a run whose outputs were never registered
//! is BLOCKED, never accepted; a fully receipted run
//! is the successful control. Wrong producer, unsealed
//! evidence, changed inputs, unregistered emitted
//! children, exceeded bounds and outstanding holds
//! each block or hold with named reasons.

use std::fs;
use std::path::{Path, PathBuf};

use bespoke::Config;
use bespoke::ops;
use serde_json::{Value, json};

fn fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bespoke-taskgate-{tag}-{}",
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

/// Register one artefact; returns the card view.
fn register(
    cfg: &Config,
    id: &str,
    class: &str,
    root: &Path,
    revision: &str,
) -> Value {
    ops::artifact_register(
        cfg,
        &json!({
            "id": id,
            "class": class,
            "version": "0.1.0",
            "root": root.display().to_string(),
            "owner": "lane:v3-test",
            "origin": "fixture",
            "producer_identity": "test",
            "producer_revision": revision,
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

/// A contract over one input and one output; the
/// caller tunes holds and bounds.
#[allow(clippy::too_many_arguments)]
fn contract(
    task_id: &str,
    input_id: &str,
    input_digest: &str,
    output_id: &str,
    output_class: &str,
    output_root: &Path,
    gates: &[&str],
    max_files: u64,
    holds: &[&str],
) -> Value {
    json!({
        "spec": "task-contract/1",
        "task_id": task_id,
        "producer": {"identity": "test", "revision": "1"},
        "inputs": [{"id": input_id, "digest": input_digest}],
        "outputs": [{
            "id": output_id,
            "class": output_class,
            "root": output_root.display().to_string(),
        }],
        "gate_ids": gates,
        "resource_bounds": {
            "max_output_files": max_files,
            "max_output_bytes": 1_000_000,
        },
        "review_holds": holds,
    })
}

fn check_contract(cfg: &Config, contract: &Value) -> Value {
    ops::task_contract_check(cfg, &json!({"contract": contract})).expect("contract check")
}

fn run(cfg: &Config, task_id: &str) -> Value {
    ops::task_run_check(cfg, &json!({"task_id": task_id})).expect("run check")
}

fn check_named<'a>(verdict: &'a Value, name: &str) -> &'a Value {
    verdict["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["check"] == json!(name))
        .unwrap_or_else(|| panic!("no check named {name} in {verdict}"))
}

/// Standard stage: a registered input artefact and a
/// stored contract declaring one task_run-class
/// output. Returns (input card, output root, task id).
fn staged_task(dir: &Path, cfg: &Config, tag: &str) -> (Value, PathBuf, String) {
    let in_root = dir.join("inputs").join("in-a");
    write(&in_root.join("a.txt"), "alpha\n");
    let input = register(cfg, &sid(&format!("census:{tag}-in")), "census", &in_root, "1");
    let out_root = dir.join("outputs").join("out-a");
    fs::create_dir_all(&out_root).expect("output root");
    let task_id = sid(&format!("task:{tag}"));
    let declared = contract(
        &task_id,
        &sid(&format!("census:{tag}-in")),
        input["manifest_digest"].as_str().expect("digest"),
        &sid(&format!("run:{tag}")),
        "task_run",
        &out_root,
        &["record_seal_check", "task_run_check"],
        10,
        &[],
    );
    let verdict = check_contract(cfg, &declared);
    assert_eq!(verdict["verdict"], json!("pass"), "{verdict}");
    (input, out_root, task_id)
}

/// Register the staged output and earn both of its
/// gates' receipts; returns the output card.
fn receipted_output(dir: &Path, cfg: &Config, tag: &str, out_root: &Path) -> Value {
    write(&out_root.join("result.txt"), "the work\n");
    let card = register(cfg, &sid(&format!("run:{tag}")), "task_run", out_root, "1");
    for (i, gate) in ["record_seal_check", "task_run_check"].iter().enumerate() {
        let record = sealed_record(
            dir,
            &format!("{tag}-{i}.md"),
            &sid(&format!("run:{tag}")),
            card["manifest_digest"].as_str().expect("digest"),
        );
        let status = submit_gate(cfg, &sid(&format!("run:{tag}")), &card, gate, &record);
        assert_eq!(status["gates"][i]["state"], json!("valid"), "{status}");
    }
    card
}

#[test]
fn contract_passes_and_stores_with_a_stable_digest() {
    let dir = fixture("contract-ok");
    let cfg = cfg_for(&dir);
    let in_root = dir.join("inputs").join("in-a");
    write(&in_root.join("a.txt"), "alpha\n");
    let input = register(&cfg, &sid("census:ok-in"), "census", &in_root, "1");
    let out_root = dir.join("outputs").join("out-a");
    fs::create_dir_all(&out_root).expect("output root");
    let declared = contract(
        &sid("task:ok"),
        &sid("census:ok-in"),
        input["manifest_digest"].as_str().expect("digest"),
        &sid("run:ok"),
        "task_run",
        &out_root,
        &["record_seal_check", "task_run_check"],
        10,
        &[],
    );
    let first = check_contract(&cfg, &declared);
    assert_eq!(first["verdict"], json!("pass"), "{first}");
    assert_eq!(first["stored"], json!(true));
    // The identical declaration, checked again, passes
    // with the identical digest: the digest binds the
    // declaration, not the moment.
    let second = check_contract(&cfg, &declared);
    assert_eq!(second["verdict"], json!("pass"), "{second}");
    assert_eq!(first["contract_digest"], second["contract_digest"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn contract_refuses_an_unregistered_input_and_stores_nothing() {
    let dir = fixture("contract-input");
    let cfg = cfg_for(&dir);
    let out_root = dir.join("outputs").join("out-a");
    fs::create_dir_all(&out_root).expect("output root");
    let declared = contract(
        &sid("task:ghost"),
        &sid("census:never-registered"),
        "0000000000000000000000000000000000000000000000000000000000000000",
        &sid("run:ghost"),
        "task_run",
        &out_root,
        &["record_seal_check", "task_run_check"],
        10,
        &[],
    );
    let verdict = check_contract(&cfg, &declared);
    assert_eq!(verdict["verdict"], json!("fail"), "{verdict}");
    assert_eq!(verdict["stored"], json!(false));
    assert_eq!(
        check_named(&verdict, "inputs-resolve")["status"],
        json!("fail")
    );
    // Nothing stored: the run gate refuses outright.
    let refused = ops::task_run_check(&cfg, &json!({"task_id": sid("task:ghost")}));
    assert!(refused.is_err(), "no contract may exist for the task");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn contract_refuses_unknown_class_and_missing_gate_coverage() {
    let dir = fixture("contract-class");
    let cfg = cfg_for(&dir);
    let in_root = dir.join("inputs").join("in-a");
    write(&in_root.join("a.txt"), "alpha\n");
    let input = register(&cfg, &sid("census:class-in"), "census", &in_root, "1");
    let digest = input["manifest_digest"].as_str().expect("digest").to_string();
    let out_root = dir.join("outputs").join("out-a");
    fs::create_dir_all(&out_root).expect("output root");

    let unknown = contract(
        &sid("task:class-x"),
        &sid("census:class-in"),
        &digest,
        &sid("run:class-x"),
        "no-such-class",
        &out_root,
        &["record_seal_check"],
        10,
        &[],
    );
    let verdict = check_contract(&cfg, &unknown);
    assert_eq!(verdict["verdict"], json!("fail"), "{verdict}");
    assert_eq!(
        check_named(&verdict, "output-classes-known")["status"],
        json!("fail")
    );

    let uncovered = contract(
        &sid("task:class-y"),
        &sid("census:class-in"),
        &digest,
        &sid("run:class-y"),
        "census",
        &out_root,
        &[],
        10,
        &[],
    );
    let verdict = check_contract(&cfg, &uncovered);
    assert_eq!(verdict["verdict"], json!("fail"), "{verdict}");
    let coverage = check_named(&verdict, "gate-coverage");
    assert_eq!(coverage["status"], json!("fail"));
    assert!(
        coverage["detail"]
            .as_str()
            .expect("detail")
            .contains("census_coverage_check"),
        "{coverage}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn contract_refuses_undeclared_producer_and_bounds() {
    let dir = fixture("contract-shape");
    let cfg = cfg_for(&dir);
    let in_root = dir.join("inputs").join("in-a");
    write(&in_root.join("a.txt"), "alpha\n");
    let input = register(&cfg, &sid("census:shape-in"), "census", &in_root, "1");
    let out_root = dir.join("outputs").join("out-a");
    fs::create_dir_all(&out_root).expect("output root");
    let mut declared = contract(
        &sid("task:shape"),
        &sid("census:shape-in"),
        input["manifest_digest"].as_str().expect("digest"),
        &sid("run:shape"),
        "task_run",
        &out_root,
        &["record_seal_check", "task_run_check"],
        10,
        &[],
    );
    declared["producer"] = json!({});
    declared["resource_bounds"] = json!({});
    let verdict = check_contract(&cfg, &declared);
    assert_eq!(verdict["verdict"], json!("fail"), "{verdict}");
    assert_eq!(
        check_named(&verdict, "producer-declared")["status"],
        json!("fail")
    );
    assert_eq!(
        check_named(&verdict, "resource-bounds")["status"],
        json!("fail")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_blocks_the_uncited_done_output() {
    // The C2 shape: the tracker would say "done"; the
    // registry has nothing — or only an unreceipted
    // card — behind the claim.
    let dir = fixture("uncited");
    let cfg = cfg_for(&dir);
    let (_input, out_root, task_id) = staged_task(&dir, &cfg, "uncited");

    let blocked = run(&cfg, &task_id);
    assert_eq!(blocked["verdict"], json!("blocked"), "{blocked}");
    assert_eq!(blocked["outputs"][0]["status"], json!("blocked"));
    assert!(
        blocked["blocked_reasons"][0]
            .as_str()
            .expect("reason")
            .contains("not registered"),
        "{blocked}"
    );

    // Registering the output without receipts does not
    // cure it: the gates are missing and named.
    write(&out_root.join("result.txt"), "claimed done\n");
    let _card = register(&cfg, &sid("run:uncited"), "task_run", &out_root, "1");
    let still = run(&cfg, &task_id);
    assert_eq!(still["verdict"], json!("blocked"), "{still}");
    let reasons = still["outputs"][0]["reasons"]
        .as_array()
        .expect("reasons")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("; ");
    assert!(reasons.contains("record_seal_check"), "{reasons}");
    assert!(reasons.contains("task_run_check"), "{reasons}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_accepts_a_fully_receipted_run() {
    let dir = fixture("accepted");
    let cfg = cfg_for(&dir);
    let (_input, out_root, task_id) = staged_task(&dir, &cfg, "acc");
    let _card = receipted_output(&dir, &cfg, "acc", &out_root);
    let accepted = run(&cfg, &task_id);
    assert_eq!(accepted["verdict"], json!("accepted"), "{accepted}");
    assert_eq!(accepted["outputs"][0]["status"], json!("accepted"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_blocks_the_wrong_producer() {
    let dir = fixture("producer");
    let cfg = cfg_for(&dir);
    let (_input, out_root, task_id) = staged_task(&dir, &cfg, "prod");
    write(&out_root.join("result.txt"), "the work\n");
    // Registered and fully receipted — but produced by
    // revision 2 where the contract declares revision 1.
    let card = register(&cfg, &sid("run:prod"), "task_run", &out_root, "2");
    for (i, gate) in ["record_seal_check", "task_run_check"].iter().enumerate() {
        let record = sealed_record(
            &dir,
            &format!("prod-{i}.md"),
            &sid("run:prod"),
            card["manifest_digest"].as_str().expect("digest"),
        );
        submit_gate(&cfg, &sid("run:prod"), &card, gate, &record);
    }
    let blocked = run(&cfg, &task_id);
    assert_eq!(blocked["verdict"], json!("blocked"), "{blocked}");
    assert!(
        blocked["blocked_reasons"][0]
            .as_str()
            .expect("reason")
            .contains("wrong producer"),
        "{blocked}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_blocks_when_the_evidence_record_loses_its_seal() {
    let dir = fixture("unsealed");
    let cfg = cfg_for(&dir);
    let (_input, out_root, task_id) = staged_task(&dir, &cfg, "seal");
    write(&out_root.join("result.txt"), "the work\n");
    let card = register(&cfg, &sid("run:seal"), "task_run", &out_root, "1");
    let mut records: Vec<PathBuf> = Vec::new();
    for (i, gate) in ["record_seal_check", "task_run_check"].iter().enumerate() {
        let record = sealed_record(
            &dir,
            &format!("seal-{i}.md"),
            &sid("run:seal"),
            card["manifest_digest"].as_str().expect("digest"),
        );
        submit_gate(&cfg, &sid("run:seal"), &card, gate, &record);
        records.push(record);
    }
    // Control: intact sealed evidence accepts.
    let accepted = run(&cfg, &task_id);
    assert_eq!(accepted["verdict"], json!("accepted"), "{accepted}");
    // The evidence record is rewritten without its seal:
    // the receipt it backed stops counting.
    write(
        &records[0],
        "# Gate record\n\n## run\n\nArtefact: edited after the fact\n",
    );
    let blocked = run(&cfg, &task_id);
    assert_eq!(blocked["verdict"], json!("blocked"), "{blocked}");
    let reasons = blocked["outputs"][0]["reasons"]
        .as_array()
        .expect("reasons")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("; ");
    assert!(reasons.contains("invalid"), "{reasons}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_holds_partial_on_contract_review_holds_then_accepts() {
    let dir = fixture("holds");
    let cfg = cfg_for(&dir);
    let in_root = dir.join("inputs").join("in-a");
    write(&in_root.join("a.txt"), "alpha\n");
    let input = register(&cfg, &sid("census:holds-in"), "census", &in_root, "1");
    let out_root = dir.join("outputs").join("out-a");
    fs::create_dir_all(&out_root).expect("output root");
    let task_id = sid("task:holds");
    let digest = input["manifest_digest"].as_str().expect("digest").to_string();
    let held = contract(
        &task_id,
        &sid("census:holds-in"),
        &digest,
        &sid("run:holds"),
        "task_run",
        &out_root,
        &["record_seal_check", "task_run_check"],
        10,
        &["owner-eye"],
    );
    assert_eq!(check_contract(&cfg, &held)["verdict"], json!("pass"));
    let _card = receipted_output(&dir, &cfg, "holds", &out_root);
    let partial = run(&cfg, &task_id);
    assert_eq!(partial["verdict"], json!("partial"), "{partial}");
    // Clearance is a superseding contract without the
    // holds; the same run then accepts.
    let cleared = contract(
        &task_id,
        &sid("census:holds-in"),
        &digest,
        &sid("run:holds"),
        "task_run",
        &out_root,
        &["record_seal_check", "task_run_check"],
        10,
        &[],
    );
    assert_eq!(check_contract(&cfg, &cleared)["verdict"], json!("pass"));
    let accepted = run(&cfg, &task_id);
    assert_eq!(accepted["verdict"], json!("accepted"), "{accepted}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_blocks_an_unregistered_emitted_child() {
    let dir = fixture("child");
    let cfg = cfg_for(&dir);
    let (_input, out_root, task_id) = staged_task(&dir, &cfg, "child");
    let _card = receipted_output(&dir, &cfg, "child", &out_root);
    let accepted = run(&cfg, &task_id);
    assert_eq!(accepted["verdict"], json!("accepted"), "{accepted}");
    // A sibling appears beside the output root that no
    // card claims: emitted output nobody registered.
    let stray = dir.join("outputs").join("stray-child");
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

#[test]
fn run_blocks_an_output_beyond_the_resource_bounds() {
    let dir = fixture("bounds");
    let cfg = cfg_for(&dir);
    let in_root = dir.join("inputs").join("in-a");
    write(&in_root.join("a.txt"), "alpha\n");
    let input = register(&cfg, &sid("census:bounds-in"), "census", &in_root, "1");
    let out_root = dir.join("outputs").join("out-a");
    fs::create_dir_all(&out_root).expect("output root");
    let task_id = sid("task:bounds");
    let declared = contract(
        &task_id,
        &sid("census:bounds-in"),
        input["manifest_digest"].as_str().expect("digest"),
        &sid("run:bounds"),
        "task_run",
        &out_root,
        &["record_seal_check", "task_run_check"],
        1, // at most one file per output
        &[],
    );
    assert_eq!(check_contract(&cfg, &declared)["verdict"], json!("pass"));
    write(&out_root.join("one.txt"), "one\n");
    write(&out_root.join("two.txt"), "two\n");
    let card = register(&cfg, &sid("run:bounds"), "task_run", &out_root, "1");
    for (i, gate) in ["record_seal_check", "task_run_check"].iter().enumerate() {
        let record = sealed_record(
            &dir,
            &format!("bounds-{i}.md"),
            &sid("run:bounds"),
            card["manifest_digest"].as_str().expect("digest"),
        );
        submit_gate(&cfg, &sid("run:bounds"), &card, gate, &record);
    }
    let blocked = run(&cfg, &task_id);
    assert_eq!(blocked["verdict"], json!("blocked"), "{blocked}");
    assert!(
        blocked["blocked_reasons"][0]
            .as_str()
            .expect("reason")
            .contains("resource bounds"),
        "{blocked}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_blocks_a_changed_input_dependency() {
    let dir = fixture("input-drift");
    let cfg = cfg_for(&dir);
    let (input, out_root, task_id) = staged_task(&dir, &cfg, "drift");
    let _ = input;
    let _card = receipted_output(&dir, &cfg, "drift", &out_root);
    let accepted = run(&cfg, &task_id);
    assert_eq!(accepted["verdict"], json!("accepted"), "{accepted}");
    // The declared input changes after the fact: the
    // run no longer joins to its contract.
    write(&dir.join("inputs").join("in-a").join("a.txt"), "alpha changed\n");
    let blocked = run(&cfg, &task_id);
    assert_eq!(blocked["verdict"], json!("blocked"), "{blocked}");
    assert!(
        blocked["blocked_reasons"][0]
            .as_str()
            .expect("reason")
            .contains("census:drift-in"),
        "{blocked}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_blocks_a_brief_output_until_the_contract_gate_receipt() {
    // The V3 interlock: a brief-class artefact's
    // required gates are brief_check and
    // task_contract_check — the contract gate is itself
    // a receipt-earning gate, not a formality.
    let dir = fixture("brief");
    let cfg = cfg_for(&dir);
    let in_root = dir.join("inputs").join("in-a");
    write(&in_root.join("a.txt"), "alpha\n");
    let input = register(&cfg, &sid("census:brief-in"), "census", &in_root, "1");
    let out_root = dir.join("outputs").join("out-a");
    fs::create_dir_all(&out_root).expect("output root");
    let task_id = sid("task:brief");
    let declared = contract(
        &task_id,
        &sid("census:brief-in"),
        input["manifest_digest"].as_str().expect("digest"),
        &sid("brief:run"),
        "brief",
        &out_root,
        &["brief_check", "task_contract_check"],
        10,
        &[],
    );
    assert_eq!(check_contract(&cfg, &declared)["verdict"], json!("pass"));
    write(&out_root.join("BRIEF.md"), "# brief\n");
    let card = register(&cfg, &sid("brief:run"), "brief", &out_root, "1");
    let digest = card["manifest_digest"].as_str().expect("digest").to_string();
    let r0 = sealed_record(&dir, "brief-0.md", &sid("brief:run"), &digest);
    submit_gate(&cfg, &sid("brief:run"), &card, "brief_check", &r0);
    let blocked = run(&cfg, &task_id);
    assert_eq!(blocked["verdict"], json!("blocked"), "{blocked}");
    let reasons = blocked["outputs"][0]["reasons"]
        .as_array()
        .expect("reasons")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("; ");
    assert!(reasons.contains("task_contract_check"), "{reasons}");
    let r1 = sealed_record(&dir, "brief-1.md", &sid("brief:run"), &digest);
    submit_gate(&cfg, &sid("brief:run"), &card, "task_contract_check", &r1);
    let accepted = run(&cfg, &task_id);
    assert_eq!(accepted["verdict"], json!("accepted"), "{accepted}");
    let _ = fs::remove_dir_all(&dir);
}
