//! The skillscan gate: bespoke's skill-intake check against
//! the estate malicious-skill checker (`skillscan`, hatch
//! `~/workspace/malicious-skill-checker-20261230`, DESIGN.md /
//! BUILD.md there). Skill content is untrusted data: the gate
//! only ever *invokes the checker binary* over a skill
//! directory; it never executes, sources, or installs anything
//! the checker scanned. This is bespoke's own copy of the gate
//! design (Bloch law: no code is shared with the Qompass-side
//! twin; the only shared element is the checker binary both
//! sides invoke).
//!
//! Verdict mapping (the checker's exit codes, BUILD.md):
//! - `2` BLOCK — intake refuses the skill: `skill_verify`
//!   fails with `BSP-SKILLSCAN-BLOCK`, and the census marks
//!   the skill `held` with its findings, so the hold surfaces
//!   for an Owner ruling instead of the skill passing silently.
//! - `1` FINDINGS — below block: the scan report rides on the
//!   census / verify output, surfaced, never hidden.
//! - `0` CLEAN — verdict recorded on the output.
//! - checker unavailable (binary missing, spawn failure, or
//!   no parseable verdict) — intake of a skill fails closed:
//!   `skill_verify` fails with `BSP-SKILLSCAN-UNAVAILABLE`.
//!   The census, a fleet-wide report, records `unavailable`
//!   per skill instead of failing the whole census (its
//!   existing posture: report disagreements, never crash).
//!
//! Settings, in precedence order: env `BESPOKE_SKILLSCAN_BIN` /
//! `BESPOKE_SKILLSCAN_INTEL` > defaults (binary
//! `$HOME/.local/bin/skillscan`; intel
//! `<state_dir>/skillscan-intel.json`, passed only when the
//! file exists — the checker otherwise falls back to its own
//! resolution). Bespoke keeps its OWN intel cache; refresh it
//! with `skillscan --intel <cache> refresh`. (Bespoke's binary
//! reads no config file today — `bespoke.toml` is not parsed
//! by any code path — so env is the config layer of record
//! here, as for bespoke's other settings.)

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The checker's verdict for one skill directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Clean,
    Findings,
    Block,
}

/// One completed scan: the verdict plus the checker's `--json`
/// report, carried verbatim on the intake output.
#[derive(Debug, Clone)]
pub struct Scan {
    pub verdict: Verdict,
    pub report: Value,
}

/// The gate: checker binary + optional intel bundle override.
/// `Gate::off()` is the explicit no-gate value (tests);
/// production callers use [`Gate::from_env`].
#[derive(Debug, Clone)]
pub enum Gate {
    On {
        bin: PathBuf,
        intel: Option<PathBuf>,
    },
    Off,
}

impl Gate {
    /// Resolve the production gate: env > defaults, per the
    /// module docs. The default intel cache lives under
    /// bespoke's state dir, resolved the way
    /// [`crate::Config::from_env`] resolves it.
    pub fn from_env() -> Gate {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let bin = std::env::var_os("BESPOKE_SKILLSCAN_BIN")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("bin").join("skillscan"));
        let intel = std::env::var_os("BESPOKE_SKILLSCAN_INTEL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| default_state_dir(&home).join("skillscan-intel.json"));
        Gate::On {
            bin,
            intel: intel.is_file().then_some(intel),
        }
    }

    /// The gate disabled: scans report `unavailable` with the
    /// detail `gate off`, so callers apply their unavailable
    /// posture rather than silently skipping the check.
    pub fn off() -> Gate {
        Gate::Off
    }

    /// Run the checker over one skill directory. `Err(detail)`
    /// is the unavailable case (binary missing, spawn failure,
    /// non-verdict output) — never a verdict.
    pub fn scan(&self, dir: &Path) -> Result<Scan, String> {
        let (bin, intel) = match self {
            Gate::On { bin, intel } => (bin, intel),
            Gate::Off => return Err("gate off".to_string()),
        };
        let mut cmd = Command::new(bin);
        if let Some(intel) = intel {
            cmd.arg("--intel").arg(intel);
        }
        cmd.arg("check").arg(dir).arg("--json");
        let out = cmd
            .output()
            .map_err(|e| format!("skillscan unavailable ({}): {e}", bin.display()))?;
        let report: Value = serde_json::from_slice(&out.stdout).map_err(|_| {
            format!(
                "skillscan unavailable ({}): exit {:?}, no verdict: {}",
                bin.display(),
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).trim()
            )
        })?;
        let verdict = match report["verdict"].as_str() {
            Some("BLOCK") => Verdict::Block,
            Some("FINDINGS") => Verdict::Findings,
            Some("CLEAN") => Verdict::Clean,
            other => {
                return Err(format!(
                    "skillscan unavailable ({}): unexpected verdict {other:?}",
                    bin.display()
                ));
            }
        };
        Ok(Scan { verdict, report })
    }
}

/// Bespoke's state dir, resolved the same way
/// [`crate::Config::from_env`] resolves it, for the default
/// intel cache home.
fn default_state_dir(home: &Path) -> PathBuf {
    if let Ok(p) = std::env::var("BESPOKE_STATE_DIR")
        && !p.is_empty()
    {
        return PathBuf::from(p);
    }
    match std::env::var("XDG_DATA_HOME") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir).join("bespoke"),
        _ => home.join(".local").join("share").join("bespoke"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An inert test double for the checker binary: verdicts are
    /// keyed on marker FILES in the scanned dir (BLOCKME /
    /// WARNME), never on executing anything in it.
    fn fake_gate(tag: &str) -> (PathBuf, Gate) {
        let dir =
            std::env::temp_dir().join(format!("bespoke-skillscan-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-skillscan.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\n\
             target=\"\"\n\
             prev=\"\"\n\
             for a in \"$@\"; do if [ \"$prev\" = \"check\" ]; then target=\"$a\"; fi; prev=\"$a\"; done\n\
             if [ -e \"$target/BLOCKME\" ]; then echo '{\"verdict\":\"BLOCK\",\"score\":999,\"findings\":[]}'; exit 2; fi\n\
             if [ -e \"$target/WARNME\" ]; then echo '{\"verdict\":\"FINDINGS\",\"score\":50,\"findings\":[]}'; exit 1; fi\n\
             echo '{\"verdict\":\"CLEAN\",\"score\":0,\"findings\":[]}'; exit 0\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (
            dir,
            Gate::On {
                bin: script,
                intel: None,
            },
        )
    }

    #[test]
    fn verdicts_map_from_exit_and_json() {
        let (base, gate) = fake_gate("verdicts");
        let blocked = base.join("blocked");
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::write(blocked.join("BLOCKME"), "inert\n").unwrap();
        let clean = base.join("clean");
        std::fs::create_dir_all(&clean).unwrap();
        assert_eq!(gate.scan(&blocked).unwrap().verdict, Verdict::Block);
        assert_eq!(gate.scan(&clean).unwrap().verdict, Verdict::Clean);
    }

    #[test]
    fn missing_binary_is_unavailable_not_a_verdict() {
        let gate = Gate::On {
            bin: PathBuf::from("/nonexistent/skillscan"),
            intel: None,
        };
        let err = gate.scan(Path::new("/tmp")).unwrap_err();
        assert!(err.contains("unavailable"), "{err}");
        assert!(Gate::off().scan(Path::new("/tmp")).is_err());
    }
}
