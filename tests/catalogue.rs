//! The catalogue write-path battery: the round trip
//! (queue → gate-handoff shape → enrolment visible to
//! census) plus the adversarial refusals of record —
//! in-place edits, a concurrent writer, a stale base, a
//! ref that fails the freeze condition, and a landing
//! short on gate evidence — and the pending-entry
//! fulfilment the boudoir shape adds.
//!
//! Every test runs over a fixture boudoir tree (a real git
//! repo with one enrolled entry and one pending entry) and
//! a fixture state dir; the real catalogue is never
//! touched.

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
const T02_V1: &[u8] = br#"{"format":"demo-template/1","id":"T-02","note":"fulfilled","version":1}"#;

struct Fixture {
    base: PathBuf,
    boudoir: PathBuf,
    state: PathBuf,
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
            {
                "id": "T-02",
                "family": "demo",
                "format": "demo-template/1",
                "path": null,
                "sha256": null,
                "content_label": "sfw",
                "status": "pending",
                "provenance": {
                    "source_workflow": "fixture",
                    "record": "fixture record",
                    "date": "2026-12-09",
                },
                "pending_source": "fixture source that will fulfil the slot",
            },
        ],
    })
}

/// A fixture boudoir tree: T-01's document introduced,
/// `catalogue/catalogue.json` registering it (enrolled at
/// its freeze hash, T-02 pending), then a second commit
/// carrying T-01 v2. Returns the fixture, the registration
/// commit, the v2 commit, and T-01's v1 freeze hash.
fn make_fixture(tag: &str) -> (Fixture, String, String, String) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base =
        std::env::temp_dir().join(format!("bespoke-cat-{tag}-{}-{nanos}", std::process::id()));
    let boudoir = base.join("boudoir");
    let state = base.join("state");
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
    fs::write(
        boudoir.join("catalogue").join("catalogue.json"),
        format!("{}\n", bespoke::catalogue::canonical_json(&doc)),
    )
    .expect("catalogue.json");
    let registered = commit_all(&boudoir, "catalogue: register T-01, T-02 pending");
    fs::write(templates.join("T-01.json"), T01_V2).expect("template v2");
    let ref2 = commit_all(&boudoir, "template: T-01 v2");
    (
        Fixture {
            base,
            boudoir,
            state,
        },
        registered,
        ref2,
        hash1,
    )
}

fn config(fx: &Fixture) -> Config {
    Config {
        opt_root: fx.base.join("opt"),
        roster_path: fx.base.join("roster.md"),
        mirror_root: fx.base.join("mirrors"),
        catalogue_root: fx.boudoir.clone(),
        skills_roots: Vec::new(),
        trim_roots: Vec::new(),
        state_dir: fx.state.clone(),
        home: fx.base.clone(),
    }
}

fn pin_bump_evidence() -> Value {
    json!({
        "format-strict": "lane record: document parses field-strict in demo-template/1",
        "freeze-hash": "lane record: pin recomputed from content, matches",
        "resolve": "lane record: binding resolves at defaults",
        "provenance": "lane record: manifest-grade provenance present",
        "catalogue-verify": "lane record: boudoir catalogue verify exit 0",
    })
}

fn queue_demo(cfg: &Config) -> String {
    let queued = ops::catalogue_queue(
        cfg,
        &json!({
            "entry": "T-01",
            "kind": "pin-bump",
            "evidence": "census: T-01 note stale, v2 authored",
        }),
    )
    .expect("queue succeeds");
    queued["queued"]["id"]
        .as_str()
        .expect("queue id")
        .to_string()
}

