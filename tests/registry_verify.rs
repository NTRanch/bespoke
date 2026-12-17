//! Registry file-set battery (gap G-V1). The fixture is a small
//! cut of the NTRanch registry published by that repo's own
//! `scripts/generate.py`, so the known-good side checks bespoke's
//! encoding against an independent writer. The adversarial side
//! plants one corruption at a time and names the code each must
//! raise: a corruption that passes is a failure of the test.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const SKILLS: &str = "ntranch-skill-index/1";
const TOOLING: &str = "ntranch-tooling-index/1";
const SKILL_SNAPSHOT: &str = "registry/skills-snapshot.json";
const TOOLING_SNAPSHOT: &str = "registry/tooling-snapshot.json";
const SKILL_DIR: &str = "public/registry/skills/v1";
const TOOLING_DIR: &str = "public/registry/tooling/v1";
const SKILL_FEED: &str = "public/registry/changes.atom";
const TOOLING_FEED: &str = "public/registry/tooling/changes.atom";

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("copy dir");
    for item in fs::read_dir(from).expect("fixture dir") {
        let item = item.expect("fixture item");
        let target = to.join(item.file_name());
        if item.file_type().expect("file type").is_dir() {
            copy_tree(&item.path(), &target);
        } else {
            fs::copy(item.path(), &target).expect("copy file");
        }
    }
}

fn registry(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("bespoke-regverify-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/registry-set");
    copy_tree(&fixture, &root);
    root
}

/// Run the real binary; returns its exit code and verdict.
fn run(root: &Path, extra: &[&str]) -> (i32, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_bespoke"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("no-config"))
        .arg("registry-verify")
        .arg(root)
        .args(extra)
        .output()
        .expect("bespoke runs");
    let verdict = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code().expect("exit code"), verdict)
}

fn codes(verdict: &Value) -> BTreeSet<String> {
    verdict["layers"]
        .as_array()
        .expect("layers")
        .iter()
        .flat_map(|layer| layer["findings"].as_array().expect("findings"))
        .map(|finding| finding["code"].as_str().expect("code").to_string())
        .collect()
}

/// The set must be refused with exactly these codes.
fn refused(root: &Path, extra: &[&str], expected: &[&str]) {
    let (rc, verdict) = run(root, extra);
    assert_eq!(rc, 1, "a corrupt set must exit 1: {verdict}");
    assert_eq!(verdict["verdict"], "fail");
    let expected: BTreeSet<String> = expected.iter().map(|c| c.to_string()).collect();
    assert_eq!(codes(&verdict), expected, "{verdict}");
}

fn edit(path: PathBuf, from: &str, to: &str) {
    let text = fs::read_to_string(&path).expect("read");
    assert!(text.contains(from), "{} lacks {from:?}", path.display());
    fs::write(&path, text.replacen(from, to, 1)).expect("write");
}

/// Drop the first Atom entry of a feed.
fn drop_first_entry(path: PathBuf) {
    let text = fs::read_to_string(&path).expect("read feed");
    let start = text.find("  <entry>").expect("entry");
    let close = "</entry>\n";
    let end = start + text[start..].find(close).expect("entry end") + close.len();
    fs::write(&path, format!("{}{}", &text[..start], &text[end..])).expect("write feed");
}

// --- validation half -------------------------------------------

#[test]
fn known_good_set_passes_both_layers() {
    let (rc, verdict) = run(&registry("good"), &[]);
    assert_eq!(rc, 0, "{verdict}");
    assert_eq!(verdict["verdict"], "pass");
    let layers = verdict["layers"].as_array().expect("layers");
    assert_eq!(layers.len(), 2);
    for layer in layers {
        for part in ["snapshot", "files", "index"] {
            assert_eq!(layer["counts"][part], 3, "{layer}");
        }
    }
}

#[test]
fn format_flag_selects_one_layer() {
    let root = registry("format");
    // Break tooling only: the skills layer must not notice.
    fs::remove_file(root.join(TOOLING_FEED)).expect("remove");
    let (rc, verdict) = run(&root, &["--format", SKILLS]);
    assert_eq!(rc, 0, "{verdict}");
    assert_eq!(verdict["layers"].as_array().expect("layers").len(), 1);
    assert_eq!(verdict["layers"][0]["format"], SKILLS);
    refused(&root, &["--format", TOOLING], &["BSP-REG-FEED-INVALID"]);
}

#[test]
fn unread_skill_files_are_named_not_implied() {
    let (_, verdict) = run(&registry("identity"), &["--format", SKILLS]);
    let said = verdict["layers"][0]["content_identity"]
        .as_str()
        .expect("content_identity");
    assert!(said.contains("not read"), "{said}");
}

