//! Step-3B advisory stamp controls for bespoke's
//! `skill_verify`, re-authored against main (SkillSlicer):
//! bespoke's deterministic verify gate is its own census
//! verify — it keeps sole refusal authority, an advisory
//! level never moves a verify outcome, and an assess failure
//! is never a verify error.
//!
//! Fixtures are INERT TEXT: plain SKILL.md files plus marker
//! files, and stub checker scripts whose `assess` verb
//! answers a canned step-3A artefact (level keyed on
//! ASSESS-<LEVEL> markers). Nothing scanned is ever
//! executed. The four controls, by name:
//!
//! 1. **advisory enrols with hold line** — a high and a
//!    critical assessment verify successfully, stamp
//!    `slice-assessment` on the output, retain the artefact,
//!    and append exactly one kind-tagged hold line each; a
//!    level-`none` assessment stamps and holds nothing.
//! 2. **refusal carries no stamp** — main's verify refuses
//!    before the stamp seam (the census lookup fails with
//!    `BSP-NO-SUCH-SKILL`): with the assessor configured, a
//!    refused verify writes no stamp, no artefact, and no
//!    hold line. (The checker-BLOCK refusal this control
//!    exercised on the tier-flip line has no counterpart on
//!    main — main's gate is bespoke's own verify — so the
//!    control runs on main's refusal path, which the stamp
//!    seam structurally follows.)
//! 3. **legacy byte-identity** — the verify output for one
//!    skill is byte-identical with the assessor absent (no
//!    model configured), with a legacy checker whose
//!    `assess` verb errors, and with a checker whose
//!    `assess` emits garbage; no output carries a stamp.
//! 4. **advisory-held skill still serves** — after control
//!    1's holds, `skills/get` still returns the held skill:
//!    the hold queue is surfacing only.
//!
//! The wiring resolves from process env, so the scenarios
//! run inside ONE test, sequentially, in this file only.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use bespoke::Config;
use bespoke::ops;
use bespoke::skillserve;

fn write_stub(base: &Path, name: &str, kind: &str) -> PathBuf {
    let assess = match kind {
        // A checker with no `assess` verb: errors, like the
        // deployed skillscan today.
        "legacy" => "echo 'error: unknown verb: assess' >&2; exit 1\n".to_string(),
        // A checker whose `assess` answers non-JSON.
        "garbage" => "echo 'this is not json'; exit 0\n".to_string(),
        // The capable stub: level keyed on ASSESS-<LEVEL>
        // marker files in the target dir.
        _ => "level=none\n\
              if [ -e \"$target/ASSESS-HIGH\" ]; then level=high; fi\n\
              if [ -e \"$target/ASSESS-CRITICAL\" ]; then level=critical; fi\n\
              printf '{\"target\":\"%s\",\"model\":\"%s\",\"advisory\":true,\"deterministic_reference\":{\"verdict\":\"FINDINGS\",\"score\":50,\"source\":\"check (stub)\"},\"dropped_nonverbatim\":0,\"extractions\":[],\"assessment\":{\"findings\":[],\"level\":\"%s\"}}' \"$target\" \"$model\" \"$level\"\n\
              exit 0\n"
            .to_string(),
    };
    let script = base.join(name);
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             verb=\"\"; target=\"\"; model=\"\"; prev=\"\"\n\
             for a in \"$@\"; do\n\
               if [ \"$prev\" = \"--model\" ]; then model=\"$a\"; fi\n\
               if [ -z \"$verb\" ] && [ \"$a\" = \"assess\" ]; then verb=\"$a\"; prev=\"$a\"; continue; fi\n\
               if [ -n \"$verb\" ] && [ \"$prev\" = \"$verb\" ] && [ -z \"$target\" ]; then target=\"$a\"; fi\n\
               prev=\"$a\"\n\
             done\n\
             if [ \"$verb\" = \"assess\" ]; then {assess} fi\n\
             echo 'error: unknown verb' >&2; exit 1\n"
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    script
}

fn write_skill(root: &Path, name: &str, markers: &[&str]) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: s3b fixture\n---\n# {name}\n"),
    )
    .unwrap();
    for m in markers {
        std::fs::write(dir.join(m), "inert\n").unwrap();
    }
}

fn fixture_cfg(root: &Path) -> Config {
    Config {
        opt_root: root.join("opt"),
        roster_path: root.join("roster.md"),
        mirror_root: root.join("mirrors"),
        catalogue_root: root.join("catalogue"),
        skills_roots: vec![root.join("custom-skills")],
        trim_roots: vec![],
        state_dir: root.join("state"),
        home: root.to_path_buf(),
    }
}

fn holds_lines(state: &Path) -> Vec<String> {
    match std::fs::read_to_string(state.join("skillscan-holds.jsonl")) {
        Ok(text) => text.lines().map(str::to_string).collect(),
        Err(_) => Vec::new(),
    }
}

fn artefact_count(state: &Path) -> usize {
    match std::fs::read_dir(state.join("slice-assessments")) {
        Ok(entries) => entries.count(),
        Err(_) => 0,
    }
}

