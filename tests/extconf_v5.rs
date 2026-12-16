//! V5 adversarial battery (ASTRA 6.3 audit §V5): the
//! extension conformance check against planted fixture
//! servers. The conforming fixture passes every applicable
//! leg; each broken mode fails exactly its named check —
//! an advertised Tasks extension with broken terminal
//! handling fails, sequential task ids fail, an unknown
//! extension blocks conformance, a read-only tool that
//! writes fails against the witness while the write control
//! proves the witness can move. A CLI-shaped process is
//! classified, never mistaken for a server.

use std::fs;
use std::path::{Path, PathBuf};

use bespoke::Config;
use bespoke::ops;
use serde_json::{Value, json};

const FIXTURE_BIN: &str = env!("CARGO_BIN_EXE_extconf-fixture");

fn fixture(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "bespoke-extconf-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("fixture root");
    dir
}

fn cfg_for(dir: &Path) -> Config {
    Config {
        opt_root: dir.join("opt"),
        roster_path: dir.join("bespoke-roster.md"),
        mirror_root: dir.join("mirrors"),
        catalogue_root: dir.join("boudoir"),
        skills_roots: Vec::new(),
        trim_roots: Vec::new(),
        state_dir: dir.join("state"),
        home: dir.to_path_buf(),
    }
}

fn run(cfg: &Config, args: &Value) -> Value {
    ops::extension_conformance_check(cfg, args).expect("conformance op")
}

fn status<'a>(receipt: &'a Value, id: &str) -> &'a str {
    receipt["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .find(|r| r["id"] == id)
        .unwrap_or_else(|| panic!("no check row {id} in {receipt}"))
        ["status"]
        .as_str()
        .expect("status string")
}

fn base_args(mode: &str, extra: &[String]) -> Value {
    let mut args = vec!["--mode".to_string(), mode.to_string()];
    args.extend(extra.iter().cloned());
    json!({"command": FIXTURE_BIN, "args": args, "timeout_ms": 4000})
}

fn task_fixture() -> Value {
    json!({"task_tool": "slow_echo", "task_args": {"text": "hi"}})
}

#[test]
fn conforming_fixture_passes_every_applicable_leg() {
    let dir = fixture("conforming");
    let cfg = cfg_for(&dir);
    let witness_root = dir.join("witness");
    fs::create_dir_all(&witness_root).expect("witness root");
    fs::write(witness_root.join("witness.txt"), "seed").expect("witness seed");
    let mut args = base_args(
        "conforming",
        &[
            "--witness".to_string(),
            witness_root.join("witness.txt").display().to_string(),
        ],
    );
    args["fixture"] = json!({
        "task_tool": "slow_echo",
        "task_args": {"text": "hi"},
        "witness": {
            "root": witness_root.display().to_string(),
            "readonly_tool": "witness_read",
            "readonly_args": {},
            "write_tool": "witness_write",
            "write_args": {"text": "moved"},
        },
    });
    let receipt = run(&cfg, &args);
    assert_eq!(receipt["verdict"], "conformant", "{receipt}");
    for id in [
        "protocol-kind",
        "discover-identity",
        "protocol-version",
        "tools-list-pagination",
        "tool-schemas",
        "config-invocation",
        "executable-digest",
        "extension-known",
        "tasks-create",
        "tasks-id-shape",
        "tasks-id-distance",
        "tasks-terminal",
        "tasks-cancel",
        "tasks-cancel-terminal",
        "tasks-undeclared-shape",
        "tasks-unknown-id",
        "tasks-session-binding",
        "events-declaration",
        "events-list",
        "events-poll",
        "skills-list",
        "skills-get",
        "skills-get-unknown",
        "ui-declaration",
        "ui-resource",
        "readonly-nowrite",
    ] {
        assert_eq!(status(&receipt, id), "pass", "{id} in {receipt}");
    }
    // Pagination genuinely exercised: 5 tools, page size 2.
    assert_eq!(receipt["tools"]["count"], 5);
    assert_eq!(receipt["tools"]["pages"], 3);
}

