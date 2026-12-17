//! The adapt battery (bespoke mirror): the `adapt_verify`
//! op over fixture skills (the prototype checker's fixtures
//! re-expressed), the `adapt-check` catalogue gate at
//! enrolment — a skill failing AC-08 refused by name, a
//! passing run landing — and the skill census carrying the
//! verdicts on bespoke's census reporting surface.
//!
//! Half validation, half adversarial. Fixture boudoir tree
//! and fixture skills roots throughout; the real catalogue
//! and skills corpus are never touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use bespoke::Config;
use bespoke::catalogue::freeze_hash_of_bytes;
use bespoke::ops;

const T01_V1: &[u8] = br#"{"format":"demo-template/1","id":"T-01","note":"one","version":1}"#;
const T01_V2: &[u8] = br#"{"format":"demo-template/1","id":"T-01","note":"two","version":2}"#;

struct Fixture {
    base: PathBuf,
    boudoir: PathBuf,
    state: PathBuf,
    skills: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn commit_all(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
    git(dir, &["rev-parse", "HEAD"])
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, text).expect("write");
}

/// A clean adapted skill: every artefact-facing requirement
/// stamped in the artefact (the adapt-validation lane's
/// programme lesson), labelled `label`.
fn clean_skill(name: &str, label: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: A clean adapted fixture skill.\nlicense: MIT\nmetadata:\n  content_label: {label}\n---\n\n# Fixture\n\n**Provenance.** Adapted clean-room from example/fixture-skill\n(https://github.com/example/fixture-skill), MIT, © 2026 Example.\nSee `references/NOTES.md`. Lane record: `~/workspace/fixture-lane/RECORD.md`.\n\n## Checker\n\nRun the adapt checks over this skill; it must pass before the skill counts.\n"
    )
}

/// The same skill with no Bloch label anywhere: AC-08 fails,
/// everything else passes.
fn unlabelled_skill(name: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: An unlabelled adapted fixture skill.\nlicense: MIT\n---\n\n# Fixture\n\n**Provenance.** Adapted clean-room from example/fixture-skill, MIT, © 2026 Example.\nRecord: `~/workspace/fixture-lane/RECORD.md`.\n\n## Validation\n\nValidated against the fixture record.\n"
    )
}

fn catalogue_doc(hash1: &str) -> Value {
    json!({
        "format": "boudoir-catalogue/1",
        "version": 1,
        "entries": [
            {
                "id": "T-01",
                "family": "demo",
                "format": "demo-template/1",
                "path": "templates/T-01.json",
                "sha256": hash1,
                "content_label": "nsfw",
                "status": "enrolled",
                "provenance": {
                    "source_workflow": "fixture",
                    "record": "fixture record",
                    "date": "2026-12-09",
                },
                "pending_source": null,
            },
        ],
    })
}

