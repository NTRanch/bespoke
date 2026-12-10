//! Core nano-freeze/1 machinery: tree walking, hashing, the token
//! census, capability files, and the unittest check-suite runner.
//!
//! Semantics mirror the estate's practised protocol exactly (the same
//! measures the bunker pilot was gated on): identical tokeniser,
//! identical tree-hash construction, identical unittest-output parser,
//! so numbers produced here are comparable with the pilot's record.

use crate::json::Json;
use crate::sha256::{sha256_file, sha256_hex, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const MAX_FILES: usize = 1_000_000;

pub const EXCLUDE_DIRS: [&str; 4] = [".git", "__pycache__", ".nano-freeze", "node_modules"];

pub const SOURCE_EXTS: [&str; 17] = [
    ".py", ".rs", ".js", ".ts", ".lua", ".c", ".h", ".cpp", ".hpp", ".go", ".java", ".toml",
    ".yaml", ".yml", ".json", ".cfg", ".ini",
];

/// All files under `root` as sorted relative paths (`/` separators),
/// artefact directories and `.pyc` files excluded.
pub fn tree_files(root: &Path) -> std::io::Result<Vec<String>> {
    let mut out = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = fs::read_dir(&dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                if !EXCLUDE_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
            } else if ft.is_file() || ft.is_symlink() {
                if name.ends_with(".pyc") {
                    continue;
                }
                let rel = path
                    .strip_prefix(root)
                    .expect("walk stays under root")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push(rel);
            }
        }
    }
    assert!(out.len() <= MAX_FILES, "tree exceeds MAX_FILES bound");
    out.sort();
    Ok(out)
}

/// Per-file sha256 plus one combined hash over (relpath, hash) pairs:
/// for each file in order, `relpath \0 hex \n` feeds the combiner.
pub fn hash_tree(
    root: &Path,
    relpaths: &[String],
) -> std::io::Result<(BTreeMap<String, String>, String)> {
    let mut per_file = BTreeMap::new();
    let mut combined = Sha256::new();
    for rel in relpaths {
        let digest = sha256_file(&root.join(rel))?;
        combined.update(rel.as_bytes());
        combined.update(b"\0");
        combined.update(digest.as_bytes());
        combined.update(b"\n");
        per_file.insert(rel.clone(), digest);
    }
    Ok((per_file, crate::sha256::hex(&combined.finalize())))
}

