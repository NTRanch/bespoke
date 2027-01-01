//! Advisory slice-assessment (SkillSlicer step 3B): the one
//! stage bespoke runs from the estate malicious-skill
//! checker (`skillscan`, hatch
//! `~/workspace/malicious-skill-checker-20261230`) at
//! `skill_verify` time. Skill content is untrusted data: this
//! module only ever *invokes the checker binary* over a skill
//! directory; it never executes, sources, or installs
//! anything the checker scanned. This is bespoke's own copy
//! of the stage design (Bloch law: no code is shared with the
//! Qompass-side twin; the only shared element is the checker
//! binary both sides invoke).
//!
//! Bespoke's deterministic verify gate is its own census
//! verify ([`crate::skills::verify`]): it decides, and this
//! stage runs only after that decision, on the success path.
//! When an assess model is configured (env
//! `BESPOKE_SKILLSCAN_ASSESS_MODEL`; rose URL env
//! `BESPOKE_SKILLSCAN_ROSE_URL` > the checker's own default),
//! the checker's advisory `assess` verb runs over the skill
//! and the summary is stamped as `slice-assessment` on the
//! verify output, with the full artefact retained under the
//! state dir's `slice-assessments/`. The stage is
//! capability-probed: a checker binary without an `assess`
//! verb (the deployed `~/.local/bin/skillscan` today) answers
//! with an error, the stamp is skipped, and behaviour is
//! exactly as before this wiring existed. The advisory level
//! NEVER changes a verify outcome — the deterministic gate
//! keeps sole refusal authority; a high or critical level
//! only appends one kind-tagged line to bespoke's state-dir
//! hold queue (`skillscan-holds.jsonl`, the same surfacing
//! shape as gunsmith's). Nothing reads the hold queue for any
//! verify or serve decision, and no assess run happens
//! anywhere but verify time.
//!
//! Checker resolution, in precedence order: env
//! `BESPOKE_SKILLSCAN_BIN` > default
//! `$HOME/.local/bin/skillscan`; intel env
//! `BESPOKE_SKILLSCAN_INTEL` > `<state_dir>/skillscan-intel.json`,
//! passed only when the file exists — the checker otherwise
//! falls back to its own resolution. (Bespoke's binary reads
//! no config file on this path, so env is the config layer of
//! record here, as for bespoke's other settings.)

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

/// The advisory assess vocabulary (step 3A artefact shape).
pub const ASSESS_LEVELS: [&str; 5] = ["none", "low", "medium", "high", "critical"];

/// Advisory assess settings: the model identity is REQUIRED
/// for the wiring to be active at all; the rose URL falls
/// back to the checker's own default when unset.
#[derive(Debug, Clone)]
pub struct AssessConfig {
    pub model: String,
    pub rose_url: Option<String>,
}

/// One completed advisory assessment: the stamp fields plus
/// the artefact JSON exactly as the checker produced it
/// (stdout bytes; the digest is taken over those bytes).
#[derive(Debug, Clone)]
pub struct Assessment {
    pub level: String,
    pub model: String,
    pub dropped_nonverbatim: u64,
    pub digest: String,
    pub artefact_json: String,
}

/// The advisory assess settings, resolved from env —
/// bespoke's config layer of record, per the module docs.
/// `None` (no model configured) leaves the advisory wiring
/// inactive.
pub fn assess_config() -> Option<AssessConfig> {
    let model = std::env::var("BESPOKE_SKILLSCAN_ASSESS_MODEL")
        .ok()
        .filter(|v| !v.is_empty())?;
    let rose_url = std::env::var("BESPOKE_SKILLSCAN_ROSE_URL")
        .ok()
        .filter(|v| !v.is_empty());
    Some(AssessConfig { model, rose_url })
}

/// The checker binary + optional intel bundle override,
/// resolved per the module docs. The default intel cache
/// lives under the caller's state dir (bespoke's resolved
/// `Config::state_dir`), so it is taken from there rather
/// than re-derived.
fn checker(state_dir: &Path) -> (PathBuf, Option<PathBuf>) {
    let bin = std::env::var_os("BESPOKE_SKILLSCAN_BIN")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            home.join(".local").join("bin").join("skillscan")
        });
    let intel = std::env::var_os("BESPOKE_SKILLSCAN_INTEL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| state_dir.join("skillscan-intel.json"));
    (bin, intel.is_file().then_some(intel))
}

