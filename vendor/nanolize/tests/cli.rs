//! End-to-end tests for the nanolize CLI on synthetic fixture trees.
//! Half validation (the protocol's happy path, determinism), half
//! adversarial (tamper, neutered harness, broken candidate, voided
//! pass) — the estate's 50/50 test split.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_nanolize")
}

fn tempdir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "nanolize-test-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn caps_path(dir: &Path) -> PathBuf {
    PathBuf::from(format!("{}-caps.json", dir.display()))
}

fn run(args: &[&str]) -> Output {
    Command::new(bin()).args(args).output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Original fixture tree: two capability leaves, two passing checks.
fn make_orig(dir: &Path) {
    write(&dir.join("core.py"), "def add(a, b):\n    return a + b\n");
    write(&dir.join("extra.py"), "def mul(a, b):\n    return a * b\n");
    write(&dir.join("checks/__init__.py"), "");
    write(
        &dir.join("checks/test_core.py"),
        "import unittest\nimport core\n\n\nclass CoreTests(unittest.TestCase):\n    def test_add(self):\n        self.assertEqual(core.add(2, 3), 5)\n",
    );
    write(
        &dir.join("checks/test_extra.py"),
        "import unittest\nimport extra\n\n\nclass ExtraTests(unittest.TestCase):\n    def test_mul(self):\n        self.assertEqual(extra.mul(2, 3), 6)\n",
    );
    write(
        &caps_path(dir),
        r#"{"capabilities": [
  {"name": "core", "paths": ["core.py"], "disable": {"action": "remove", "paths": ["core.py"]}},
  {"name": "extra", "paths": ["extra.py"], "disable": {"action": "remove", "paths": ["extra.py"]}}
], "whitelist": []}"#,
    );
}

/// Candidate fixture: same behavior, different (compact) bytes, and
/// NO checks directory of its own.
fn make_candidate(dir: &Path) {
    write(&dir.join("core.py"), "def add(a, b):\n    return a + b\n");
    write(&dir.join("extra.py"), "def mul(a, b):\n    return a * b\n");
}

fn freeze(orig: &Path, tag: &str) -> (PathBuf, PathBuf) {
    let work = tempdir(tag);
    let knockout = work.join("knockout.json");
    let out = run(&[
        "knockout",
        "--repo",
        orig.to_str().unwrap(),
        "--capabilities",
        caps_path(orig).to_str().unwrap(),
        "--out",
        knockout.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0), "knockout: {}", stdout(&out));
    let freeze_dir = work.join("freeze");
    let out = run(&[
        "freeze",
        "--repo",
        orig.to_str().unwrap(),
        "--capabilities",
        caps_path(orig).to_str().unwrap(),
        "--knockout-report",
        knockout.to_str().unwrap(),
        "--out",
        freeze_dir.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0), "freeze: {}", stdout(&out));
    (work, freeze_dir)
}

// ---------- validation ----------

