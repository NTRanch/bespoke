//! bespoke — the NTRanch fleet skill/agent-card manager.
//!
//! Bespoke is gunsmith's NSFW twin: the same card/skill manager
//! mechanism, scoped to the NTRanch-side fleet. It censuses the
//! NTRanch members installed under /opt, verifies each member's
//! agent card against its live tools/list, regenerates cards
//! from the live surface, censuses the NSFW-side skill corpus,
//! and carries the nanolize trim surface (`skill_trim` /
//! `tree_trim`) at parity with gunsmith's v1.1 trim spec. It
//! also carries the template-manager write path for the
//! boudoir catalogue (`catalogue_status` / `catalogue_queue`
//! / `catalogue_enrol`) — gunsmith's write-path mechanism
//! mirrored onto boudoir's `boudoir-catalogue/1` shape.
//!
//! Bloch law is absolute here: bespoke's roster, census data,
//! trim artefacts, and state live on the NTRanch side only. Its
//! roster is its own file (never the qompassai fleet manifest),
//! its mirror root is the NTRanch mirror tree only, and an /opt
//! directory joins its roll only when it is rostered or its
//! server.json registry name sits under `io.github.NTRanch/`.
//! The shared elements with gunsmith are exactly two: the
//! mechanism (this architecture) and the `nanolize` crate.
//!
//! Surfaces (dual-usability): an rmcp MCP server (modern era
//! only, 2026-07-28), a CLI, and a ratatui TUI — all three over
//! the same library operations in [`ops`].

#![forbid(unsafe_code)]

pub mod adapt;
pub mod fileconfig;
pub mod app;
pub mod card;
pub mod catalogue;
pub mod client;
pub mod events;
pub mod extconf;
pub mod fleet;
pub mod guard;
pub mod ops;
pub mod registry;
pub mod regverify;
pub mod seal;
pub mod server;
pub mod skills;
pub mod skillserve;
pub mod taskgate;
pub mod trim;
pub mod trimgate;
pub mod tui;

use std::path::PathBuf;

/// Runtime configuration: where bespoke's fleet lives. Every
/// root is overridable by flag or environment so the same
/// binary runs against fixture fleets in tests and the real
/// NTRanch fleet in production.
#[derive(Debug, Clone)]
pub struct Config {
    /// The /opt root holding one directory per fleet member.
    pub opt_root: PathBuf,
    /// Bespoke's own roster of record (bespoke-roster.md) —
    /// authored and held on the NTRanch side.
    pub roster_path: PathBuf,
    /// The one mirror root: `~/.GH/NTRanch`.
    pub mirror_root: PathBuf,
    /// The boudoir catalogue tree: the catalogue write path
    /// reads `catalogue/catalogue.json` under this root and
    /// lands pin-move commits in its git tree
    /// (`BESPOKE_CATALOGUE_ROOT` / `--catalogue-root`,
    /// default the boudoir mirror under `mirror_root`).
    pub catalogue_root: PathBuf,
    /// Skill corpus roots (dirs whose subdirectories are
    /// skills). The default is the shared estate corpus,
    /// `~/workspace/custom-skills` — the same tree gunsmith
    /// censuses by default (Owner ruling 2026-12-10: bespoke's
    /// default skills scope aligns with gunsmith's);
    /// `--skills-root` adds more. The NTRanch mirrors'
    /// `skills/` dirs are always scanned in addition.
    pub skills_roots: Vec<PathBuf>,
    /// Extra operator-declared roots for the trim gate: a trim
    /// tree must canonicalise under the mirror root, a skills
    /// root, or one of these (`BESPOKE_TRIM_ROOTS` /
    /// `--trim-root`). Declared roots bound the only trees
    /// whose check suites bespoke will ever execute.
    pub trim_roots: Vec<PathBuf>,
    /// Bespoke's own state: trim workspaces + trim-state.json.
    pub state_dir: PathBuf,
    /// Operator home, for default resolution.
    pub home: PathBuf,
}

