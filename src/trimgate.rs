//! The trim gate: the deciding check at the top of `trim_run`.
//!
//! Audit finding E-1 (with P-13): bespoke's trim tools ran a
//! pointed-at directory's Python check suite with no gate and
//! no root — a tool caller chose the tree, and the tree's code
//! executed. The cure (Matt's re-scope ruling, 2026-12-09) is
//! this gate, called from `trim_run` before any stage runs —
//! before the workspace is created, before any nanolize op,
//! before the crate's suite sink (`run_suite`) can be reached.
//! Non-execution of a refused tree is a property of this
//! position in the call path, not of anything the gate runs.
//!
//! The gate decides three things, in order:
//!
//! 1. **Path arguments are paths.** Every path-bearing
//!    argument (`path`, `skill`, `capabilities`, `candidate`,
//!    `freeze_dir`, `checks_dir`) is refused by name when its
//!    value is command-shaped: empty, flag-shaped (a leading
//!    `-`), or carrying whitespace, control characters, or
//!    shell metacharacters. The pipeline spawns fixed argv
//!    with no shell, so a plain path is all any of these
//!    values may ever need to be.
//! 2. **The tree sits under an operator-declared root.** The
//!    tree is canonicalised and must resolve under the mirror
//!    root, a configured skills root, or an operator trim
//!    root (`BESPOKE_TRIM_ROOTS` / `--trim-root`) — the roots
//!    are operator configuration, never tool arguments.
//!    Canonicalisation is the check (never a string prefix):
//!    a symlinked tree that resolves outside every declared
//!    root is refused.
//! 3. **`checks_dir` stays inside the tree.** The effective
//!    checks directory — the `checks_dir` argument when
//!    given, else the one the caller-supplied capabilities
//!    file names, else `checks` — must resolve inside the
//!    canonicalised tree. That directory's suite is what the
//!    pipeline executes; a checks dir outside the tree would
//!    run code the root confinement never saw.
//!
//! Every refusal is a typed `BSP-TRIM-GATE` failure naming
//! the argument or path and the reason. Network/process
//! sandboxing of the suite child is a named remainder (no
//! sandbox rung exists in the estate); the sink's own
//! defence in depth is the environment allowlist in
//! `nanolize::nano::run_suite`.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::Config;
use crate::ops::Failure;

/// The gate's refusal code, for every refusal class.
const GATE_CODE: &str = "BSP-TRIM-GATE";

/// Path-bearing argument names, in refusal-report order.
const PATH_ARGS: [&str; 6] = [
    "path",
    "skill",
    "capabilities",
    "candidate",
    "freeze_dir",
    "checks_dir",
];

fn gate_refusal(message: String) -> Failure {
    Failure::domain(GATE_CODE, message)
}

/// Why a value is not a plain path, when it is not: a short
/// reason naming the first offending property found.
fn command_shaped_reason(value: &str) -> Option<String> {
    if value.is_empty() {
        return Some("the value is empty".to_string());
    }
    if value.starts_with('-') {
        return Some("it starts with '-' (flag-shaped)".to_string());
    }
    for ch in value.chars() {
        if ch.is_whitespace() || ch.is_control() {
            return Some(format!(
                "it contains whitespace or a control character ({ch:?})"
            ));
        }
        if matches!(ch, ';' | '&' | '|' | '$' | '`' | '\\' | '<' | '>') {
            return Some(format!("it contains the shell metacharacter '{ch}'"));
        }
    }
    None
}

/// The operator-declared roots a trim tree may sit under:
/// the mirror root, every configured skills root, and every
/// operator trim root — canonicalised, existing ones only
/// (a root that does not resolve confers nothing).
fn declared_roots(cfg: &Config) -> Vec<PathBuf> {
    let mut candidates = vec![cfg.mirror_root.clone()];
    candidates.extend(cfg.skills_roots.iter().cloned());
    candidates.extend(cfg.trim_roots.iter().cloned());
    let mut roots: Vec<PathBuf> = Vec::new();
    for root in candidates {
        if let Ok(canon) = fs::canonicalize(&root)
            && !roots.contains(&canon)
        {
            roots.push(canon);
        }
    }
    roots
}