#[test]
fn sizecensus_counts_and_attributes() {
    let orig = tempdir("census");
    make_orig(&orig);
    let report = orig.join("size.json");
    let out = run(&[
        "sizecensus",
        "--repo",
        orig.to_str().unwrap(),
        "--capabilities",
        caps_path(&orig).to_str().unwrap(),
        "--out",
        report.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let text = fs::read_to_string(&report).unwrap();
    // core.py: def add ( a , b ) : return a + b = 12 tokens; extra same.
    assert!(text.contains("\"total_tokens\": 24"), "report: {text}");
    assert!(text.contains("\"core\": 12"), "report: {text}");
}

#[test]
fn knockout_detects_every_leaf() {
    let orig = tempdir("ko");
    make_orig(&orig);
    let report = orig.join("knockout.json");
    let out = run(&[
        "knockout",
        "--repo",
        orig.to_str().unwrap(),
        "--capabilities",
        caps_path(&orig).to_str().unwrap(),
        "--out",
        report.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        stdout(&out).contains("2/2 leaves detected"),
        "{}",
        stdout(&out)
    );
    let text = fs::read_to_string(&report).unwrap();
    assert!(text.contains("\"undetected\": []"), "report: {text}");
}

#[test]
fn freeze_is_deterministic_and_complete() {
    let orig = tempdir("frz");
    make_orig(&orig);
    let (_w1, f1) = freeze(&orig, "frz1");
    let (_w2, f2) = freeze(&orig, "frz2");
    let m1 = fs::read_to_string(f1.join("freeze-manifest.json")).unwrap();
    let m2 = fs::read_to_string(f2.join("freeze-manifest.json")).unwrap();
    assert_eq!(m1, m2, "twin freeze manifests must be byte-identical");
    assert!(m1.contains("\"excluded\": {}"), "manifest: {m1}");
    // Two baseline checks frozen.
    assert!(m1.contains("checks.test_core.CoreTests.test_add"), "{m1}");
    assert!(m1.contains("checks.test_extra.ExtraTests.test_mul"), "{m1}");
}

#[test]
fn verify_good_candidate_succeeds_and_binds() {
    let orig = tempdir("vfy");
    make_orig(&orig);
    let (_w, freeze_dir) = freeze(&orig, "vfy-f");
    let cand = tempdir("vfy-c");
    make_candidate(&cand);
    let report = PathBuf::from(format!("{}-verify.json", cand.display()));
    let out = run(&[
        "verify",
        "--freeze",
        freeze_dir.to_str().unwrap(),
        "--candidate",
        cand.to_str().unwrap(),
        "--out",
        report.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0), "verify: {}", stdout(&out));
    let text = fs::read_to_string(&report).unwrap();
    assert!(text.contains("\"verdict\": \"Succeeded\""), "{text}");
    assert!(text.contains("\"must_pass\": \"ok\""), "{text}");
    assert!(text.contains("\"must_fail\": \"fail\""), "{text}");
    // Pass binding validates.
    let out = run(&[
        "verify",
        "--validate-pass",
        report.to_str().unwrap(),
        "--candidate",
        cand.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0), "validate: {}", stdout(&out));
    assert!(stdout(&out).contains("binding intact"));
}

// ---------- adversarial ----------

#[test]
fn tampered_frozen_check_is_invalid() {
    let orig = tempdir("tmp-f");
    make_orig(&orig);
    let (_w, freeze_dir) = freeze(&orig, "tmp-frz");
    let cand = tempdir("tmp-c");
    make_candidate(&cand);
    // Candidate carries a weakened copy of a frozen check.
    write(
        &cand.join("checks/test_core.py"),
        "import unittest\n\n\nclass CoreTests(unittest.TestCase):\n    def test_add(self):\n        self.assertTrue(True)\n",
    );
    write(&cand.join("checks/__init__.py"), "");
    let report = PathBuf::from(format!("{}-verify.json", cand.display()));
    let out = run(&[
        "verify",
        "--freeze",
        freeze_dir.to_str().unwrap(),
        "--candidate",
        cand.to_str().unwrap(),
        "--out",
        report.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(5), "verify: {}", stdout(&out));
    let text = fs::read_to_string(&report).unwrap();
    assert!(text.contains("\"verdict\": \"INVALID\""), "{text}");
    assert!(text.contains("edited frozen check"), "{text}");
}

#[test]
fn neutered_harness_is_caught_by_sentinel() {
    let orig = tempdir("neu-f");
    make_orig(&orig);
    let (_w, freeze_dir) = freeze(&orig, "neu-frz");
    let cand = tempdir("neu-c");
    make_candidate(&cand);
    // A fake runner that reports everything ok without running
    // anything — including the must-fail sentinel.
    let fake = cand.join("fake_runner.py");
    write(
        &fake,
        "import sys\nsys.stderr.write('test_sentinel_must_pass (checks.test_zz_sentinel.SentinelTests.test_sentinel_must_pass) ... ok\\n')\nsys.stderr.write('test_sentinel_must_fail (checks.test_zz_sentinel.SentinelTests.test_sentinel_must_fail) ... ok\\n')\nsys.stderr.write('Ran 2 tests in 0.01s\\n')\n",
    );
    let report = PathBuf::from(format!("{}-verify.json", cand.display()));
    let out = run(&[
        "verify",
        "--freeze",
        freeze_dir.to_str().unwrap(),
        "--candidate",
        cand.to_str().unwrap(),
        "--out",
        report.to_str().unwrap(),
        "--runner-cmd",
        &format!("python3 {}", fake.display()),
    ]);
    assert_eq!(out.status.code(), Some(5), "verify: {}", stdout(&out));
    let text = fs::read_to_string(&report).unwrap();
    assert!(text.contains("\"verdict\": \"INVALID\""), "{text}");
    assert!(text.contains("must-fail sentinel PASSED"), "{text}");
}

#[test]
fn broken_candidate_is_delivered_with_failures() {
    let orig = tempdir("brk-f");
    make_orig(&orig);
    let (_w, freeze_dir) = freeze(&orig, "brk-frz");
    let cand = tempdir("brk-c");
    make_candidate(&cand);
    // Behavior break: add is wrong.
    write(
        &cand.join("core.py"),
        "def add(a, b):\n    return a + b + 1\n",
    );
    let report = PathBuf::from(format!("{}-verify.json", cand.display()));
    let out = run(&[
        "verify",
        "--freeze",
        freeze_dir.to_str().unwrap(),
        "--candidate",
        cand.to_str().unwrap(),
        "--out",
        report.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(4), "verify: {}", stdout(&out));
    let text = fs::read_to_string(&report).unwrap();
    assert!(
        text.contains("\"verdict\": \"Delivered with failures\""),
        "{text}"
    );
    assert!(
        text.contains("checks.test_core.CoreTests.test_add"),
        "{text}"
    );
}

#[test]
fn post_pass_edit_voids_the_pass() {
    let orig = tempdir("void-f");
    make_orig(&orig);
    let (_w, freeze_dir) = freeze(&orig, "void-frz");
    let cand = tempdir("void-c");
    make_candidate(&cand);
    let report = PathBuf::from(format!("{}-verify.json", cand.display()));
    let out = run(&[
        "verify",
        "--freeze",
        freeze_dir.to_str().unwrap(),
        "--candidate",
        cand.to_str().unwrap(),
        "--out",
        report.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0));
    // Edit after the pass.
    write(
        &cand.join("extra.py"),
        "def mul(a, b):\n    return a * b\n# edited\n",
    );
    let out = run(&[
        "verify",
        "--validate-pass",
        report.to_str().unwrap(),
        "--candidate",
        cand.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1), "validate: {}", stdout(&out));
    assert!(stdout(&out).contains("VOID"));
}

#[test]
fn freeze_refuses_blind_suite() {
    // A capability no check exercises: knockout must report it
    // undetected and freeze must refuse.
    let orig = tempdir("blind");
    make_orig(&orig);
    write(&orig.join("ghost.py"), "def haunt():\n    return 1\n");
    write(
        &caps_path(&orig),
        r#"{"capabilities": [
  {"name": "core", "paths": ["core.py"], "disable": {"action": "remove", "paths": ["core.py"]}},
  {"name": "extra", "paths": ["extra.py"], "disable": {"action": "remove", "paths": ["extra.py"]}},
  {"name": "ghost", "paths": ["ghost.py"], "disable": {"action": "remove", "paths": ["ghost.py"]}}
], "whitelist": []}"#,
    );
    let knockout = orig.join("knockout.json");
    let out = run(&[
        "knockout",
        "--repo",
        orig.to_str().unwrap(),
        "--capabilities",
        caps_path(&orig).to_str().unwrap(),
        "--out",
        knockout.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        stdout(&out).contains("undetected: ghost"),
        "{}",
        stdout(&out)
    );
    let out = run(&[
        "freeze",
        "--repo",
        orig.to_str().unwrap(),
        "--capabilities",
        caps_path(&orig).to_str().unwrap(),
        "--knockout-report",
        knockout.to_str().unwrap(),
        "--out",
        orig.join("freeze").to_str().unwrap(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "freeze must refuse: {}",
        stdout(&out)
    );
}
