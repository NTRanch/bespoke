//! The gate battery: half validation, half adversarial, over
//! fixture fleets. The sentinel pair lives here by name: a
//! `sentinel-pass` member whose card exactly matches its fake
//! live surface (verify MUST agree) and a `sentinel-fail`
//! member whose card omits a served tool (verify MUST
//! disagree, naming the tool). If either behaves otherwise,
//! every other verdict in this battery is void.
//!
//! Bespoke-specific adversarial cases: the Bloch filter (a
//! qompassai-registered /opt dir must never join bespoke's
//! roll) and the trim fail-closed rule (a blind eval suite
//! blocks the freeze with the crate's refusal verbatim).
//! The trim gate battery (2026-12-09 cure) proves refusal
//! structurally: the fixture suites are canaries that leave
//! a marker wherever they run, so a gate bypass is observed
//! as a marker that must not exist.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use bespoke::Config;
use bespoke::client::{self, ClientFailure};
use bespoke::ops;
use bespoke::trim;

const FAKE_SERVER: &str = r#"
import sys, json
tools = sys.argv[1].split(",") if len(sys.argv) > 1 and sys.argv[1] else []
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
    except Exception:
        continue
    if "id" not in req:
        continue
    method = req.get("method", "")
    if method == "server/discover":
        # The real fleet's shape: serverInfo rides inside _meta.
        result = {"supportedVersions": ["2026-07-28"],
                  "_meta": {"io.modelcontextprotocol/serverInfo":
                            {"name": "alpha", "version": "1.2.3"}}}
        print(json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": result}), flush=True)
    elif method == "tools/list":
        result = {"tools": [{"name": t, "description": "fake tool " + t,
                             "inputSchema": {"type": "object"}} for t in tools]}
        print(json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": result}), flush=True)
    elif method == "ping":
        print(json.dumps({"jsonrpc": "2.0", "id": req["id"], "result": {}}), flush=True)
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": req["id"],
                          "error": {"code": -32601, "message": "method not found"}}), flush=True)
"#;

const LEGACY_SERVER: &str = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
    except Exception:
        continue
    if "id" not in req:
        continue
    method = req.get("method", "")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": req["id"],
                          "error": {"code": -32022, "message": "Unsupported protocol version",
                                    "data": {"requested": "2026-07-28",
                                             "supported": ["2025-06-18"]}}}), flush=True)
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": req["id"],
                          "error": {"code": -32601, "message": "method not found"}}), flush=True)
"#;

const SILENT_SERVER: &str = "import time\ntime.sleep(30)\n";

fn fixture_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("bespoke-battery-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn card_json(name: &str, version: &str, command: &str, args: &[&str], tools: &[&str]) -> String {
    json!({
        "name": name,
        "description": format!("{name} fixture member."),
        "version": version,
        "capabilities": {"extensions": [{
            "uri": "https://qompass.ai/extensions/mcp-interface/v1",
            "required": false,
            "description": "fixture",
            "params": {
                "implementation": "rmcp",
                "interface": "mcp",
                "invocation": {
                    "command": command,
                    "args": args,
                    "transport": "stdio",
                    "protocolEra": "2026-07-28",
                },
                "tools": tools,
            },
        }], "pushNotifications": false, "streaming": false},
        "defaultInputModes": ["application/json"],
        "defaultOutputModes": ["application/json"],
        "skills": [],
        "supportedInterfaces": [{
            "url": command,
            "protocolBinding": "https://qompass.ai/extensions/mcp-interface/v1",
            "protocolVersion": "1.0",
        }],
    })
    .to_string()
}

fn server_json(name: &str, version: &str) -> String {
    json!({"name": name, "version": version}).to_string()
}