#[test]
fn round_trip_queue_handoff_enrol_visible_to_census() {
    let (fx, _registered, ref2, hash1) = make_fixture("roundtrip");
    let cfg = config(&fx);
    let hash2 = freeze_hash_of_bytes(T01_V2).expect("v2 hash");
    let before = ops::catalogue_status(&cfg).expect("status");
    assert_eq!(before["entries"][0]["sha256"], json!(hash1));
    assert_eq!(before["entries"][1]["status"], json!("pending"));
    assert_eq!(before["queue"], json!([]));

    let id = queue_demo(&cfg);
    // Queueing changes nothing in the catalogue tree.
    assert_eq!(git(&fx.boudoir, &["status", "--porcelain"]), "");
    // The gate-handoff shape: the queued entry, read back
    // through census, names every gate the landing must
    // evidence.
    let mid = ops::catalogue_status(&cfg).expect("status");
    assert_eq!(mid["queue"][0]["id"], json!(id));
    assert_eq!(mid["queue"][0]["base_sha"], json!(hash1));
    let gates: Vec<&str> = mid["queue"][0]["required_gates"]
        .as_array()
        .expect("gates array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(gates.len(), 5);
    assert!(gates.contains(&"freeze-hash"));

    // Short one gate: the landing is refused, by name.
    let mut short = pin_bump_evidence();
    short.as_object_mut().expect("object").remove("resolve");
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref2, "gate_evidence": short}),
    )
    .expect_err("short evidence refuses");
    assert_eq!(refused.code, "BSP-CAT-GATE-EVIDENCE");
    assert!(refused.message.contains("resolve"));

    let enrolled = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref2, "gate_evidence": pin_bump_evidence()}),
    )
    .expect("full evidence lands");
    assert_eq!(enrolled["enrolled"]["old_sha"], json!(hash1));
    assert_eq!(enrolled["enrolled"]["new_sha"], json!(hash2));

    // The pin moved, as a commit whose message names the
    // supersession, and census now shows the new state.
    let text =
        fs::read_to_string(fx.boudoir.join("catalogue").join("catalogue.json")).expect("catalogue");
    assert!(text.contains(&hash2));
    assert!(!text.contains(&hash1));
    let subject = git(&fx.boudoir, &["log", "-1", "--format=%s"]);
    assert!(subject.contains(&id), "commit subject: {subject}");
    let after = ops::catalogue_status(&cfg).expect("status");
    assert_eq!(after["entries"][0]["sha256"], json!(hash2));
    assert_eq!(after["enrolments"]["count"], json!(1));
    assert_eq!(after["enrolments"]["last"][0]["queue_id"], json!(id));
    assert_eq!(after["queue"][0]["status"], json!("landed"));
}

#[test]
fn in_place_supersessions_are_refused() {
    let (fx, registered, _ref2, hash1) = make_fixture("inplace");
    let cfg = config(&fx);
    // A proposed ref whose content hashes to the current pin.
    let refused = ops::catalogue_queue(
        &cfg,
        &json!({
            "entry": "T-01",
            "kind": "pin-bump",
            "evidence": "census finding",
            "proposed_ref": registered,
        }),
    )
    .expect_err("same-content proposal refuses");
    assert_eq!(refused.code, "BSP-CAT-INPLACE");
    // A proposed sha equal to the current pin.
    let refused = ops::catalogue_queue(
        &cfg,
        &json!({
            "entry": "T-01",
            "kind": "pin-bump",
            "evidence": "census finding",
            "proposed_sha": hash1,
        }),
    )
    .expect_err("same-sha proposal refuses");
    assert_eq!(refused.code, "BSP-CAT-INPLACE");
    // An explicit in-place request.
    let refused = ops::catalogue_queue(
        &cfg,
        &json!({
            "entry": "T-01",
            "kind": "pin-bump",
            "evidence": "census finding",
            "in_place": true,
        }),
    )
    .expect_err("explicit in-place refuses");
    assert_eq!(refused.code, "BSP-CAT-INPLACE");

    // And the same-content landing itself.
    let id = queue_demo(&cfg);
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": registered, "gate_evidence": pin_bump_evidence()}),
    )
    .expect_err("same-content landing refuses");
    assert_eq!(refused.code, "BSP-CAT-INPLACE");
}

