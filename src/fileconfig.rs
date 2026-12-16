//! The XDG config file layer (Owner ruling 2026-12-15: every
//! estate server reads a real config file).
//!
//! File: `$XDG_CONFIG_HOME/bespoke/bespoke.toml`, falling back
//! to `~/.config/bespoke/bespoke.toml` when `XDG_CONFIG_HOME`
//! is unset or empty. Precedence per setting: CLI flag >
//! environment > config file > compiled-in default. A missing
//! file is the defaults; a malformed file warns on stderr and
//! the defaults stand (bespoke's `from_env` has no error
//! channel, and a census tool must not die on a typo — the
//! warning names the file and the error).

use std::path::PathBuf;

use serde::Deserialize;

/// The file's settings, mirroring the `BESPOKE_*` contract.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    /// `BESPOKE_OPT_ROOT` layer.
    pub opt_root: Option<PathBuf>,
    /// `BESPOKE_ROSTER` layer.
    pub roster: Option<PathBuf>,
    /// `BESPOKE_MIRROR_ROOT` layer.
    pub mirror_root: Option<PathBuf>,
    /// `BESPOKE_STATE_DIR` layer.
    pub state_dir: Option<PathBuf>,
    /// `BESPOKE_CATALOGUE_ROOT` layer.
    pub catalogue_root: Option<PathBuf>,
    /// Skill corpus roots (the `--skills-root` set's base;
    /// replaces the single compiled default when non-empty).
    #[serde(default)]
    pub skills_roots: Vec<PathBuf>,
    /// `BESPOKE_TRIM_ROOTS` layer (a TOML array, not the
    /// env var's path-list syntax).
    #[serde(default)]
    pub trim_roots: Vec<PathBuf>,
}

/// The config file's path, from explicit parts (testable).
fn config_path_from(
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let base = match xdg {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(home?).join(".config"),
    };
    Some(base.join("bespoke").join("bespoke.toml"))
}

/// The config file's path under the live environment.
pub fn config_path() -> Option<PathBuf> {
    config_path_from(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

impl FileConfig {
    /// Load the file; missing is defaults, malformed warns
    /// and is defaults.
    pub fn load_or_default() -> FileConfig {
        let Some(path) = config_path() else {
            return FileConfig::default();
        };
        if !path.is_file() {
            return FileConfig::default();
        }
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| toml::from_str(&text).map_err(|e| e.to_string()))
        {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!(
                    "bespoke: config {}: {e}; using compiled defaults",
                    path.display()
                );
                FileConfig::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_prefers_xdg_then_home() {
        assert_eq!(
            config_path_from(Some("/tmp/xdg".into()), Some("/home/op".into())),
            Some(PathBuf::from("/tmp/xdg/bespoke/bespoke.toml"))
        );
        assert_eq!(
            config_path_from(Some("".into()), Some("/home/op".into())),
            Some(PathBuf::from("/home/op/.config/bespoke/bespoke.toml"))
        );
        assert_eq!(config_path_from(None, None), None);
    }

    #[test]
    fn file_parses_and_rejects_unknown_keys() {
        let cfg: FileConfig = toml::from_str(
            "opt_root = \"/srv/opt\"\ntrim_roots = [\"/a\", \"/b\"]\n",
        )
        .expect("parse");
        assert_eq!(cfg.opt_root, Some(PathBuf::from("/srv/opt")));
        assert_eq!(cfg.trim_roots.len(), 2);
        assert!(toml::from_str::<FileConfig>("bogus = 1").is_err());
    }
}