/// Copy a tree, excluding artefact dirs and `.pyc` files at any depth.
pub fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for rel in tree_files(src)? {
        let from = src.join(&rel);
        // tree_files already excluded .pyc and artefact dirs.
        let to = dst.join(&rel);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        // Preserve symlinks as symlinks; copy regular files.
        let md = fs::symlink_metadata(&from)?;
        if md.file_type().is_symlink() {
            let target = fs::read_link(&from)?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &to)?;
            #[cfg(not(unix))]
            fs::copy(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

pub fn read_json_file(path: &Path) -> Result<Json, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::json::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn write_json_file(path: &Path, v: &Json) -> std::io::Result<()> {
    let mut text = crate::json::to_pretty(v);
    text.push('\n');
    fs::write(path, text)
}

pub fn file_sha256_hex(path: &Path) -> std::io::Result<String> {
    sha256_file(path)
}

pub fn basename(path: &Path) -> String {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    abs.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// ---------- capabilities ----------

#[derive(Debug, Clone)]
pub struct Capability {
    pub name: String,
    pub paths: Vec<String>,
    pub disable_action: String,
    pub disable_paths: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Capabilities {
    pub capabilities: Vec<Capability>,
    pub whitelist: Vec<String>,
    pub checks_dir: Option<String>,
}

pub fn load_capabilities(path: &Path) -> Result<Capabilities, String> {
    let data = read_json_file(path)?;
    let caps = data
        .get("capabilities")
        .and_then(|c| c.as_arr())
        .filter(|a| !a.is_empty())
        .ok_or("capabilities file: 'capabilities' must be a non-empty list")?;
    let mut capabilities = Vec::new();
    for cap in caps {
        let name = cap
            .get("name")
            .and_then(|n| n.as_str())
            .ok_or("each capability needs 'name' and 'paths'")?
            .to_string();
        let paths = string_list(cap.get("paths")).ok_or("each capability needs 'paths'")?;
        let (action, dpaths) = match cap.get("disable") {
            Some(d) => {
                let action = d
                    .get("action")
                    .and_then(|a| a.as_str())
                    .unwrap_or("remove")
                    .to_string();
                let dpaths = string_list(d.get("paths")).unwrap_or_else(|| paths.clone());
                (action, dpaths)
            }
            None => ("remove".to_string(), paths.clone()),
        };
        capabilities.push(Capability {
            name,
            paths,
            disable_action: action,
            disable_paths: dpaths,
        });
    }
    Ok(Capabilities {
        capabilities,
        whitelist: string_list(data.get("whitelist")).unwrap_or_default(),
        checks_dir: data
            .get("checks_dir")
            .and_then(|c| c.as_str())
            .map(|s| s.to_string()),
    })
}

fn string_list(v: Option<&Json>) -> Option<Vec<String>> {
    v?.as_arr().map(|a| {
        a.iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect()
    })
}

pub fn capabilities_hash(path: &Path) -> std::io::Result<String> {
    let bytes = fs::read(path)?;
    Ok(sha256_hex(&bytes))
}

// ---------- token census ----------

/// The toolset tokeniser: identifiers, numbers, or single
/// non-whitespace punctuation characters.
pub fn token_count(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut n = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_alphabetic() || c == '_' {
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            n += 1;
        } else if c.is_ascii_digit() {
            i += 1;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < chars.len() && chars[i] == '.' && chars[i + 1].is_ascii_digit() {
                i += 1;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            n += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else {
            i += 1;
            n += 1;
        }
    }
    n
}

/// Source+config token census: check files and whitelisted files are
/// excluded; returns (total, per_capability, per_file).
pub type TokenCensus = (u64, BTreeMap<String, u64>, BTreeMap<String, u64>);

pub fn count_tokens(
    root: &Path,
    caps: &Capabilities,
    checks_dir: &str,
) -> std::io::Result<TokenCensus> {
    let whitelist: std::collections::HashSet<&str> =
        caps.whitelist.iter().map(|s| s.as_str()).collect();
    let mut cap_paths: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for cap in &caps.capabilities {
        for rel in &cap.paths {
            cap_paths.entry(rel.as_str()).or_default().push(&cap.name);
        }
    }
    let mut per_capability: BTreeMap<String, u64> = caps
        .capabilities
        .iter()
        .map(|c| (c.name.clone(), 0))
        .collect();
    let mut per_file = BTreeMap::new();
    let mut total: u64 = 0;
    for rel in tree_files(root)? {
        if whitelist.contains(rel.as_str()) {
            continue;
        }
        if rel.split('/').next() == Some(checks_dir) {
            continue;
        }
        let ext = Path::new(&rel)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        if !SOURCE_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let mut bytes = Vec::new();
        fs::File::open(root.join(&rel))?.read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let n = token_count(&text) as u64;
        per_file.insert(rel.clone(), n);
        total += n;
        if let Some(names) = cap_paths.get(rel.as_str()) {
            for name in names {
                *per_capability.get_mut(*name).expect("capability present") += n;
            }
        }
    }
    Ok((total, per_capability, per_file))
}

// ---------- check-suite runner ----------

#[derive(Debug, Clone)]
pub struct SuiteMeta {
    pub ran_count: Option<usize>,
    pub parsed_count: usize,
    pub parse_complete: bool,
    pub output: String,
}

fn status_of(word: &str) -> &'static str {
    match word {
        "ok" => "ok",
        "FAIL" => "fail",
        "ERROR" => "error",
        _ => "skipped",
    }
}

fn join_test_id(paren: &str, name: &str) -> String {
    if paren.ends_with(&format!(".{name}")) {
        paren.to_string()
    } else {
        format!("{paren}.{name}")
    }
}

/// Parse one `name (paren) ... status` line; returns (id, status).
fn parse_test_line(line: &str) -> Option<(String, &'static str)> {
    // Shape: ^(\S+) \(([^)]+)\) \.\.\. (ok|FAIL|ERROR|skipped...)
    let open = line.find(" (")?;
    let name = &line[..open];
    if name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }
    let rest = &line[open + 2..];
    let close = rest.find(')')?;
    let paren = &rest[..close];
    let tail = &rest[close + 1..];
    let tail = tail.strip_prefix(" ... ")?;
    let word = tail.split_whitespace().next()?;
    if matches!(word, "ok" | "FAIL" | "ERROR") || word == "skipped" {
        Some((join_test_id(paren, name), status_of(word)))
    } else {
        None
    }
}

fn parse_head_line(line: &str) -> Option<String> {
    // Shape: ^(\S+) \(([^)]+)\)$
    let open = line.find(" (")?;
    let name = &line[..open];
    if name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }
    let rest = &line[open + 2..];
    if !rest.ends_with(')') || rest[..rest.len() - 1].contains(')') {
        return None;
    }
    let paren = &rest[..rest.len() - 1];
    Some(join_test_id(paren, name))
}

fn parse_tail(line: &str) -> Option<&'static str> {
    // Search for "... (ok|FAIL|ERROR|skipped...)$"
    let idx = line.rfind("... ")?;
    let tail = &line[idx + 4..];
    let word = tail.split_whitespace().next()?;
    if matches!(word, "ok" | "FAIL" | "ERROR") || word == "skipped" {
        Some(status_of(word))
    } else {
        None
    }
}

pub fn parse_unittest_output(text: &str) -> BTreeMap<String, String> {
    let mut results = BTreeMap::new();
    let mut pending: Option<String> = None;
    for line in text.lines() {
        if let Some((id, status)) = parse_test_line(line) {
            results.insert(id, status.to_string());
            pending = None;
            continue;
        }
        if let Some(id) = parse_head_line(line) {
            pending = Some(id);
            continue;
        }
        if let Some(id) = pending.take() {
            if let Some(status) = parse_tail(line) {
                results.insert(id, status.to_string());
            } else {
                pending = Some(id);
            }
        }
    }
    results
}

fn find_ran_count(text: &str) -> Option<usize> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Ran ") {
            let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !num.is_empty()
                && (rest[num.len()..].starts_with(" test in ")
                    || rest[num.len()..].starts_with(" tests in "))
            {
                return num.parse().ok();
            }
        }
    }
    None
}