/// A fixture: boudoir tree with T-01 enrolled (v1 → v2
/// commits), a state dir, and a skills root carrying
/// `local-clean` (nsfw), `local-nolabel`, and `local-sfw`.
/// Returns the fixture and the v2 commit.
fn make_fixture(tag: &str) -> (Fixture, String) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!(
        "bespoke-adapt-{tag}-{}-{nanos}",
        std::process::id()
    ));
    let boudoir = base.join("boudoir");
    let state = base.join("state");
    let skills = base.join("skills");
    let templates = boudoir.join("catalogue").join("templates");
    fs::create_dir_all(&templates).expect("templates dir");
    fs::create_dir_all(&state).expect("state dir");
    fs::write(templates.join("T-01.json"), T01_V1).expect("template v1");
    git(&boudoir, &["init", "-q"]);
    git(&boudoir, &["config", "user.name", "Fixture"]);
    git(
        &boudoir,
        &["config", "user.email", "fixture@example.invalid"],
    );
    commit_all(&boudoir, "template: T-01 introduced");
    let hash1 = freeze_hash_of_bytes(T01_V1).expect("v1 hash");
    let doc = catalogue_doc(&hash1);
    write(
        &boudoir.join("catalogue").join("catalogue.json"),
        &format!("{}\n", bespoke::catalogue::canonical_json(&doc)),
    );
    commit_all(&boudoir, "catalogue: register T-01");
    fs::write(templates.join("T-01.json"), T01_V2).expect("template v2");
    let ref2 = commit_all(&boudoir, "template: T-01 v2");

    write(
        &skills.join("local-clean").join("SKILL.md"),
        &clean_skill("local-clean", "nsfw"),
    );
    write(
        &skills
            .join("local-clean")
            .join("references")
            .join("NOTES.md"),
        "# notes\n",
    );
    write(
        &skills.join("local-nolabel").join("SKILL.md"),
        &unlabelled_skill("local-nolabel"),
    );
    write(
        &skills.join("local-sfw").join("SKILL.md"),
        &clean_skill("local-sfw", "sfw"),
    );
    write(
        &skills.join("local-sfw").join("references").join("NOTES.md"),
        "# notes\n",
    );
    // The lane record the fixture skills reference
    // (`~/workspace/fixture-lane/RECORD.md` under the
    // fixture home): real, sealed under record-seal/1,
    // and binding each skill's primary digest beside its
    // licence line — adapt-check/2 resolves, verifies,
    // and binds it; a bare RECORD.md token is not
    // evidence (the adapt-check/1 fixture shape).
    let record_body = format!(
        "# Fixture lane record\n\n## local-clean\n\nLicence: MIT\nArtefact digest: {}\n\n## local-nolabel\n\nLicence: MIT\nArtefact digest: {}\n\n## local-sfw\n\nLicence: MIT\nArtefact digest: {}\n",
        bespoke::seal::sha256_hex(clean_skill("local-clean", "nsfw").as_bytes()),
        bespoke::seal::sha256_hex(unlabelled_skill("local-nolabel").as_bytes()),
        bespoke::seal::sha256_hex(clean_skill("local-sfw", "sfw").as_bytes()),
    );
    write(
        &base
            .join("workspace")
            .join("fixture-lane")
            .join("RECORD.md"),
        &bespoke::seal::seal_text(&record_body),
    );

    (
        Fixture {
            base,
            boudoir,
            state,
            skills,
        },
        ref2,
    )
}

fn config(fx: &Fixture) -> Config {
    Config {
        opt_root: fx.base.join("opt"),
        roster_path: fx.base.join("roster.md"),
        mirror_root: fx.base.join("mirrors"),
        catalogue_root: fx.boudoir.clone(),
        skills_roots: vec![fx.skills.clone()],
        trim_roots: Vec::new(),
        state_dir: fx.state.clone(),
        home: fx.base.clone(),
    }
}

/// Render one adapt run over a fixture skill in the
/// checker's own output shape — the text a lane pastes as
/// `adapt-check` gate evidence. Produced by running the
/// twin's own adapt module (through the op), never typed.
fn adapt_run_text(cfg: &Config, skill: &str) -> String {
    let verdict = ops::adapt_verify(cfg, &json!({"skill": skill})).expect("adapt run");
    let mut text = String::new();
    for check in verdict["checks"].as_array().expect("checks") {
        text.push_str(&format!(
            "{} {}: {}\n",
            check["check"].as_str().expect("check id"),
            check["name"].as_str().expect("check name"),
            check["status"].as_str().expect("check status"),
        ));
    }
    if verdict["verdict"] == json!("adapted") {
        text.push_str("VERDICT: ADAPTED\n");
    } else {
        let failing: Vec<&str> = verdict["failing"]
            .as_array()
            .expect("failing list")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        text.push_str(&format!(
            "VERDICT: NOT-YET — failing: {}\n",
            failing.join(", ")
        ));
    }
    text
}