impl Config {
    /// Resolve from environment + defaults. Flags are applied by
    /// the caller after this.
    pub fn from_env() -> Config {
        // The XDG config file layer: env vars keep precedence,
        // flags are applied by the caller after this, and the
        // compiled defaults close the chain. A malformed file
        // warns once and the defaults stand.
        let file = crate::fileconfig::FileConfig::load_or_default();
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        let opt_root = std::env::var("BESPOKE_OPT_ROOT")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| file.opt_root.clone())
            .unwrap_or_else(|| PathBuf::from("/opt"));
        let roster_path = resolve_roster_with_file(&home, &opt_root, file.roster.as_deref());
        let mirror_root = std::env::var("BESPOKE_MIRROR_ROOT")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| file.mirror_root.clone())
            .unwrap_or_else(|| home.join(".GH").join("NTRanch"));
        let state_dir = std::env::var("BESPOKE_STATE_DIR")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| file.state_dir.clone())
            .unwrap_or_else(|| {
                // XDG fleet standard (2026-12-08): runtime
                // state lives under $XDG_DATA_HOME, whose spec
                // fallback is ~/.local/share.
                // BESPOKE_STATE_DIR overrides.
                match std::env::var("XDG_DATA_HOME") {
                    Ok(dir) if !dir.is_empty() => PathBuf::from(dir).join("bespoke"),
                    _ => home.join(".local").join("share").join("bespoke"),
                }
            });
        let skills_roots = if file.skills_roots.is_empty() {
            vec![home.join("workspace").join("custom-skills")]
        } else {
            file.skills_roots.clone()
        };
        let trim_roots = std::env::var_os("BESPOKE_TRIM_ROOTS")
            .map(|value| std::env::split_paths(&value).collect())
            .unwrap_or_else(|| file.trim_roots.clone());
        let catalogue_root = std::env::var("BESPOKE_CATALOGUE_ROOT")
            .ok()
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| file.catalogue_root.clone())
            .unwrap_or_else(|| mirror_root.join("boudoir"));
        Config {
            opt_root,
            roster_path,
            mirror_root,
            catalogue_root,
            skills_roots,
            trim_roots,
            state_dir,
            home,
        }
    }
}

/// Roster resolution order: `$BESPOKE_ROSTER`, the installed
/// copy under bespoke's own /opt specs, the build seat's tree
/// copy. First existing path wins; if none exists the installed
/// candidate is returned so the census can report the roster as
/// missing rather than guess.
fn resolve_roster(home: &std::path::Path, opt_root: &std::path::Path) -> PathBuf {
    resolve_roster_with_file(home, opt_root, None)
}

/// Roster resolution with the config file's `roster` setting
/// layered under `$BESPOKE_ROSTER`.
fn resolve_roster_with_file(
    home: &std::path::Path,
    opt_root: &std::path::Path,
    file_roster: Option<&std::path::Path>,
) -> PathBuf {
    if let Ok(p) = std::env::var("BESPOKE_ROSTER")
        && !p.is_empty()
    {
        return PathBuf::from(p);
    }
    if let Some(p) = file_roster
        && !p.as_os_str().is_empty()
    {
        return p.to_path_buf();
    }
    let candidates = [
        opt_root
            .join("bespoke")
            .join("specs")
            .join("bespoke-roster.md"),
        home.join(".local")
            .join("share")
            .join("pax")
            .join("bespoke-build-20261208")
            .join("bespoke")
            .join("specs")
            .join("bespoke-roster.md"),
    ];
    for c in &candidates {
        if c.exists() {
            return c.clone();
        }
    }
    candidates[0].clone()
}

/// Current UTC time as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`),
/// for registry and receipt stamps (the gunsmith twin's
/// helper of the same name; bespoke carried only `today`).
pub fn now_utc() -> String {
    std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Today's date as `YYYY-MM-DD` (for generatedFrom stamps).
pub fn today() -> String {
    std::process::Command::new("date")
        .arg("+%F")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}