/// The suite child's environment is this allowlist, never the
/// caller's full environment: a check suite is code the pipeline
/// executes, and it inherits nothing it does not need — no
/// `PYTHONPATH`, no `LD_PRELOAD`, no credential the operator's
/// shell happened to carry. `PATH` is kept so the interpreter
/// and its helpers resolve; `HOME` / `TMPDIR` and the locale
/// names are a suite's ordinary working context. (Defence in
/// depth behind bespoke's trim gate, 2026-12-09; sandboxing
/// the child is a named remainder, not claimed here.)
const SUITE_ENV_ALLOWLIST: [&str; 6] = ["PATH", "HOME", "TMPDIR", "LANG", "LC_ALL", "LC_CTYPE"];

/// Run the check suite in `root`; returns (results, meta). A parsed
/// count that disagrees with the runner's own "Ran N" count means the
/// harness output could not be fully read — callers must treat that
/// as a harness failure, never as a pass.
pub fn run_suite(
    root: &Path,
    checks_dir: &str,
    runner_cmd: Option<Vec<String>>,
    python: &str,
    timeout_secs: u64,
) -> Result<(BTreeMap<String, String>, SuiteMeta), String> {
    let cmd = runner_cmd.unwrap_or_else(|| {
        vec![
            python.to_string(),
            "-m".into(),
            "unittest".into(),
            "discover".into(),
            "-s".into(),
            checks_dir.to_string(),
            "-t".into(),
            ".".into(),
            "-v".into(),
        ]
    });
    assert!(!cmd.is_empty(), "runner command must not be empty");
    let mut command = Command::new(&cmd[0]);
    command.args(&cmd[1..]).current_dir(root).env_clear();
    for name in SUITE_ENV_ALLOWLIST {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut child = command
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawning runner {}: {e}", cmd[0]))?;
    let mut out_pipe = child.stdout.take().expect("piped stdout");
    let mut err_pipe = child.stderr.take().expect("piped stderr");
    let out_thread = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out_pipe.read_to_end(&mut s);
        s
    });
    let err_thread = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = err_pipe.read_to_end(&mut s);
        s
    });
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let _returncode = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status.code().unwrap_or(-1)),
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("waiting on runner: {e}")),
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    // The practised toolset parses stderr + "\n" + stdout.
    let mut text = String::from_utf8_lossy(&stderr).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&stdout));
    let results = parse_unittest_output(&text);
    let ran_count = find_ran_count(&text);
    let parsed_count = results.len();
    let meta = SuiteMeta {
        ran_count,
        parsed_count,
        parse_complete: ran_count.is_some() && ran_count == Some(parsed_count),
        output: text,
    };
    Ok((results, meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_matches_reference_shapes() {
        // Identifiers, numbers (incl. decimal), punctuation singles.
        assert_eq!(token_count("foo bar_baz 42 3.14 x+y"), 7);
        assert_eq!(token_count(""), 0);
        assert_eq!(token_count("  \n\t "), 0);
        assert_eq!(token_count("a1 _b 1. .5"), 6);
    }

    #[test]
    fn parser_single_line_and_wrapped() {
        let text = "\
test_a (checks.test_m.CoreTests.test_a) ... ok
test_b (checks.test_m.CoreTests.test_b) ... FAIL
test_c (checks.test_m.CoreTests.test_c)
... ok
Ran 3 tests in 0.01s
";
        let r = parse_unittest_output(text);
        assert_eq!(r.len(), 3);
        assert_eq!(r["checks.test_m.CoreTests.test_a"], "ok");
        assert_eq!(r["checks.test_m.CoreTests.test_b"], "fail");
        assert_eq!(r["checks.test_m.CoreTests.test_c"], "ok");
        assert_eq!(find_ran_count(text), Some(3));
    }

    #[test]
    fn parser_old_style_ids() {
        let text = "test_x (test_m.CoreTests) ... ok\nRan 1 test in 0.1s\n";
        let r = parse_unittest_output(text);
        assert_eq!(r["test_m.CoreTests.test_x"], "ok");
    }
}