#[test]
fn broken_terminal_handling_fails() {
    let dir = fixture("broken-terminal");
    let cfg = cfg_for(&dir);
    let mut args = base_args("broken-terminal", &[]);
    args["fixture"] = task_fixture();
    args["poll_budget_ms"] = json!(1200);
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "tasks-terminal"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn sequential_task_ids_fail() {
    let dir = fixture("seq-ids");
    let cfg = cfg_for(&dir);
    let mut args = base_args("seq-ids", &[]);
    args["fixture"] = task_fixture();
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "tasks-id-distance"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn unknown_extension_blocks_conformance() {
    let dir = fixture("unknown-ext");
    let cfg = cfg_for(&dir);
    let args = base_args("unknown-ext", &[]);
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "extension-known"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn undeclared_task_creation_fails() {
    let dir = fixture("sync-task");
    let cfg = cfg_for(&dir);
    let mut args = base_args("sync-task", &[]);
    args["fixture"] = task_fixture();
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "tasks-undeclared-shape"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn leaked_task_ids_fail_session_binding() {
    let dir = fixture("leaky");
    let cfg = cfg_for(&dir);
    let store = dir.join("tasks.json");
    let mut args = base_args(
        "leaky-ids",
        &["--store".to_string(), store.display().to_string()],
    );
    args["fixture"] = task_fixture();
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "tasks-session-binding"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn readonly_tool_that_writes_fails() {
    let dir = fixture("readonly-writes");
    let cfg = cfg_for(&dir);
    let witness_root = dir.join("witness");
    fs::create_dir_all(&witness_root).expect("witness root");
    fs::write(witness_root.join("witness.txt"), "seed").expect("witness seed");
    let mut args = base_args(
        "readonly-writes",
        &[
            "--witness".to_string(),
            witness_root.join("witness.txt").display().to_string(),
        ],
    );
    args["fixture"] = json!({
        "witness": {
            "root": witness_root.display().to_string(),
            "readonly_tool": "witness_read",
            "readonly_args": {},
            "write_tool": "witness_write",
            "write_args": {"text": "moved"},
        },
    });
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "readonly-nowrite"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn bad_schema_fails() {
    let dir = fixture("bad-schema");
    let cfg = cfg_for(&dir);
    let args = base_args("bad-schema", &[]);
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "tool-schemas"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn drift_fails_identity_and_tool_count() {
    let dir = fixture("drift");
    let cfg = cfg_for(&dir);
    let mut args = base_args("drift", &[]);
    args["server_json"] = json!({"name": "extconf-fixture", "version": "0.1.0"});
    // VERIFY(card) confirmed on primo: declared_tools reads
    // capabilities.extensions[0].params.tools (string array).
    args["card"] = json!({
        "name": "extconf-fixture",
        "version": "0.1.0",
        "capabilities": {"extensions": [{"params": {"tools": [
            "slow_echo", "fast_echo", "witness_read", "witness_write",
            "fixture_extra"
        ]}}]},
    });
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "discover-identity"), "fail");
    assert_eq!(status(&receipt, "tools-list-pagination"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn cli_shaped_process_is_classified_not_mistaken() {
    let dir = fixture("cli-kind");
    let cfg = cfg_for(&dir);
    let args = base_args("cli-kind", &[]);
    let receipt = run(&cfg, &args);
    assert_eq!(receipt["verdict"], "not-mcp");
    assert_eq!(status(&receipt, "protocol-kind"), "pass");
}

#[test]
fn missing_binary_fails_protocol_kind() {
    let dir = fixture("missing");
    let cfg = cfg_for(&dir);
    let args = json!({"command": "/nonexistent/extconf-no-such-binary", "args": []});
    let receipt = run(&cfg, &args);
    assert_eq!(status(&receipt, "protocol-kind"), "fail");
    assert_eq!(receipt["verdict"], "non-conformant");
}

#[test]
fn missing_target_is_a_params_failure() {
    let dir = fixture("params");
    let cfg = cfg_for(&dir);
    let out = ops::extension_conformance_check(&cfg, &json!({}));
    assert!(out.is_err());
}