/// Rewrite one skill's recorded identity to match `body`, in the
/// snapshot and its published file alike.
fn record_skill(root: &Path, name: &str, body: &str) {
    use sha2::{Digest, Sha256};
    let sha: String = Sha256::digest(body.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let file = root.join(SKILL_DIR).join(format!("{name}.json"));
    let entry: Value = serde_json::from_slice(&fs::read(&file).expect("read")).expect("json");
    let (old_sha, old_bytes) = (
        entry["content_sha256"].as_str().expect("sha").to_string(),
        format!("\"content_bytes\": {}", entry["content_bytes"]),
    );
    let new_bytes = format!("\"content_bytes\": {}", body.len());
    for path in [file, root.join(SKILL_SNAPSHOT)] {
        let text = fs::read_to_string(&path).expect("read");
        let at = text.find(&old_sha[..12]).expect("version");
        let (head, tail) = text.split_at(at);
        let tail = tail
            .replacen(&old_sha[..12], &sha[..12], 1)
            .replacen(&old_sha, &sha, 1)
            .replacen(&old_bytes, &new_bytes, 1);
        fs::write(&path, format!("{head}{tail}")).expect("write");
    }
    let dir = root.join("skill-files").join(name);
    fs::create_dir_all(&dir).expect("dir");
    fs::write(dir.join("SKILL.md"), body).expect("SKILL.md");
}

fn with_skill_files(tag: &str) -> PathBuf {
    let root = registry(tag);
    for name in [
        "local-demucs-oracle",
        "local-gametoml-cure",
        "local-torogao-cli",
    ] {
        record_skill(&root, name, &format!("body of {name}\n"));
    }
    root
}

#[test]
fn skill_files_recompute_to_the_recorded_sha256() {
    let root = with_skill_files("recompute");
    let files = root.join("skill-files").display().to_string();
    let (rc, verdict) = run(&root, &["--format", SKILLS, "--skill-files", &files]);
    assert_eq!(rc, 0, "{verdict}");
    assert_eq!(
        verdict["layers"][0]["content_identity"],
        "SKILL.md sha256 recomputed"
    );
}

#[test]
fn verification_changes_nothing_on_disk() {
    let root = registry("readonly");
    let listing = |root: &Path| {
        let out = Command::new("find")
            .arg(root)
            .args(["-printf", "%p %s %T@\n"])
            .output()
            .expect("find");
        let mut lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect();
        lines.sort();
        lines
    };
    let before = listing(&root);
    assert_eq!(run(&root, &[]).0, 0);
    assert_eq!(before, listing(&root));
}

#[test]
fn bad_arguments_are_usage_errors_not_verdicts() {
    let root = registry("usage");
    for extra in [
        &["--format", "qompass-skill-index/1"][..],
        &["--format"][..],
        &["--nope", "x"][..],
        &["--format", TOOLING, "--skill-files", "/tmp"][..],
    ] {
        let (rc, verdict) = run(&root, extra);
        assert_eq!((rc, verdict), (2, Value::Null), "{extra:?}");
    }
}

// --- adversarial half ------------------------------------------

#[test]
fn a_flipped_byte_in_a_member_file_is_refused() {
    for (tag, dir, name) in [
        ("flip-skill", SKILL_DIR, "local-torogao-cli.json"),
        ("flip-tool", TOOLING_DIR, "bespoke.json"),
    ] {
        let root = registry(tag);
        let path = root.join(dir).join(name);
        let mut bytes = fs::read(&path).expect("read");
        // The last newline: the JSON still parses to the same
        // value, so only a byte comparison can see this.
        *bytes.last_mut().expect("byte") = b' ';
        fs::write(&path, bytes).expect("write");
        refused(&root, &[], &["BSP-REG-ENTRY-DRIFT"]);
    }
}

#[test]
fn reordered_keys_in_a_member_file_are_refused() {
    let root = registry("reorder");
    let path = root.join(TOOLING_DIR).join("ache.json");
    let value: Value = serde_json::from_slice(&fs::read(&path).expect("read")).expect("json");
    fs::write(&path, serde_json::to_vec_pretty(&value).expect("json")).expect("write");
    refused(&root, &[], &["BSP-REG-ENTRY-DRIFT"]);
}

#[test]
fn a_deleted_or_extra_member_file_is_refused() {
    let drift = ["BSP-REG-ENTRY-DRIFT", "BSP-REG-COUNT-MISMATCH"];
    let root = registry("deleted");
    fs::remove_file(root.join(SKILL_DIR).join("local-demucs-oracle.json")).expect("remove");
    refused(&root, &[], &drift);
    let root = registry("extra");
    fs::write(root.join(TOOLING_DIR).join("stowaway.json"), "{}").expect("write");
    refused(&root, &[], &drift);
    // Swapped, so the counts still agree.
    let root = registry("swapped");
    let dir = root.join(TOOLING_DIR);
    fs::rename(dir.join("ache.json"), dir.join("stowaway.json")).expect("rename");
    refused(&root, &[], &["BSP-REG-ENTRY-DRIFT"]);
}

#[test]
fn an_sfw_label_is_refused_even_when_every_part_agrees() {
    let root = registry("sfw");
    for file in [
        format!("{SKILL_DIR}/local-gametoml-cure.json"),
        format!("{SKILL_DIR}/index.json"),
        SKILL_SNAPSHOT.to_string(),
    ] {
        let path = root.join(file);
        let text = fs::read_to_string(&path).expect("read");
        let at = text
            .find("\"name\": \"local-gametoml-cure\"")
            .expect("member");
        let (head, tail) = text.split_at(at);
        let tail = tail.replacen(
            "\"content_label\": \"nsfw\"",
            "\"content_label\": \"sfw\"",
            1,
        );
        fs::write(&path, format!("{head}{tail}")).expect("write");
    }
    refused(&root, &[], &["BSP-REG-LANE"]);
}

#[test]
fn a_feed_with_one_id_fewer_is_refused() {
    let root = registry("feed-tool");
    drop_first_entry(root.join(TOOLING_FEED));
    refused(&root, &[], &["BSP-REG-FEED-INVALID"]);
    let root = registry("feed-seed");
    edit(root.join(SKILL_FEED), ":skills:seeded<", ":skills:gone<");
    refused(&root, &[], &["BSP-REG-FEED-INVALID"]);
    let root = registry("feed-count");
    edit(root.join(SKILL_FEED), "<summary>3 nsfw", "<summary>4 nsfw");
    refused(&root, &[], &["BSP-REG-FEED-INVALID"]);
}

#[test]
fn a_malformed_or_foreign_feed_is_refused() {
    let root = registry("feed-broken");
    edit(root.join(TOOLING_FEED), "</feed>", "");
    refused(&root, &[], &["BSP-REG-FEED-INVALID"]);
    let root = registry("feed-foreign");
    edit(
        root.join(TOOLING_FEED),
        "http://www.w3.org/2005/Atom",
        "urn:other",
    );
    refused(&root, &[], &["BSP-REG-FEED-INVALID"]);
}

#[test]
fn index_drift_is_refused() {
    let root = registry("index-field");
    edit(
        root.join(TOOLING_DIR).join("index.json"),
        "\"kind\": \"gateway\"",
        "\"kind\": \"mcp-server\"",
    );
    refused(&root, &[], &["BSP-REG-INDEX-DRIFT"]);
    let root = registry("index-link");
    edit(
        root.join(TOOLING_DIR).join("index.json"),
        "\"href\": \"ache.json\"",
        "\"href\": \"bespoke.json\"",
    );
    refused(&root, &[], &["BSP-REG-INDEX-DRIFT"]);
    let root = registry("index-stale");
    edit(
        root.join(TOOLING_DIR).join("index.json"),
        "\"generated_at\": \"2026",
        "\"generated_at\": \"2025",
    );
    refused(&root, &[], &["BSP-REG-INDEX-DRIFT"]);
}

#[test]
fn a_missing_or_ambiguous_snapshot_is_refused() {
    let root = registry("snap-missing");
    fs::remove_file(root.join(SKILL_SNAPSHOT)).expect("remove");
    refused(&root, &[], &["BSP-REG-SNAPSHOT-MISSING"]);
    let root = registry("snap-repeat");
    edit(
        root.join(TOOLING_SNAPSHOT),
        "\"slug\": \"ache\",",
        "\"slug\": \"ache\", \"slug\": \"bespoke\",",
    );
    refused(&root, &[], &["BSP-REG-SNAPSHOT-MISSING"]);
}

#[test]
fn a_member_key_cannot_leave_the_set() {
    let root = registry("traversal");
    edit(
        root.join(TOOLING_SNAPSHOT),
        "\"slug\": \"ache\"",
        "\"slug\": \"../../../escape\"",
    );
    let (rc, verdict) = run(&root, &["--format", TOOLING]);
    assert_eq!(rc, 1);
    assert!(codes(&verdict).contains("BSP-REG-ENTRY-DRIFT"), "{verdict}");
    // A link in place of a member file is not a published file.
    let root = registry("symlink");
    let path = root.join(TOOLING_DIR).join("ache.json");
    let aside = root.join("aside.json");
    fs::rename(&path, &aside).expect("move");
    std::os::unix::fs::symlink(&aside, &path).expect("link");
    refused(&root, &[], &["BSP-REG-ENTRY-DRIFT"]);
}

#[test]
fn a_changed_skill_file_is_refused() {
    let root = with_skill_files("changed");
    let files = root.join("skill-files").display().to_string();
    fs::write(
        root.join("skill-files/local-torogao-cli/SKILL.md"),
        "body of local-torogao-clj\n",
    )
    .expect("write");
    let args = ["--format", SKILLS, "--skill-files", &files];
    refused(&root, &args, &["BSP-REG-ENTRY-DRIFT"]);
}