fn fixture_cfg(root: &Path, opt: PathBuf, roster: PathBuf) -> Config {
    Config {
        opt_root: opt,
        roster_path: roster,
        mirror_root: root.join("mirrors"),
        catalogue_root: root.join("boudoir"),
        skills_roots: vec![root.join("custom-skills")],
        trim_roots: vec![root.to_path_buf()],
        state_dir: root.join("state"),
        home: root.to_path_buf(),
    }
}

/// Build a fixture fleet: sentinel-pass, sentinel-fail, broken
/// (malformed card), ghost (roster-only, no /opt dir), foreign
/// (a qompassai-registered /opt dir — must be Bloch-filtered),
/// and stray (unrostered but NTRanch-registered — admitted via
/// opt-registry).
fn build_fleet(tag: &str) -> (PathBuf, Config) {
    let root = fixture_root(tag);
    let opt = root.join("opt");
    let fake = root.join("fake_server.py");
    write(&fake, FAKE_SERVER);
    let fake_str = fake.display().to_string();

    // sentinel-pass: card declares exactly what the fake serves.
    let sp = opt.join("sentinel-pass");
    write(&sp.join("bin").join("sentinel-pass"), "#!/bin/sh\n");
    write(
        &sp.join("specs").join("agent-card.json"),
        &card_json(
            "Alpha",
            "1.2.3",
            "/usr/bin/python3",
            &[&fake_str, "alpha_one,alpha_two"],
            &["alpha_one", "alpha_two"],
        ),
    );
    // sentinel-fail: card omits alpha_two, which the fake serves.
    let sf = opt.join("sentinel-fail");
    write(&sf.join("bin").join("sentinel-fail"), "#!/bin/sh\n");
    write(
        &sf.join("specs").join("agent-card.json"),
        &card_json(
            "Alpha",
            "1.2.3",
            "/usr/bin/python3",
            &[&fake_str, "alpha_one,alpha_two"],
            &["alpha_one"],
        ),
    );
    // broken: malformed card JSON.
    let br = opt.join("broken");
    write(&br.join("bin").join("broken"), "#!/bin/sh\n");
    write(&br.join("specs").join("agent-card.json"), "{not json");

    // foreign: a qompassai-side member — bespoke must not see it.
    let fo = opt.join("foreign");
    write(&fo.join("bin").join("foreign"), "#!/bin/sh\n");
    write(
        &fo.join("specs").join("server.json"),
        &server_json("io.github.qompassai/foreign", "9.9.9"),
    );
    write(
        &fo.join("specs").join("agent-card.json"),
        &card_json("Foreign", "9.9.9", "/bin/true", &[], &[]),
    );

    // stray: unrostered, NTRanch-registered — admitted.
    let st = opt.join("stray");
    write(&st.join("bin").join("stray"), "#!/bin/sh\n");
    write(
        &st.join("specs").join("server.json"),
        &server_json("io.github.NTRanch/stray", "0.1.0"),
    );

    let roster = root.join("bespoke-roster.md");
    write(
        &roster,
        "# ROSTER\n\n## 1. Per-member sections\n\n\
         ### sentinel-pass — INSTALLED\n### sentinel-fail — INSTALLED\n\
         ### broken — INSTALLED\n### ghost — QUEUED\n",
    );
    let cfg = fixture_cfg(&root, opt, roster);
    (root, cfg)
}

// ---------- validation half ----------

#[test]
fn census_reads_the_fixture_fleet() {
    let (_root, cfg) = build_fleet("census");
    let report = ops::fleet_census(&cfg).unwrap();
    // sentinel-pass, sentinel-fail, broken, ghost, stray = 5.
    // `foreign` is Bloch-filtered out.
    assert_eq!(report["member_count"], 5, "{report}");
    let members = report["members"].as_array().unwrap();
    let by_name = |n: &str| members.iter().find(|m| m["name"] == n).unwrap().clone();
    assert_eq!(by_name("sentinel-pass")["card"]["state"], "present");
    assert_eq!(by_name("broken")["card"]["state"], "malformed");
    assert_eq!(by_name("ghost")["install_state"], "no-dir");
    assert_eq!(by_name("stray")["roster_source"], "opt-registry");
}