#[test]
fn concurrent_writer_is_refused_and_stale_lock_is_taken_over() {
    let (fx, _registered, _ref2, _hash1) = make_fixture("lock");
    let cfg = config(&fx);
    let mut sleeper = Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("sleeper spawns");
    let lock_path = fx.state.join("catalogue-writer.lock");
    fs::write(
        &lock_path,
        json!({"pid": sleeper.id(), "token": "other", "op": "queue", "started_unix": 0})
            .to_string(),
    )
    .expect("plant lock");
    let refused = ops::catalogue_queue(
        &cfg,
        &json!({"entry": "T-01", "kind": "docs-pack", "evidence": "census finding"}),
    )
    .expect_err("live foreign lock refuses");
    assert_eq!(refused.code, "BSP-CAT-WRITER-LOCK");
    let _ = sleeper.kill();
    let _ = sleeper.wait();

    // A lock whose holder no longer exists is stale: the op
    // proceeds and reports the takeover.
    fs::write(
        &lock_path,
        json!({"pid": u32::MAX, "token": "ghost", "op": "queue", "started_unix": 0}).to_string(),
    )
    .expect("plant stale lock");
    let queued = ops::catalogue_queue(
        &cfg,
        &json!({"entry": "T-01", "kind": "docs-pack", "evidence": "census finding"}),
    )
    .expect("stale lock is taken over");
    let note = queued["writer_lock_note"].as_str().expect("takeover note");
    assert!(note.contains("stale"), "note: {note}");
}

#[test]
fn stale_base_is_refused_after_a_competing_landing() {
    let (fx, _registered, ref2, _hash1) = make_fixture("stale");
    let cfg = config(&fx);
    let first = queue_demo(&cfg);
    let second = queue_demo(&cfg);
    ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": second, "new_ref": ref2, "gate_evidence": pin_bump_evidence()}),
    )
    .expect("second landing succeeds");
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": first, "new_ref": ref2, "gate_evidence": pin_bump_evidence()}),
    )
    .expect_err("stale base refuses");
    assert_eq!(refused.code, "BSP-CAT-STALE-BASE");
}

#[test]
fn refs_failing_the_freeze_condition_are_refused() {
    let (fx, _registered, _ref2, _hash1) = make_fixture("badref");
    let cfg = config(&fx);
    let id = queue_demo(&cfg);
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({
            "queue_id": id,
            "new_ref": "1111111111111111111111111111111111111111",
            "gate_evidence": pin_bump_evidence(),
        }),
    )
    .expect_err("nonexistent commit refuses");
    assert_eq!(refused.code, "BSP-CAT-REF-INVALID");

    // A real commit at which the entry's document is gone.
    fs::remove_file(
        fx.boudoir
            .join("catalogue")
            .join("templates")
            .join("T-01.json"),
    )
    .expect("remove template");
    let ref3 = commit_all(&fx.boudoir, "template: T-01 removed");
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref3, "gate_evidence": pin_bump_evidence()}),
    )
    .expect_err("document-less ref refuses");
    assert_eq!(refused.code, "BSP-CAT-REF-INVALID");

    // A real commit whose document is not JSON at all.
    fs::write(
        fx.boudoir
            .join("catalogue")
            .join("templates")
            .join("T-01.json"),
        "not json\n",
    )
    .expect("write non-json");
    let ref4 = commit_all(&fx.boudoir, "template: T-01 not json");
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref4, "gate_evidence": pin_bump_evidence()}),
    )
    .expect_err("non-json ref refuses");
    assert_eq!(refused.code, "BSP-CAT-REF-INVALID");

    // A real commit whose document carries another entry's id.
    fs::write(
        fx.boudoir
            .join("catalogue")
            .join("templates")
            .join("T-01.json"),
        br#"{"format":"demo-template/1","id":"T-99","note":"impostor","version":1}"#,
    )
    .expect("write impostor");
    let ref5 = commit_all(&fx.boudoir, "template: impostor");
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref5, "gate_evidence": pin_bump_evidence()}),
    )
    .expect_err("impostor ref refuses");
    assert_eq!(refused.code, "BSP-CAT-REF-INVALID");
}