#[test]
fn advisory_stamp_controls() {
    let base = std::env::temp_dir().join(format!("bespoke-s3b-controls-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let stub = write_stub(&base, "stub-skillscan.sh", "capable");
    let legacy = write_stub(&base, "legacy-skillscan.sh", "legacy");
    let garbage = write_stub(&base, "garbage-skillscan.sh", "garbage");
    let root = base.join("custom-skills");
    std::fs::create_dir_all(&root).unwrap();
    let cfg = fixture_cfg(&base);
    let state = cfg.state_dir.clone();

    write_skill(&root, "plain-skill", &[]);
    write_skill(&root, "crit-skill", &["ASSESS-CRITICAL"]);
    write_skill(&root, "high-skill", &["ASSESS-HIGH"]);
    write_skill(&root, "calm-skill", &[]);

    // SAFETY: sequential scenarios in this one test only;
    // the values are this file's own fixture paths.
    unsafe {
        std::env::remove_var("BESPOKE_SKILLSCAN_ROSE_URL");
        std::env::remove_var("BESPOKE_SKILLSCAN_INTEL");
        std::env::set_var("BESPOKE_SKILLSCAN_BIN", &stub);
        std::env::remove_var("BESPOKE_SKILLSCAN_ASSESS_MODEL");
    }

    // Control 3 — legacy byte-identity (run first, on a
    // pristine state dir): the same skill verified with the
    // assessor absent, with a legacy checker (no `assess`
    // verb), and with a garbage-emitting checker produces
    // byte-identical output and no stamp in every case.
    let absent = ops::skill_verify(&cfg, &json!({"skill": "plain-skill"})).unwrap();
    unsafe {
        std::env::set_var("BESPOKE_SKILLSCAN_ASSESS_MODEL", "stub-model");
        std::env::set_var("BESPOKE_SKILLSCAN_BIN", &legacy);
    }
    let legacy_out = ops::skill_verify(&cfg, &json!({"skill": "plain-skill"})).unwrap();
    unsafe {
        std::env::set_var("BESPOKE_SKILLSCAN_BIN", &garbage);
    }
    let garbage_out = ops::skill_verify(&cfg, &json!({"skill": "plain-skill"})).unwrap();
    for out in [&absent, &legacy_out, &garbage_out] {
        assert!(out.get("slice-assessment").is_none(), "{out}");
    }
    let absent_json = serde_json::to_string(&absent).unwrap();
    assert_eq!(absent_json, serde_json::to_string(&legacy_out).unwrap());
    assert_eq!(absent_json, serde_json::to_string(&garbage_out).unwrap());
    assert_eq!(holds_lines(&state).len(), 0);
    assert_eq!(artefact_count(&state), 0);

    // Control 1 — advisory enrols with hold line: critical
    // and high assessments verify, stamp, retain, and each
    // appends exactly one kind-tagged hold line; a
    // level-none assessment stamps and holds nothing.
    unsafe {
        std::env::set_var("BESPOKE_SKILLSCAN_BIN", &stub);
    }
    let out = ops::skill_verify(&cfg, &json!({"skill": "crit-skill"})).unwrap();
    assert_eq!(out["verdict"], "well-formed", "{out}");
    let stamp = &out["slice-assessment"];
    assert_eq!(stamp["level"], "critical", "{out}");
    assert_eq!(stamp["model"], "stub-model");
    assert_eq!(stamp["dropped_nonverbatim"], 0);
    assert!(stamp["digest"].as_str().unwrap().starts_with("sha256:"));
    let retained = state.join(stamp["artefact"].as_str().unwrap());
    let artefact: Value =
        serde_json::from_str(&std::fs::read_to_string(&retained).unwrap()).unwrap();
    assert_eq!(artefact["assessment"]["level"], "critical");
    let holds = holds_lines(&state);
    assert_eq!(holds.len(), 1, "{holds:?}");
    let line: Value = serde_json::from_str(&holds[0]).unwrap();
    assert_eq!(line["kind"], "advisory-assessment");
    assert_eq!(line["skill"], "crit-skill");
    assert_eq!(line["level"], "critical");
    assert_eq!(line["digest"], stamp["digest"]);

    let out = ops::skill_verify(&cfg, &json!({"skill": "high-skill"})).unwrap();
    assert_eq!(out["slice-assessment"]["level"], "high", "{out}");
    let holds = holds_lines(&state);
    assert_eq!(holds.len(), 2, "{holds:?}");
    let line: Value = serde_json::from_str(&holds[1]).unwrap();
    assert_eq!(line["kind"], "advisory-assessment");
    assert_eq!(line["skill"], "high-skill");
    assert_eq!(line["level"], "high");

    let out = ops::skill_verify(&cfg, &json!({"skill": "calm-skill"})).unwrap();
    assert_eq!(out["slice-assessment"]["level"], "none", "{out}");
    assert_eq!(holds_lines(&state).len(), 2);
    assert_eq!(artefact_count(&state), 3);

    // Control 2 — refusal carries no stamp: the census
    // lookup refuses (BSP-NO-SUCH-SKILL) before the stamp
    // seam; with the assessor configured, nothing is
    // stamped, retained, or held.
    let err = ops::skill_verify(&cfg, &json!({"skill": "ghost-skill"})).unwrap_err();
    assert_eq!(err.code, "BSP-NO-SUCH-SKILL");
    assert_eq!(holds_lines(&state).len(), 2);
    assert_eq!(artefact_count(&state), 3);

    // Control 4 — advisory-held skill still serves: the
    // hold queue is surfacing only, so skills/get returns
    // the held skill exactly as before the hold.
    let got = skillserve::get(&cfg, &json!({"uri": "skill://crit-skill/SKILL.md"})).unwrap();
    assert_eq!(got["skill"]["uri"], "skill://crit-skill/SKILL.md", "{got}");

    unsafe {
        std::env::remove_var("BESPOKE_SKILLSCAN_BIN");
        std::env::remove_var("BESPOKE_SKILLSCAN_ASSESS_MODEL");
    }
    let _ = std::fs::remove_dir_all(&base);
}