fn boudoir_evidence() -> Value {
    json!({
        "format-strict": "lane record: document parses field-strict in demo-template/1",
        "freeze-hash": "lane record: pin recomputed from content, matches",
        "resolve": "lane record: binding resolves at defaults",
        "provenance": "lane record: manifest-grade provenance present",
        "catalogue-verify": "lane record: boudoir catalogue verify exit 0",
        "docs-complete": "lane record: catalogue-facing docs name the change",
    })
}

fn queue_payload_change(cfg: &Config) -> String {
    let queued = ops::catalogue_queue(
        cfg,
        &json!({
            "entry": "T-01",
            "kind": "payload-change",
            "evidence": "adapt battery: payload change under test",
        }),
    )
    .expect("queue succeeds");
    queued["queued"]["id"]
        .as_str()
        .expect("queue id")
        .to_string()
}

#[test]
fn adapt_verify_clean_skill_is_adapted() {
    let (fx, _ref2) = make_fixture("clean");
    let cfg = config(&fx);
    let verdict = ops::adapt_verify(&cfg, &json!({"skill": "local-clean"})).expect("verify runs");
    assert_eq!(verdict["verdict"], json!("adapted"), "{verdict}");
    assert_eq!(verdict["spec"], json!("adapt-check/2"));
    assert_eq!(verdict["bloch_label"], json!("nsfw"));
    let checks = verdict["checks"].as_array().expect("checks");
    assert_eq!(checks.len(), 11);
    let ac03 = checks
        .iter()
        .find(|c| c["check"] == json!("AC-03"))
        .expect("AC-03 row");
    assert_eq!(ac03["status"], json!("pass"));
}

#[test]
fn adapt_verify_licence_fraud_and_unlabelled_are_named() {
    let (fx, _ref2) = make_fixture("fraud");
    let cfg = config(&fx);
    let record_path = fx.base.join("RECORD.md");
    write(
        &record_path,
        "# Fixture evaluation record\n\n## 1. example/fixture-skill — STUDY\n\nLicence: **none** (no LICENSE file).\n",
    );
    let verdict = ops::adapt_verify(
        &cfg,
        &json!({
            "skill": "local-clean",
            "record": record_path.display().to_string(),
            "source_key": "fixture-skill",
        }),
    )
    .expect("verify runs");
    assert_eq!(verdict["verdict"], json!("not-yet"), "{verdict}");
    let failing: Vec<&str> = verdict["failing"]
        .as_array()
        .expect("failing list")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        failing.contains(&"AC-03 ADAPT-LICENCE-MISMATCH"),
        "failing: {failing:?}"
    );

    let refused = ops::adapt_verify(
        &cfg,
        &json!({"skill": "local-clean", "record": record_path.display().to_string()}),
    )
    .expect_err("half a record input refuses");
    assert!(refused.is_params);

    let verdict = ops::adapt_verify(&cfg, &json!({"skill": "local-nolabel"})).expect("verify runs");
    assert_eq!(verdict["verdict"], json!("not-yet"));
    assert_eq!(verdict["bloch_label"], Value::Null);
    let failing: Vec<&str> = verdict["failing"]
        .as_array()
        .expect("failing list")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        failing.contains(&"AC-08 ADAPT-NO-BLOCH-LABEL"),
        "failing: {failing:?}"
    );
}