#[test]
fn sentinel_pass_member_agrees() {
    let (_root, cfg) = build_fleet("pass");
    let report = ops::card_verify(&cfg, &json!({"member": "sentinel-pass"})).unwrap();
    assert_eq!(report["verdict"], "agree", "{report}");
    assert_eq!(report["session"], "discover");
}

#[test]
fn skill_census_validates_fixture_skills() {
    let (root, cfg) = build_fleet("skills");
    let good = root.join("custom-skills").join("local-alpha");
    write(
        &good.join("SKILL.md"),
        "---\nname: local-alpha\ndescription: A fine fixture skill.\n---\nBody names `alpha_one`.\n",
    );
    let report = ops::skill_census(&cfg).unwrap();
    assert_eq!(report["skill_count"], 1);
    assert_eq!(report["malformed_count"], 0);
    let verify = ops::skill_verify(&cfg, &json!({"skill": "local-alpha"})).unwrap();
    assert_eq!(verify["verdict"], "well-formed");
    assert_eq!(verify["referenced_tools"].as_array().unwrap().len(), 1);
}

// ---------- adversarial half ----------

#[test]
fn sentinel_fail_member_disagrees_and_names_the_tool() {
    let (_root, cfg) = build_fleet("fail");
    let report = ops::card_verify(&cfg, &json!({"member": "sentinel-fail"})).unwrap();
    assert_eq!(report["verdict"], "disagree", "{report}");
    let diffs = report["diffs"].as_array().unwrap();
    assert!(
        diffs
            .iter()
            .any(|d| d["field"] == "tool alpha_two" && d["verdict"] == "live-only"),
        "{diffs:?}"
    );
}

