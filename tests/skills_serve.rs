//! End-to-end tests for the Skills extension surface
//! (SEP-2640): a scripted stdio client speaks the modern era
//! to a real `bespoke serve` process over a fixture corpus —
//! discover advertises the extension, skills/list paginates,
//! skills/get round-trips the listing's entry, resources/read
//! returns bytes that verify against the manifest digests, and
//! unknown or withheld skills refuse with -32602.
//!
//! The fixture corpus lives under a fixture HOME (the census's
//! default skills root resolves under HOME), so the real tree
//! is never touched.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Client {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    next_id: i64,
}

impl Client {
    fn spawn(home: &Path) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_bespoke"))
            .env("HOME", home)
            // HOME alone is not enough: an exported XDG_CONFIG_HOME
            // would still lead to the operator's live config.
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn bespoke serve");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        Client {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 0,
        }
    }

    fn call(&mut self, method: &str, params: &Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let mut params = params.clone();
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "skills-serve-test", "version": "0"},
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.stdin, "{frame}").expect("write frame");
        self.stdin.flush().expect("flush");
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            assert!(Instant::now() < deadline, "timeout waiting for {method}");
            let mut line = String::new();
            let n = self.reader.read_line(&mut line).expect("read frame");
            assert!(n > 0, "server closed stdout waiting for {method}");
            let value: Value = serde_json::from_str(line.trim()).expect("response is JSON");
            if value.get("id").and_then(Value::as_i64) == Some(id) {
                return value;
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const BLOB: [u8; 6] = [0x89, 0x50, 0x4e, 0x47, 0x00, 0xff];

fn write_skill(root: &Path, dir: &str, frontmatter: &str, body: &str) -> PathBuf {
    let skill_dir = root.join(dir);
    std::fs::create_dir_all(&skill_dir).expect("skill dir");
    std::fs::write(
        skill_dir.join("SKILL.md"),
        format!("---\n{frontmatter}\n---\n{body}"),
    )
    .expect("SKILL.md");
    skill_dir
}

/// A fixture HOME whose workspace/custom-skills carries:
/// alpha (multi-file, one binary), beta (folded + nested
/// frontmatter), broken (name/dir mismatch — withheld), and
/// 60 tiny skills, for 62 served entries.
fn fixture_home(tag: &str) -> PathBuf {
    let home =
        std::env::temp_dir().join(format!("bespoke-skills-serve-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let root = home.join("workspace").join("custom-skills");
    std::fs::create_dir_all(&root).expect("corpus root");

    let alpha = write_skill(
        &root,
        "skill-alpha",
        "name: skill-alpha\ndescription: Alpha skill for tests",
        "# Alpha\n",
    );
    std::fs::create_dir_all(alpha.join("references")).expect("refs dir");
    std::fs::write(alpha.join("references").join("guide.md"), "# Guide\n").expect("guide");
    std::fs::create_dir_all(alpha.join("scripts")).expect("scripts dir");
    std::fs::write(alpha.join("scripts").join("run.sh"), "echo hi\n").expect("script");
    std::fs::write(alpha.join("blob.bin"), BLOB).expect("blob");

    write_skill(
        &root,
        "skill-beta",
        "name: skill-beta\ndescription: >-\n  Beta skill\n  folded here.\nmetadata:\n  tier: 2",
        "# Beta\n",
    );
    write_skill(
        &root,
        "skill-broken",
        "name: some-other-name\ndescription: Name does not match the directory",
        "# Broken\n",
    );
    for i in 0..60 {
        let name = format!("tiny-{i:02}");
        write_skill(
            &root,
            &name,
            &format!("name: {name}\ndescription: Tiny skill {i}"),
            "# Tiny\n",
        );
    }
    home
}

fn base64_decode(text: &str) -> Vec<u8> {
    fn val(c: u8) -> u32 {
        match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 0,
        }
    }
    let bytes: Vec<u8> = text.bytes().filter(|b| *b != b'=').collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut n: u32 = 0;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c) << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    out
}

#[test]
fn skills_extension_end_to_end() {
    let home = fixture_home("e2e");
    let mut client = Client::spawn(&home);

    // Discover advertises the extension (empty settings) and
    // the resources capability it depends on.
    let discover = client.call("server/discover", &json!({}));
    let caps = &discover["result"]["capabilities"];
    assert_eq!(
        caps["extensions"]["io.modelcontextprotocol/skills"],
        json!({}),
        "skills extension advertised with empty settings: {discover}"
    );
    assert!(
        caps.get("resources").is_some(),
        "resources capability advertised: {discover}"
    );
    assert!(caps.get("tools").is_some(), "tools still advertised");

    // skills/list paginates: 62 served entries at 50 per page.
    let page1 = client.call("skills/list", &json!({}));
    let result = &page1["result"];
    assert_eq!(result["resultType"], "complete");
    assert_eq!(result["ttlMs"], 300_000);
    assert_eq!(result["cacheScope"], "public");
    let first = result["skills"].as_array().expect("skills array");
    assert_eq!(first.len(), 50, "first page is a full page");
    let cursor = result["nextCursor"].as_str().expect("nextCursor");
    let page2 = client.call("skills/list", &json!({"cursor": cursor}));
    let second = page2["result"]["skills"].as_array().expect("page 2");
    assert_eq!(second.len(), 12, "second page carries the rest");
    assert!(page2["result"].get("nextCursor").is_none());
    let mut entries: Vec<Value> = first.clone();
    entries.extend(second.iter().cloned());
    assert_eq!(entries.len(), 62);
    // The malformed skill is withheld.
    assert!(
        entries
            .iter()
            .all(|e| e["uri"] != "skill://skill-broken/SKILL.md"),
        "malformed skill withheld"
    );

    // Alpha's entry: frontmatter verbatim, manifest complete.
    let alpha = entries
        .iter()
        .find(|e| e["uri"] == "skill://skill-alpha/SKILL.md")
        .expect("alpha entry")
        .clone();
    assert_eq!(alpha["frontmatter"]["name"], "skill-alpha");
    assert_eq!(alpha["frontmatter"]["description"], "Alpha skill for tests");
    let manifest = alpha["resources"].as_array().expect("manifest");
    assert_eq!(manifest.len(), 4, "every alpha file is manifested");
    for file in manifest {
        assert!(
            file["digest"].as_str().unwrap().starts_with("sha256:"),
            "digest shape: {file}"
        );
        assert_eq!(file["digest"].as_str().unwrap().len(), 71);
    }

    // Beta's folded description and nested metadata survive.
    let beta = entries
        .iter()
        .find(|e| e["uri"] == "skill://skill-beta/SKILL.md")
        .expect("beta entry");
    assert_eq!(
        beta["frontmatter"]["description"],
        "Beta skill folded here."
    );
    assert_eq!(beta["frontmatter"]["metadata"]["tier"], 2);

    // skills/get round-trips the listing's entry exactly.
    let got = client.call(
        "skills/get",
        &json!({"uri": "skill://skill-alpha/SKILL.md"}),
    );
    assert_eq!(got["result"]["resultType"], "complete");
    assert_eq!(got["result"]["skill"], alpha);

    // resources/read byte equality against the manifest, for
    // every file of alpha (text and blob alike).
    for file in manifest {
        let uri = file["uri"].as_str().unwrap();
        let read = client.call("resources/read", &json!({"uri": uri}));
        let contents = read["result"]["contents"]
            .as_array()
            .unwrap_or_else(|| panic!("contents for {uri}: {read}"));
        assert_eq!(contents.len(), 1);
        let bytes = if let Some(text) = contents[0].get("text").and_then(Value::as_str) {
            text.as_bytes().to_vec()
        } else {
            base64_decode(contents[0]["blob"].as_str().expect("blob"))
        };
        assert_eq!(
            format!("sha256:{}", bespoke::skillserve::sha256_hex(&bytes)),
            file["digest"],
            "read bytes verify against the manifest for {uri}"
        );
        assert_eq!(bytes.len() as u64, file["size"], "size for {uri}");
    }
    // The blob specifically arrives as a blob.
    let blob = client.call(
        "resources/read",
        &json!({"uri": "skill://skill-alpha/blob.bin"}),
    );
    let blob_contents = &blob["result"]["contents"][0];
    assert!(blob_contents.get("text").is_none(), "binary is not text");
    assert_eq!(
        base64_decode(blob_contents["blob"].as_str().unwrap()),
        BLOB.to_vec()
    );

    // resources/list carries alpha's SKILL.md as a named,
    // markdown resource (SEP-2640 resource metadata).
    let mut found = false;
    let mut cursor: Option<String> = None;
    loop {
        let params = match &cursor {
            Some(c) => json!({"cursor": c}),
            None => json!({}),
        };
        let listed = client.call("resources/list", &params);
        for resource in listed["result"]["resources"].as_array().expect("resources") {
            if resource["uri"] == "skill://skill-alpha/SKILL.md" {
                found = true;
                assert_eq!(resource["name"], "skill-alpha");
                assert_eq!(resource["mimeType"], "text/markdown");
                assert_eq!(resource["description"], "Alpha skill for tests");
            }
        }
        match listed["result"]["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    assert!(found, "alpha SKILL.md appears in resources/list");

    // Refusals: unknown skill, withheld skill, unknown file,
    // non-skill URI — all -32602.
    for (method, params) in [
        ("skills/get", json!({"uri": "skill://no-such/SKILL.md"})),
        (
            "skills/get",
            json!({"uri": "skill://skill-broken/SKILL.md"}),
        ),
        ("skills/get", json!({"uri": "skill://skill-alpha/guide.md"})),
        (
            "resources/read",
            json!({"uri": "skill://skill-alpha/nope.md"}),
        ),
        (
            "resources/read",
            json!({"uri": "skill://skill-broken/SKILL.md"}),
        ),
        ("resources/read", json!({"uri": "file:///etc/passwd"})),
    ] {
        let refused = client.call(method, &params);
        assert_eq!(
            refused["error"]["code"], -32602,
            "{method} {params} refuses with -32602: {refused}"
        );
    }

    let _ = std::fs::remove_dir_all(&home);
}