/// Run the checker's advisory `assess` verb over one skill
/// directory. `Err(detail)` is the not-performed case (binary
/// without `assess`, spawn failure, non-zero exit, unparseable
/// or malformed artefact) — never a level. The artefact is
/// validated against the step-3A shape: `advisory: true`, a
/// string `model`, a counted `dropped_nonverbatim`, and an
/// aggregate `assessment.level` in the named vocabulary. A
/// partial or malformed artefact is an error, not a stamp.
fn assess(
    bin: &Path,
    intel: Option<&Path>,
    dir: &Path,
    cfg: &AssessConfig,
) -> Result<Assessment, String> {
    let mut cmd = Command::new(bin);
    if let Some(intel) = intel {
        cmd.arg("--intel").arg(intel);
    }
    cmd.arg("assess").arg(dir).arg("--model").arg(&cfg.model);
    if let Some(url) = &cfg.rose_url {
        cmd.arg("--rose-url").arg(url);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("skillscan assess unavailable ({}): {e}", bin.display()))?;
    if !out.status.success() {
        return Err(format!(
            "skillscan assess failed ({}): exit {:?}: {}",
            bin.display(),
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let artefact: Value = serde_json::from_slice(&out.stdout).map_err(|e| {
        format!(
            "skillscan assess unparseable artefact ({}): {e}",
            bin.display()
        )
    })?;
    if artefact["advisory"] != Value::Bool(true) {
        return Err(format!(
            "skillscan assess malformed artefact ({}): advisory is not true",
            bin.display()
        ));
    }
    let model = artefact["model"]
        .as_str()
        .ok_or_else(|| {
            format!(
                "skillscan assess malformed artefact ({}): no model identity",
                bin.display()
            )
        })?
        .to_string();
    let dropped_nonverbatim = artefact["dropped_nonverbatim"].as_u64().ok_or_else(|| {
        format!(
            "skillscan assess malformed artefact ({}): no dropped_nonverbatim count",
            bin.display()
        )
    })?;
    let level = artefact["assessment"]["level"]
        .as_str()
        .filter(|l| ASSESS_LEVELS.contains(l))
        .ok_or_else(|| {
            format!(
                "skillscan assess malformed artefact ({}): level outside the vocabulary",
                bin.display()
            )
        })?
        .to_string();
    let artefact_json = String::from_utf8(out.stdout).map_err(|e| {
        format!(
            "skillscan assess malformed artefact ({}): not UTF-8: {e}",
            bin.display()
        )
    })?;
    Ok(Assessment {
        level,
        model,
        dropped_nonverbatim,
        digest: format!(
            "sha256:{}",
            crate::skillserve::sha256_hex(artefact_json.as_bytes())
        ),
        artefact_json,
    })
}

/// The verify advisory stamp, all-or-nothing: run `assess`,
/// retain the full artefact under
/// `<state_dir>/slice-assessments/`, and return the minimal
/// stamp for the verify output. Any failure — no model
/// configured, a checker without `assess`, a failed or
/// malformed run, a retention write failure — is logged and
/// stamps NOTHING (`None`); an assess failure is never a
/// verify error. On level high/critical, one kind-tagged
/// advisory line is appended to the state-dir hold queue;
/// nothing else happens to the skill.
pub fn stamp_advisory(
    dir: &Path,
    cfg: Option<&AssessConfig>,
    state_dir: &Path,
    skill_id: &str,
) -> Option<Value> {
    let (bin, intel) = checker(state_dir);
    stamp_advisory_at(&bin, intel.as_deref(), dir, cfg, state_dir, skill_id)
}

/// [`stamp_advisory`] with the checker already resolved —
/// the seam the module tests drive with stub checkers.
fn stamp_advisory_at(
    bin: &Path,
    intel: Option<&Path>,
    dir: &Path,
    cfg: Option<&AssessConfig>,
    state_dir: &Path,
    skill_id: &str,
) -> Option<Value> {
    let cfg = cfg?;
    let assessment = match assess(bin, intel, dir, cfg) {
        Ok(a) => a,
        Err(detail) => {
            eprintln!("skillscan assess (advisory; no stamp): {detail}");
            return None;
        }
    };
    let out_dir = state_dir.join("slice-assessments");
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        eprintln!(
            "skillscan assess (advisory; no stamp): cannot create {}: {e}",
            out_dir.display()
        );
        return None;
    }
    let short = &assessment.digest["sha256:".len()..][..12];
    let file_name = format!("{}-{short}.json", stamp_file_stem(skill_id));
    if let Err(e) = std::fs::write(out_dir.join(&file_name), &assessment.artefact_json) {
        eprintln!("skillscan assess (advisory; no stamp): cannot retain artefact: {e}");
        return None;
    }
    if assessment.level == "high" || assessment.level == "critical" {
        append_advisory_hold(state_dir, skill_id, &assessment);
    }
    Some(json!({
        "level": assessment.level,
        "model": assessment.model,
        "dropped_nonverbatim": assessment.dropped_nonverbatim,
        "digest": assessment.digest,
        "artefact": format!("slice-assessments/{file_name}"),
    }))
}

/// A filesystem-safe stem for a retained artefact file name:
/// the skill id with every character outside
/// `[A-Za-z0-9._-]` folded to `-`, bounded to 64 chars.
fn stamp_file_stem(skill_id: &str) -> String {
    let mut stem: String = skill_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    stem.truncate(64);
    if stem.is_empty() {
        stem.push_str("skill");
    }
    stem
}

/// Append ONE advisory line to the state-dir hold queue
/// (`skillscan-holds.jsonl`), kind-tagged so it is
/// distinguishable from a deterministic hold at a glance.
/// Surfacing only: nothing reads this file for any verify
/// or serve decision. Write failures are best-effort.
fn append_advisory_hold(state_dir: &Path, skill_id: &str, assessment: &Assessment) {
    let line = json!({
        "kind": "advisory-assessment",
        "at": crate::today(),
        "skill": skill_id,
        "level": assessment.level,
        "digest": assessment.digest,
    });
    let path = state_dir.join("skillscan-holds.jsonl");
    let _ = std::fs::create_dir_all(state_dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = writeln!(f, "{line}");
    }
}

#[cfg(test)]
mod assess_tests {
    use super::*;

    /// The step-3B stub checker (the lane's shared fixture
    /// shape): `assess` answers a canned step-3A artefact
    /// whose level is keyed on ASSESS-<LEVEL> marker files,
    /// with ASSESS-FAIL (exit 1) and ASSESS-GARBAGE
    /// (non-JSON) failure markers and an ASSESS-DROPPED
    /// count marker. The legacy variant answers `assess`
    /// with exit 1, like a checker binary with no assess
    /// verb. All inert text; nothing scanned is executed.
    fn stub_script(legacy: bool) -> String {
        let assess_branch = if legacy {
            "echo 'error: unknown verb: assess' >&2; exit 1\n"
        } else {
            "if [ -e \"$target/ASSESS-FAIL\" ]; then echo 'stub assess boom' >&2; exit 1; fi\n\
             if [ -e \"$target/ASSESS-GARBAGE\" ]; then echo 'this is not json'; exit 0; fi\n\
             level=none\n\
             if [ -e \"$target/ASSESS-LOW\" ]; then level=low; fi\n\
             if [ -e \"$target/ASSESS-MEDIUM\" ]; then level=medium; fi\n\
             if [ -e \"$target/ASSESS-HIGH\" ]; then level=high; fi\n\
             if [ -e \"$target/ASSESS-CRITICAL\" ]; then level=critical; fi\n\
             dropped=0\n\
             if [ -e \"$target/ASSESS-DROPPED\" ]; then dropped=3; fi\n\
             printf '{\"target\":\"%s\",\"model\":\"%s\",\"advisory\":true,\"deterministic_reference\":{\"verdict\":\"FINDINGS\",\"score\":50,\"source\":\"check (stub)\"},\"dropped_nonverbatim\":%s,\"extractions\":[],\"assessment\":{\"findings\":[],\"level\":\"%s\"}}' \"$target\" \"$model\" \"$dropped\" \"$level\"\n\
             exit 0\n"
        };
        format!(
            "#!/bin/sh\n\
             verb=\"\"; target=\"\"; model=\"\"; prev=\"\"\n\
             for a in \"$@\"; do\n\
               if [ \"$prev\" = \"--model\" ]; then model=\"$a\"; fi\n\
               if [ -z \"$verb\" ] && [ \"$a\" = \"assess\" ]; then verb=\"$a\"; prev=\"$a\"; continue; fi\n\
               if [ -n \"$verb\" ] && [ \"$prev\" = \"$verb\" ] && [ -z \"$target\" ]; then target=\"$a\"; fi\n\
               prev=\"$a\"\n\
             done\n\
             if [ \"$verb\" = \"assess\" ]; then {assess_branch} fi\n\
             echo 'error: unknown verb' >&2; exit 1\n"
        )
    }

    fn stub_bin(tag: &str, legacy: bool) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("bespoke-s3b-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("stub-skillscan.sh");
        std::fs::write(&script, stub_script(legacy)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (dir, script)
    }

    fn skill(base: &Path, name: &str, markers: &[&str]) -> PathBuf {
        let dir = base.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\nname: x\n---\nbody\n").unwrap();
        for m in markers {
            std::fs::write(dir.join(m), "inert\n").unwrap();
        }
        dir
    }

    fn cfg() -> AssessConfig {
        AssessConfig {
            model: "stub-model".to_string(),
            rose_url: None,
        }
    }

    #[test]
    fn assess_returns_validated_artefact_with_digest() {
        let (base, bin) = stub_bin("assess", false);
        let dir = skill(&base, "crit", &["ASSESS-CRITICAL", "ASSESS-DROPPED"]);
        let a = assess(&bin, None, &dir, &cfg()).unwrap();
        assert_eq!(a.level, "critical");
        assert_eq!(a.model, "stub-model");
        assert_eq!(a.dropped_nonverbatim, 3);
        assert_eq!(
            a.digest,
            format!(
                "sha256:{}",
                crate::skillserve::sha256_hex(a.artefact_json.as_bytes())
            )
        );
        let parsed: Value = serde_json::from_str(&a.artefact_json).unwrap();
        assert_eq!(parsed["assessment"]["level"], "critical");
    }

    #[test]
    fn assess_legacy_binary_is_an_error_not_a_level() {
        let (base, bin) = stub_bin("legacy", true);
        let dir = skill(&base, "plain", &[]);
        let err = assess(&bin, None, &dir, &cfg()).unwrap_err();
        assert!(err.contains("assess"), "{err}");
        let data = base.join("state");
        assert!(stamp_advisory_at(&bin, None, &dir, Some(&cfg()), &data, "plain").is_none());
        assert!(!data.join("skillscan-holds.jsonl").exists());
    }

    #[test]
    fn stamp_critical_retains_artefact_and_appends_one_advisory_hold() {
        let (base, bin) = stub_bin("stamp", false);
        let data = base.join("state");
        let dir = skill(&base, "crit", &["ASSESS-CRITICAL"]);
        let stamp = stamp_advisory_at(&bin, None, &dir, Some(&cfg()), &data, "crit").unwrap();
        assert_eq!(stamp["level"], "critical");
        assert_eq!(stamp["model"], "stub-model");
        assert_eq!(stamp["dropped_nonverbatim"], 0);
        let retained = data.join(stamp["artefact"].as_str().unwrap());
        let artefact: Value =
            serde_json::from_str(&std::fs::read_to_string(&retained).unwrap()).unwrap();
        assert_eq!(artefact["assessment"]["level"], "critical");
        let holds = std::fs::read_to_string(data.join("skillscan-holds.jsonl")).unwrap();
        let lines: Vec<&str> = holds.lines().collect();
        assert_eq!(lines.len(), 1, "{holds}");
        let line: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(line["kind"], "advisory-assessment");
        assert_eq!(line["skill"], "crit");
        assert_eq!(line["level"], "critical");
        assert_eq!(line["digest"], stamp["digest"]);
        let calm = skill(&base, "calm", &[]);
        let stamp = stamp_advisory_at(&bin, None, &calm, Some(&cfg()), &data, "calm").unwrap();
        assert_eq!(stamp["level"], "none");
        let holds = std::fs::read_to_string(data.join("skillscan-holds.jsonl")).unwrap();
        assert_eq!(holds.lines().count(), 1);
    }

    #[test]
    fn failed_or_garbage_assess_stamps_nothing() {
        let (base, bin) = stub_bin("fail", false);
        let data = base.join("state");
        for (name, marker) in [("boom", "ASSESS-FAIL"), ("junk", "ASSESS-GARBAGE")] {
            let dir = skill(&base, name, &[marker]);
            assert!(stamp_advisory_at(&bin, None, &dir, Some(&cfg()), &data, name).is_none());
        }
        assert!(!data.join("skillscan-holds.jsonl").exists());
        assert!(!data.join("slice-assessments").exists());
    }

    #[test]
    fn no_model_configured_stamps_nothing() {
        let (base, bin) = stub_bin("nomodel", false);
        let data = base.join("state");
        let dir = skill(&base, "crit", &["ASSESS-CRITICAL"]);
        assert!(stamp_advisory_at(&bin, None, &dir, None, &data, "crit").is_none());
        assert!(!data.exists());
    }
}