#[test]
fn pending_entry_is_fulfilled_by_enrolment() {
    let (fx, _registered, _ref2, _hash1) = make_fixture("pending");
    let cfg = config(&fx);
    // Queueing a pending entry without a path is a params
    // failure; with one, it queues against the null base.
    let refused = ops::catalogue_queue(
        &cfg,
        &json!({"entry": "T-02", "kind": "payload-change", "evidence": "slot source landed"}),
    )
    .expect_err("pending without path refuses");
    assert!(refused.is_params);

    fs::write(
        fx.boudoir
            .join("catalogue")
            .join("templates")
            .join("T-02.json"),
        T02_V1,
    )
    .expect("write T-02");
    let ref3 = commit_all(&fx.boudoir, "template: T-02 authored");
    let queued = ops::catalogue_queue(
        &cfg,
        &json!({
            "entry": "T-02",
            "kind": "payload-change",
            "evidence": "slot source landed",
            "proposed_path": "templates/T-02.json",
            "proposed_ref": ref3,
        }),
    )
    .expect("queue pending fulfilment");
    let id = queued["queued"]["id"]
        .as_str()
        .expect("queue id")
        .to_string();
    assert_eq!(queued["queued"]["base_sha"], Value::Null);

    let mut evidence = pin_bump_evidence();
    evidence["docs-complete"] = json!("lane record: catalogue docs name the fulfilment");
    // A payload change also carries the adapt-check gate
    // (the adapt-verify build, 2026-12-15): its evidence is
    // a sealed adapt-check run over the entry.
    evidence["adapt-check"] = json!("AC-01 source-named: pass\nVERDICT: ADAPTED");
    let enrolled = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": id, "new_ref": ref3, "gate_evidence": evidence}),
    )
    .expect("fulfilment lands");
    let hash = freeze_hash_of_bytes(T02_V1).expect("T-02 hash");
    assert_eq!(enrolled["enrolled"]["old_sha"], Value::Null);
    assert_eq!(enrolled["enrolled"]["new_sha"], json!(hash));

    let after = ops::catalogue_status(&cfg).expect("status");
    let t02 = &after["entries"][1];
    assert_eq!(t02["status"], json!("enrolled"));
    assert_eq!(t02["path"], json!("templates/T-02.json"));
    assert_eq!(t02["sha256"], json!(hash));
    let text =
        fs::read_to_string(fx.boudoir.join("catalogue").join("catalogue.json")).expect("catalogue");
    assert!(
        !text.contains("pending_source\": \"fixture source"),
        "text: {text}"
    );
}

#[test]
fn unconfigured_and_malformed_requests_are_refused() {
    let (fx, _registered, _ref2, _hash1) = make_fixture("unconfigured");
    let mut cfg = config(&fx);
    cfg.catalogue_root = fx.base.join("nowhere");
    let refused = ops::catalogue_status(&cfg).expect_err("no catalogue refuses");
    assert_eq!(refused.code, "BSP-CAT-UNCONFIGURED");

    let cfg = config(&fx);
    let refused = ops::catalogue_queue(
        &cfg,
        &json!({"entry": "T-01", "kind": "bogus", "evidence": "finding"}),
    )
    .expect_err("unknown kind is a params failure");
    assert!(refused.is_params);
    let refused = ops::catalogue_queue(
        &cfg,
        &json!({"entry": "T-01", "kind": "pin-bump", "evidence": "  "}),
    )
    .expect_err("blank evidence is a params failure");
    assert!(refused.is_params);
    let refused = ops::catalogue_queue(
        &cfg,
        &json!({"entry": "T-99", "kind": "pin-bump", "evidence": "finding"}),
    )
    .expect_err("unknown entry refuses");
    assert_eq!(refused.code, "BSP-CAT-NO-SUCH-ENTRY");
    let refused = ops::catalogue_enrol(
        &cfg,
        &json!({"queue_id": "q-1999-01-01-999", "new_ref": "HEAD", "gate_evidence": {}}),
    )
    .expect_err("unknown queue entry refuses");
    assert_eq!(refused.code, "BSP-CAT-NO-SUCH-QUEUE");
}