/// The checks directory the run would use, as a raw string:
/// the argument when given, else the caller-supplied
/// capabilities file's `checks_dir`, else the pipeline
/// default. (An unreadable or unparseable capabilities file
/// fails downstream before any suite runs; the gate then
/// judges the default.)
fn effective_checks_dir(args: &Value) -> String {
    if let Some(raw) = args.get("checks_dir").and_then(Value::as_str) {
        return raw.to_string();
    }
    if let Some(caps_path) = args.get("capabilities").and_then(Value::as_str)
        && let Ok(text) = fs::read_to_string(caps_path)
        && let Ok(caps) = serde_json::from_str::<Value>(&text)
        && let Some(raw) = caps.get("checks_dir").and_then(Value::as_str)
    {
        return raw.to_string();
    }
    "checks".to_string()
}

/// Resolve `raw` (absolute, or relative to `base`) to the
/// location it names, without requiring the full path to
/// exist: `..` is folded lexically first (popping past the
/// filesystem root is an escape and resolves to `None`),
/// then the deepest existing ancestor is canonicalised —
/// resolving every symlink on the existing prefix — and the
/// remaining tail, whose components do not exist yet and so
/// cannot be symlinks, is re-appended.
fn resolve_location(base: &Path, raw: &Path) -> Option<PathBuf> {
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        base.join(raw)
    };
    let mut folded = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !folded.pop() {
                    return None;
                }
            }
            other => folded.push(other.as_os_str()),
        }
    }
    let mut ancestor: &Path = &folded;
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !ancestor.exists() {
        tail.push(ancestor.file_name()?.to_os_string());
        ancestor = ancestor.parent()?;
    }
    let mut resolved = fs::canonicalize(ancestor).ok()?;
    for comp in tail.iter().rev() {
        resolved.push(comp);
    }
    Some(resolved)
}