#[test]
fn drift_live_folds_in_live_disagreement_for_mcp_members() {
    // F1 regression (2026-12-10): fixture cards carry the
    // generated-card shape -- kind in params (`interface:
    // "mcp"`), transport in the invocation (`transport:
    // "stdio"`). The drift live fold-in must engage on the
    // KIND: sentinel-fail's live surface disagrees with its
    // card, so a card-live entry names it; sentinel-pass
    // agrees, so none does. On the pre-cure code the fold-in
    // gated on the transport field and produced no card-live
    // entries at all.
    let (_root, cfg) = build_fleet("drift-live");
    let report = ops::drift_report(&cfg, &json!({"live": true})).unwrap();
    let live_members: Vec<&str> = report["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "card-live")
        .map(|e| e["member"].as_str().unwrap())
        .collect();
    assert_eq!(live_members, ["sentinel-fail"], "{report}");
    // Without `live`, the fold-in stays off entirely.
    let report = ops::drift_report(&cfg, &json!({"live": false})).unwrap();
    assert!(
        report["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["kind"] != "card-live"),
        "{report}"
    );
}

#[test]
fn cli_kind_card_with_transport_routes_to_the_cli_surface() {
    // F1 follow-on (consolidation, 2026-12-10): a CLI-kind card
    // that also carries an invocation transport. The parser fills
    // `interface` transport-first ("stdio"), so the pre-cure
    // `interface == "cli"` tests in card_verify / card_regenerate
    // misroute this card to the live MCP path. On the kind axis
    // it must take the CLI surface, and regenerate must refuse
    // with BSP-CLI.
    let root = fixture_root("clikind");
    let opt = root.join("opt");
    let member = opt.join("cli-carrier");
    write(&member.join("bin").join("cli-carrier"), "#!/bin/sh\n");
    let card = json!({
        "name": "CliCarrier",
        "description": "cli-carrier fixture member.",
        "version": "0.1.0",
        "capabilities": {"extensions": [{
            "uri": "https://qompass.ai/extensions/cli-interface/v1",
            "required": false,
            "description": "fixture",
            "params": {
                "interface": "cli",
                "invocation": {
                    "command": "/bin/true",
                    "args": [],
                    "transport": "stdio",
                },
                "tools": [],
            },
        }], "pushNotifications": false, "streaming": false},
        "defaultInputModes": ["application/json"],
        "defaultOutputModes": ["application/json"],
        "skills": [],
        "supportedInterfaces": [],
    });
    write(
        &member.join("specs").join("agent-card.json"),
        &card.to_string(),
    );
    let roster = root.join("bespoke-roster.md");
    write(
        &roster,
        "# ROSTER\n\n## 1. Per-member sections\n\n### cli-carrier \u{2014} INSTALLED\n",
    );
    let cfg = fixture_cfg(&root, opt, roster);
    let report = ops::card_verify(&cfg, &json!({"member": "cli-carrier"})).unwrap();
    assert_eq!(report["verdict"], "cli-surface", "{report}");
    let err = ops::card_regenerate(&cfg, &json!({"member": "cli-carrier"})).unwrap_err();
    assert_eq!(err.code, "BSP-CLI");
}

#[test]
fn bloch_filter_keeps_the_foreign_member_off_the_roll() {
    let (_root, cfg) = build_fleet("bloch");
    let err = ops::card_verify(&cfg, &json!({"member": "foreign"})).unwrap_err();
    assert_eq!(err.code, "BSP-NO-SUCH-MEMBER");
}

#[test]
fn malformed_card_fails_closed() {
    let (_root, cfg) = build_fleet("malformed");
    let report = ops::card_verify(&cfg, &json!({"member": "broken"})).unwrap();
    assert_eq!(report["verdict"], "unverifiable");
}

#[test]
fn legacy_refusal_is_classified_not_retried() {
    let root = fixture_root("legacy");
    let script = root.join("legacy.py");
    write(&script, LEGACY_SERVER);
    let err = client::fetch_stdio(
        "/usr/bin/python3",
        &[script.display().to_string()],
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert!(
        matches!(err, ClientFailure::RefusedLegacy { .. }),
        "{err:?}"
    );
}

#[test]
fn silent_server_times_out() {
    let root = fixture_root("silent");
    let script = root.join("silent.py");
    write(&script, SILENT_SERVER);
    let err = client::fetch_stdio(
        "/usr/bin/python3",
        &[script.display().to_string()],
        Duration::from_millis(800),
    )
    .unwrap_err();
    assert!(matches!(err, ClientFailure::Timeout(_)), "{err:?}");
}

#[test]
fn skill_with_mismatched_name_is_malformed() {
    let (root, cfg) = build_fleet("badskill");
    let bad = root.join("custom-skills").join("local-wrong");
    write(
        &bad.join("SKILL.md"),
        "---\nname: local-other\ndescription: Name does not match the directory.\n---\nBody.\n",
    );
    let report = ops::skill_census(&cfg).unwrap();
    assert_eq!(report["malformed_count"], 1);
}

#[test]
fn regenerate_refuses_missing_members() {
    let (_root, cfg) = build_fleet("regen");
    // ghost is not installed: typed refusal, not a panic.
    let err = ops::card_regenerate(&cfg, &json!({"member": "ghost"})).unwrap_err();
    assert_eq!(err.code, "BSP-NOT-INSTALLED");
    // unknown member: typed refusal.
    let err = ops::card_verify(&cfg, &json!({"member": "nobody"})).unwrap_err();
    assert_eq!(err.code, "BSP-NO-SUCH-MEMBER");
    let _: &Value = &json!(null);
}

// ---------- trim battery ----------

const FIXTURE_SKILL_MD: &str = "---\nname: fixture-skill\ndescription: A fixture skill for the trim battery.\n---\n# Fixture skill\n\nCORE-MARKER: the core guidance leaf.\n\nSome guidance prose that a trim could tighten without losing the marker.\n";
const FIXTURE_REF_MD: &str = "# Evaluation block\n\nEVAL-MARKER: the evaluation leaf.\n";
const FIXTURE_CHECKS: &str = r#"
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent

class TestCoreLeaf(unittest.TestCase):
    def test_core_guide(self):
        text = (ROOT / "SKILL.md").read_text()
        self.assertIn("CORE-MARKER", text)

class TestEvalLeaf(unittest.TestCase):
    def test_eval_block(self):
        text = (ROOT / "references" / "eval.md").read_text()
        self.assertIn("EVAL-MARKER", text)
"#;
const BLIND_CHECKS: &str = r#"
import unittest

class TestNothing(unittest.TestCase):
    def test_arithmetic(self):
        self.assertEqual(1 + 1, 2)
"#;
const FIXTURE_CAPS: &str = r#"{
  "capabilities": [
    {"name": "core-guide", "paths": ["SKILL.md"],
     "disable": {"action": "remove", "paths": ["SKILL.md"]}},
    {"name": "eval-block", "paths": ["references/eval.md"],
     "disable": {"action": "remove", "paths": ["references/eval.md"]}}
  ],
  "whitelist": [],
  "checks_dir": "checks"
}
"#;

fn build_trim_fixture(tag: &str, checks: &str) -> (PathBuf, Config, PathBuf) {
    let (root, cfg) = build_fleet(tag);
    let tree = root.join("fixture-skill");
    write(&tree.join("SKILL.md"), FIXTURE_SKILL_MD);
    write(&tree.join("references").join("eval.md"), FIXTURE_REF_MD);
    write(&tree.join("checks").join("__init__.py"), "");
    write(&tree.join("checks").join("test_skill.py"), checks);
    let caps = root.join("caps.json");
    write(&caps, FIXTURE_CAPS);
    (root, cfg, tree)
}

#[test]
fn trim_census_stage_runs() {
    let (_root, cfg, tree) = build_trim_fixture("trimcensus", FIXTURE_CHECKS);
    let report = trim::tree_trim(
        &cfg,
        &json!({"path": tree.display().to_string(), "stage": "census"}),
    )
    .unwrap();
    assert_eq!(report["stage"], "census", "{report}");
}

#[test]
fn trim_freeze_and_verify_end_to_end() {
    let (root, cfg, tree) = build_trim_fixture("trimfull", FIXTURE_CHECKS);
    let caps = root.join("caps.json");
    let frozen = trim::tree_trim(
        &cfg,
        &json!({
            "path": tree.display().to_string(),
            "stage": "freeze",
            "capabilities": caps.display().to_string(),
        }),
    )
    .unwrap();
    assert_eq!(frozen["stage"], "freeze", "{frozen}");
    // The candidate is the same tree (identity trim): verify
    // must succeed and record the verdict.
    let verified = trim::tree_trim(
        &cfg,
        &json!({
            "path": tree.display().to_string(),
            "stage": "verify",
            "capabilities": caps.display().to_string(),
            "candidate": tree.display().to_string(),
        }),
    )
    .unwrap();
    assert_eq!(verified["stage"], "verify", "{verified}");
    assert_eq!(verified["protocol_code"], 0, "{verified}");
    let state = trim::trim_state_for(&cfg, &tree);
    assert_eq!(state["state"], "trimmed-with-verdict", "{state}");
}

#[test]
fn trim_freeze_refuses_a_blind_suite() {
    let (root, cfg, tree) = build_trim_fixture("trimblind", BLIND_CHECKS);
    let caps = root.join("caps.json");
    let err = trim::tree_trim(
        &cfg,
        &json!({
            "path": tree.display().to_string(),
            "stage": "freeze",
            "capabilities": caps.display().to_string(),
        }),
    )
    .unwrap_err();
    assert_eq!(err.code, "BSP-TRIM-REFUSED", "{err:?}");
}

// ---------- trim gate battery (E-1 cure, 2026-12-09) ----------

/// A canary suite: FIXTURE_CHECKS' content checks, plus a
/// marker written into the tree root by every test. If any
/// stage runs this suite in place, the marker exists — so a
/// gate refusal is proven by the marker's absence, not by
/// trusting the error alone.
const CANARY_CHECKS: &str = r#"
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent

def mark_ran():
    (ROOT / "SUITE-RAN").write_text("ran\n", encoding="utf-8")

class TestCoreLeaf(unittest.TestCase):
    def test_core_guide(self):
        mark_ran()
        text = (ROOT / "SKILL.md").read_text()
        self.assertIn("CORE-MARKER", text)

class TestEvalLeaf(unittest.TestCase):
    def test_eval_block(self):
        mark_ran()
        text = (ROOT / "references" / "eval.md").read_text()
        self.assertIn("EVAL-MARKER", text)
"#;

/// A suite living outside any trim tree: its marker lands in
/// the fixture root, where a checks_dir escape would run it.
const OUTSIDE_CHECKS: &str = r#"
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent

class TestOutside(unittest.TestCase):
    def test_marks(self):
        (ROOT / "SUITE-RAN").write_text("ran\n", encoding="utf-8")
"#;

/// A suite that records whether the caller's environment
/// leaked into the suite child.
const POISON_CHECKS: &str = r#"
import os
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent

class TestPoison(unittest.TestCase):
    def test_poison_absent(self):
        if "BESPOKE_GATE_POISON" in os.environ:
            (ROOT / "POISON-SEEN").write_text("seen\n", encoding="utf-8")
        self.assertNotIn("BESPOKE_GATE_POISON", os.environ)

class TestCoreLeaf(unittest.TestCase):
    def test_core_guide(self):
        text = (ROOT / "SKILL.md").read_text()
        self.assertIn("CORE-MARKER", text)

class TestEvalLeaf(unittest.TestCase):
    def test_eval_block(self):
        text = (ROOT / "references" / "eval.md").read_text()
        self.assertIn("EVAL-MARKER", text)
"#;

fn build_outside_tree(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = fixture_root(tag);
    let tree = root.join("outside-skill");
    write(&tree.join("SKILL.md"), FIXTURE_SKILL_MD);
    write(&tree.join("references").join("eval.md"), FIXTURE_REF_MD);
    write(&tree.join("checks").join("__init__.py"), "");
    write(&tree.join("checks").join("test_skill.py"), CANARY_CHECKS);
    let caps = root.join("caps.json");
    write(&caps, FIXTURE_CAPS);
    (root, tree, caps)
}

#[test]
fn trim_gate_refuses_out_of_root_tree_before_any_suite_runs() {
    let (_root, cfg) = build_fleet("gatecfg");
    let (_oroot, otree, ocaps) = build_outside_tree("gateoutside");
    let err = trim::tree_trim(
        &cfg,
        &json!({
            "path": otree.display().to_string(),
            "stage": "freeze",
            "capabilities": ocaps.display().to_string(),
        }),
    )
    .unwrap_err();
    assert_eq!(err.code, "BSP-TRIM-GATE", "{err:?}");
    // Had the gate not refused, the freeze would have run the
    // canary suite in the tree itself (the freeze baseline
    // runs in place) and the marker would exist.
    assert!(
        !otree.join("SUITE-RAN").exists(),
        "the refused tree's suite ran"
    );
    // And the refusal left no trim state behind.
    let state = trim::trim_state_for(&cfg, &otree);
    assert_eq!(state["state"], "never-trimmed", "{state}");
}

#[test]
fn trim_gate_refuses_command_shaped_path_arguments() {
    let (_root, cfg, tree) = build_trim_fixture("gateshaped", CANARY_CHECKS);
    let caps = _root.join("caps.json");
    for shaped in ["checks; echo pwned", "checks | cat", "-s", "checks$HOME"] {
        let err = trim::tree_trim(
            &cfg,
            &json!({
                "path": tree.display().to_string(),
                "stage": "freeze",
                "capabilities": caps.display().to_string(),
                "checks_dir": shaped,
            }),
        )
        .unwrap_err();
        assert_eq!(err.code, "BSP-TRIM-GATE", "checks_dir {shaped:?}: {err:?}");
        assert!(
            err.message.contains("`checks_dir`"),
            "checks_dir {shaped:?}: {}",
            err.message
        );
    }
    assert!(
        !tree.join("SUITE-RAN").exists(),
        "a suite ran behind a refused argument"
    );
}

#[test]
fn trim_gate_refuses_checks_dir_outside_tree() {
    let (root, cfg, tree) = build_trim_fixture("gatechecks", FIXTURE_CHECKS);
    // Positioned so that, absent the gate, the freeze's
    // in-place baseline run would discover and run it.
    write(
        &root.join("outside-checks").join("test_outside.py"),
        OUTSIDE_CHECKS,
    );
    let caps = root.join("caps.json");
    let err = trim::tree_trim(
        &cfg,
        &json!({
            "path": tree.display().to_string(),
            "stage": "freeze",
            "capabilities": caps.display().to_string(),
            "checks_dir": "../outside-checks",
        }),
    )
    .unwrap_err();
    assert_eq!(err.code, "BSP-TRIM-GATE", "{err:?}");
    assert!(!root.join("SUITE-RAN").exists(), "the outside suite ran");
}

#[test]
fn trim_gate_admits_declared_root_tree_end_to_end() {
    let (root, cfg) = build_fleet("gateinroot");
    let tree = cfg.skills_roots[0].join("fixture-skill");
    write(&tree.join("SKILL.md"), FIXTURE_SKILL_MD);
    write(&tree.join("references").join("eval.md"), FIXTURE_REF_MD);
    write(&tree.join("checks").join("__init__.py"), "");
    write(&tree.join("checks").join("test_skill.py"), FIXTURE_CHECKS);
    let caps = root.join("caps.json");
    write(&caps, FIXTURE_CAPS);
    let frozen = trim::tree_trim(
        &cfg,
        &json!({
            "path": tree.display().to_string(),
            "stage": "freeze",
            "capabilities": caps.display().to_string(),
        }),
    )
    .unwrap();
    assert_eq!(frozen["stage"], "freeze", "{frozen}");
    let verified = trim::tree_trim(
        &cfg,
        &json!({
            "path": tree.display().to_string(),
            "stage": "verify",
            "capabilities": caps.display().to_string(),
            "candidate": tree.display().to_string(),
        }),
    )
    .unwrap();
    assert_eq!(verified["stage"], "verify", "{verified}");
    assert_eq!(verified["protocol_code"], 0, "{verified}");
}

#[test]
fn trim_suite_child_environment_is_scrubbed() {
    let (root, cfg, tree) = build_trim_fixture("gatescrub", POISON_CHECKS);
    let caps = root.join("caps.json");
    // Safety: the poison name is bespoke to this battery —
    // nothing else reads it — and it is removed before the
    // test returns. Edition 2024 makes set_var unsafe
    // because the environment is process-global; the
    // battery accepts that for this one named variable.
    unsafe { std::env::set_var("BESPOKE_GATE_POISON", "1") };
    let frozen = trim::tree_trim(
        &cfg,
        &json!({
            "path": tree.display().to_string(),
            "stage": "freeze",
            "capabilities": caps.display().to_string(),
        }),
    );
    unsafe { std::env::remove_var("BESPOKE_GATE_POISON") };
    let frozen = frozen.unwrap();
    assert_eq!(frozen["stage"], "freeze", "{frozen}");
    assert!(
        !tree.join("POISON-SEEN").exists(),
        "the suite child inherited the caller's environment"
    );
}