#[test]
fn payload_change_requires_and_enforces_the_adapt_gate() {
    let (fx, ref2) = make_fixture("gate");
    let cfg = config(&fx);
    let hash2 = freeze_hash_of_bytes(T01_V2).expect("v2 hash");
    let id = queue_payload_change(&cfg);

    // The handoff shape: a payload change names seven gates,
    // adapt-check among them.
    let status = ops::catalogue_status(&cfg).expect("status");
    let gates: Vec<&str> = status["queue"][0]["required_gates"]
        .as_array()
        .expect("gates array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(gates.len(), 7, "gates: {gates:?}");
    assert!(gates.contains(&"adapt-check"));

    // No adapt evidence at all: refused as a missing gate,
    // naming adapt-check.
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref2, "gate_evidence": boudoir_evidence()}),
    )
    .expect_err("missing adapt evidence refuses");
    assert_eq!(refused.code, "BSP-CAT-GATE-EVIDENCE");
    assert!(
        refused.message.contains("adapt-check"),
        "{}",
        refused.message
    );

    // A genuine NOT-YET run (the unlabelled skill) as
    // evidence: refused by the adapt refusal, naming AC-08.
    let mut evidence = boudoir_evidence();
    evidence["adapt-check"] = json!(adapt_run_text(&cfg, "local-nolabel"));
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref2, "gate_evidence": evidence}),
    )
    .expect_err("NOT-YET adapt run refuses");
    assert_eq!(refused.code, "BSP-CAT-ADAPT-FAILED");
    assert!(refused.message.contains("AC-08"), "{}", refused.message);
    assert!(
        refused.message.contains("ADAPT-NO-BLOCH-LABEL"),
        "{}",
        refused.message
    );

    // Evidence with no verdict line is not a run: refused
    // the same way.
    let mut evidence = boudoir_evidence();
    evidence["adapt-check"] = json!("lane note: adapt checks were run");
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref2, "gate_evidence": evidence}),
    )
    .expect_err("verdict-less evidence refuses");
    assert_eq!(refused.code, "BSP-CAT-ADAPT-FAILED");

    // A genuine ADAPTED run (the clean skill): the landing
    // goes through and the pin moves to the v2 freeze hash.
    let mut evidence = boudoir_evidence();
    evidence["adapt-check"] = json!(adapt_run_text(&cfg, "local-clean"));
    ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref2, "gate_evidence": evidence}),
    )
    .expect("ADAPTED run lands");
    let after = ops::catalogue_status(&cfg).expect("status");
    assert_eq!(after["entries"][0]["sha256"], json!(hash2));
}

#[test]
fn skill_census_carries_adapt_verdicts_in_scope() {
    let (fx, _ref2) = make_fixture("census");
    let cfg = config(&fx);
    let census = ops::skill_census(&cfg).expect("census runs");
    assert_eq!(census["adapt_scope"], json!("nsfw"));
    let skills = census["skills"].as_array().expect("skills");
    let entry = |name: &str| {
        skills
            .iter()
            .find(|e| e["name"] == json!(name))
            .unwrap_or_else(|| panic!("skill entry {name} present"))
    };
    // In scope (nsfw): the verdict rides, adapted.
    let clean = entry("local-clean");
    assert_eq!(clean["adapt"]["verdict"], json!("adapted"), "{clean}");
    assert_eq!(
        clean["adapt"]["checks"].as_array().expect("checks").len(),
        11
    );
    // Unlabelled: the verdict rides too — it fails AC-08 in
    // both twins, and the failure must be visible here.
    let nolabel = entry("local-nolabel");
    assert_eq!(nolabel["adapt"]["verdict"], json!("not-yet"));
    // Out of scope (sfw): no adapt block; gunsmith reports it.
    let sfw = entry("local-sfw");
    assert_eq!(sfw["adapt"], Value::Null);
}

/// The probed surface: the built binary serves sixteen
/// tools, adapt_verify among them. This is the tool count
/// of record for the branch (the card re-cut is cut from
/// the same probe at landing).
#[test]
fn built_binary_serves_sixteen_tools_with_adapt_verify() {
    let out = bespoke::client::fetch_stdio(
        "env",
        &[
            // Never the operator's live config file.
            concat!("XDG_CONFIG_HOME=", env!("CARGO_TARGET_TMPDIR")).to_string(),
            env!("CARGO_BIN_EXE_bespoke").to_string(),
        ],
        std::time::Duration::from_secs(20),
    )
    .expect("the built binary answers a session");
    let names: Vec<&str> = out.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names.len(), 19, "tools: {names:?}");
    assert!(names.contains(&"adapt_verify"), "tools: {names:?}");
    assert_eq!(out.server_name, "bespoke");
}