/// The gate's decision for one trim run. On success, returns
/// the canonicalised tree; on refusal, a `BSP-TRIM-GATE`
/// failure. Called at the top of `trim_run`, before any
/// stage runs.
pub fn decide(cfg: &Config, tree: &Path, args: &Value) -> Result<PathBuf, Failure> {
    // (1) Path arguments are paths, refused by name.
    for name in PATH_ARGS {
        if let Some(value) = args.get(name).and_then(Value::as_str)
            && let Some(reason) = command_shaped_reason(value)
        {
            return Err(gate_refusal(format!(
                "argument `{name}` is not a plain path ({reason}): {value:?} \
                 — refused before any trim stage runs"
            )));
        }
    }
    // (2) The tree sits under an operator-declared root.
    let canonical_tree = fs::canonicalize(tree).map_err(|e| {
        gate_refusal(format!(
            "trim tree {} does not resolve: {e} — refused before any trim stage runs",
            tree.display()
        ))
    })?;
    let roots = declared_roots(cfg);
    if !roots.iter().any(|root| canonical_tree.starts_with(root)) {
        let root_list = if roots.is_empty() {
            "none of the declared roots resolves".to_string()
        } else {
            roots
                .iter()
                .map(|r| r.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        return Err(gate_refusal(format!(
            "trim tree {} is outside every operator-declared root ({root_list}) \
             — refused before any trim stage runs",
            canonical_tree.display()
        )));
    }
    // (3) The effective checks directory stays inside the tree.
    let raw_checks = effective_checks_dir(args);
    let resolved_checks =
        resolve_location(&canonical_tree, Path::new(&raw_checks)).ok_or_else(|| {
            gate_refusal(format!(
                "checks_dir {raw_checks:?} does not resolve \
                 — refused before any trim stage runs"
            ))
        })?;
    if !resolved_checks.starts_with(&canonical_tree) {
        return Err(gate_refusal(format!(
            "checks_dir {raw_checks:?} resolves to {}, outside the trim tree {} \
             — refused before any trim stage runs",
            resolved_checks.display(),
            canonical_tree.display()
        )));
    }
    Ok(canonical_tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("bespoke-trimgate-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn cfg_for(root: &Path) -> Config {
        Config {
            opt_root: root.join("opt"),
            roster_path: root.join("roster.md"),
            mirror_root: root.join("mirrors"),
            catalogue_root: root.join("boudoir"),
            skills_roots: vec![root.join("custom-skills")],
            trim_roots: vec![root.join("trim-roots")],
            state_dir: root.join("state"),
            home: root.to_path_buf(),
        }
    }

    fn make_tree(base: &Path) -> PathBuf {
        let tree = base.join("tree");
        fs::create_dir_all(tree.join("checks")).unwrap();
        tree
    }

    #[test]
    fn plain_tree_under_a_declared_root_is_admitted() {
        let root = temp_root("admit");
        let cfg = cfg_for(&root);
        for base in [
            root.join("mirrors"),
            root.join("custom-skills"),
            root.join("trim-roots"),
        ] {
            let tree = make_tree(&base);
            let decided = decide(&cfg, &tree, &serde_json::json!({})).unwrap();
            assert_eq!(decided, fs::canonicalize(&tree).unwrap());
        }
    }

    #[test]
    fn tree_outside_every_root_is_refused() {
        let root = temp_root("outside-cfg");
        let cfg = cfg_for(&root);
        let elsewhere = temp_root("outside-tree");
        let tree = make_tree(&elsewhere);
        let err = decide(&cfg, &tree, &serde_json::json!({})).unwrap_err();
        assert_eq!(err.code, GATE_CODE, "{err:?}");
        assert!(err.message.contains("outside every operator-declared root"));
    }

    #[test]
    fn symlinked_tree_escaping_its_root_is_refused() {
        let root = temp_root("link-cfg");
        let cfg = cfg_for(&root);
        let elsewhere = temp_root("link-target");
        let target = make_tree(&elsewhere);
        let link = root.join("trim-roots").join("link");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = decide(&cfg, &link, &serde_json::json!({})).unwrap_err();
        assert_eq!(err.code, GATE_CODE, "{err:?}");
    }

    #[test]
    fn command_shaped_values_are_refused_by_name() {
        let root = temp_root("shaped");
        let cfg = cfg_for(&root);
        let tree = make_tree(&root.join("trim-roots"));
        for value in [
            "checks; rm -rf x",
            "checks | cat",
            "a b",
            "-rf",
            "checks$HOME",
            "`id`",
            "a\\b",
            "a<b",
            "",
            "line\nbreak",
        ] {
            let args = serde_json::json!({"checks_dir": value});
            let err = decide(&cfg, &tree, &args).unwrap_err();
            assert_eq!(err.code, GATE_CODE, "value {value:?}: {err:?}");
            assert!(
                err.message.contains("`checks_dir`"),
                "value {value:?}: {}",
                err.message
            );
        }
        // A plain relative path is admitted.
        let args = serde_json::json!({"checks_dir": "checks/unit"});
        assert!(decide(&cfg, &tree, &args).is_ok());
    }

    #[test]
    fn checks_dir_escapes_are_refused() {
        let root = temp_root("checks-escape");
        let cfg = cfg_for(&root);
        let tree = make_tree(&root.join("trim-roots"));
        for value in ["../outside", "../../etc", "checks/../../outside"] {
            let args = serde_json::json!({"checks_dir": value});
            let err = decide(&cfg, &tree, &args).unwrap_err();
            assert_eq!(err.code, GATE_CODE, "value {value:?}: {err:?}");
        }
        // Absolute path outside the tree.
        let outside = temp_root("checks-abs").display().to_string();
        let args = serde_json::json!({"checks_dir": outside});
        let err = decide(&cfg, &tree, &args).unwrap_err();
        assert_eq!(err.code, GATE_CODE, "{err:?}");
        // A checks dir that is a symlink out of the tree.
        let elsewhere = temp_root("checks-link-target");
        let link = tree.join("linked-checks");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        let args = serde_json::json!({"checks_dir": "linked-checks"});
        let err = decide(&cfg, &tree, &args).unwrap_err();
        assert_eq!(err.code, GATE_CODE, "{err:?}");
    }

    #[test]
    fn caps_file_checks_dir_escape_is_refused() {
        let root = temp_root("caps-escape");
        let cfg = cfg_for(&root);
        let tree = make_tree(&root.join("trim-roots"));
        let caps = root.join("caps.json");
        fs::write(
            &caps,
            "{\"capabilities\": [], \"whitelist\": [], \"checks_dir\": \"../outside\"}",
        )
        .unwrap();
        let args = serde_json::json!({"capabilities": caps.display().to_string()});
        let err = decide(&cfg, &tree, &args).unwrap_err();
        assert_eq!(err.code, GATE_CODE, "{err:?}");
        assert!(err.message.contains("checks_dir"), "{}", err.message);
    }

    #[test]
    fn checks_dir_not_yet_existing_inside_is_admitted() {
        let root = temp_root("checks-new");
        let cfg = cfg_for(&root);
        let tree = make_tree(&root.join("trim-roots"));
        let args = serde_json::json!({"checks_dir": "suites/unit/deep"});
        assert!(decide(&cfg, &tree, &args).is_ok());
    }
}
