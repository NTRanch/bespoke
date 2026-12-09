//! Library-API tests: the five nano-freeze/1 operations driven at
//! function grain (no CLI process), on the same synthetic fixtures
//! as tests/cli.rs. One validation (the full pipeline end to end),
//! one adversarial (tamper through the API is INVALID; a blind
//! suite's freeze is a typed refusal, not a verdict).

use nanolize::ops::{
    self, FreezeRequest, KnockoutRequest, OpError, SizeCensusRequest, VerifyRequest,
};
use std::fs;
use std::path::{Path, PathBuf};

fn tempdir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "nanolize-api-test-{tag}-{}-{}",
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

fn make_orig(dir: &Path) -> PathBuf {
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
    // Sibling of the tree, as in tests/cli.rs: a caps file inside
    // the tree would itself be censused as a source file.
    let caps = PathBuf::from(format!("{}-caps.json", dir.display()));
    write(
        &caps,
        r#"{"capabilities": [
  {"name": "core", "paths": ["core.py"], "disable": {"action": "remove", "paths": ["core.py"]}},
  {"name": "extra", "paths": ["extra.py"], "disable": {"action": "remove", "paths": ["extra.py"]}}
], "whitelist": []}"#,
    );
    caps
}

fn make_candidate(dir: &Path) {
    write(&dir.join("core.py"), "def add(a, b):\n    return a + b\n");
    write(&dir.join("extra.py"), "def mul(a, b):\n    return a * b\n");
}

fn pipeline(orig: &Path, caps: &Path, work: &Path) -> PathBuf {
    let census = ops::size_census(&SizeCensusRequest {
        repo: orig.to_path_buf(),
        capabilities: caps.to_path_buf(),
        out: work.join("size.json"),
        checks_dir: None,
    })
    .unwrap();
    assert_eq!(census.code, 0);
    assert!(
        matches!(census.report.get("total_tokens"), Some(nanolize::json::Json::Num(n)) if *n == 24.0),
        "census report: {:?}",
        census.report
    );
    let ko = ops::knockout(&KnockoutRequest {
        repo: orig.to_path_buf(),
        capabilities: caps.to_path_buf(),
        out: work.join("knockout.json"),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(ko.code, 0);
    assert_eq!(
        ko.report
            .get("undetected")
            .and_then(|u| u.as_arr())
            .map(|a| a.len()),
        Some(0)
    );
    let freeze_dir = work.join("freeze");
    let fz = ops::freeze(&FreezeRequest {
        repo: orig.to_path_buf(),
        capabilities: caps.to_path_buf(),
        knockout_report: work.join("knockout.json"),
        out_dir: freeze_dir.clone(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(fz.code, 0);
    assert_eq!(
        fz.report
            .get("baseline")
            .and_then(|b| b.as_obj())
            .map(|b| b.len()),
        Some(2)
    );
    freeze_dir
}

#[test]
fn api_pipeline_verifies_good_candidate() {
    let orig = tempdir("orig");
    let caps = make_orig(&orig);
    let work = tempdir("work");
    let freeze_dir = pipeline(&orig, &caps, &work);
    let cand = tempdir("cand");
    make_candidate(&cand);
    let out = ops::verify(&VerifyRequest {
        freeze_dir,
        candidate: cand.clone(),
        out: work.join("verify.json"),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(out.code, 0);
    assert_eq!(
        out.report.get("verdict").and_then(|v| v.as_str()),
        Some("Succeeded")
    );
    let sentinel = out.report.get("sentinel").unwrap();
    assert_eq!(
        sentinel.get("must_pass").and_then(|s| s.as_str()),
        Some("ok")
    );
    assert_eq!(
        sentinel.get("must_fail").and_then(|s| s.as_str()),
        Some("fail")
    );
    let bind = ops::verify_validate_pass(&cand, &work.join("verify.json")).unwrap();
    assert_eq!(bind.code, 0);
}

#[test]
fn api_tamper_is_invalid_and_blind_freeze_refuses() {
    let orig = tempdir("orig2");
    let caps = make_orig(&orig);
    let work = tempdir("work2");
    let freeze_dir = pipeline(&orig, &caps, &work);
    let cand = tempdir("cand2");
    make_candidate(&cand);
    // Candidate carries a weakened copy of a frozen check: tamper.
    write(
        &cand.join("checks/test_core.py"),
        "import unittest\n\n\nclass CoreTests(unittest.TestCase):\n    def test_add(self):\n        self.assertTrue(True)\n",
    );
    write(&cand.join("checks/__init__.py"), "");
    let out = ops::verify(&VerifyRequest {
        freeze_dir,
        candidate: cand,
        out: work.join("verify.json"),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(out.code, 5);
    assert_eq!(
        out.report.get("verdict").and_then(|v| v.as_str()),
        Some("INVALID")
    );

    // A capability no check exercises: freeze must refuse, typed.
    let blind = tempdir("blind");
    let bcaps = make_orig(&blind);
    write(&blind.join("ghost.py"), "def haunt():\n    return 1\n");
    write(
        &bcaps,
        r#"{"capabilities": [
  {"name": "core", "paths": ["core.py"], "disable": {"action": "remove", "paths": ["core.py"]}},
  {"name": "extra", "paths": ["extra.py"], "disable": {"action": "remove", "paths": ["extra.py"]}},
  {"name": "ghost", "paths": ["ghost.py"], "disable": {"action": "remove", "paths": ["ghost.py"]}}
], "whitelist": []}"#,
    );
    let bwork = tempdir("bwork");
    ops::knockout(&KnockoutRequest {
        repo: blind.clone(),
        capabilities: bcaps.clone(),
        out: bwork.join("knockout.json"),
        ..Default::default()
    })
    .unwrap();
    let refused = ops::freeze(&FreezeRequest {
        repo: blind,
        capabilities: bcaps,
        knockout_report: bwork.join("knockout.json"),
        out_dir: bwork.join("freeze"),
        ..Default::default()
    });
    match refused {
        Err(OpError::Refused(msg)) => assert!(msg.contains("undetected leaves"), "{msg}"),
        other => panic!("expected a freeze refusal, got {other:?}"),
    }
}
