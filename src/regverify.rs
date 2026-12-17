//! Registry file-set validation (gap G-V1): `registry-verify`.
//!
//! A published registry layer is four things that must agree:
//! the snapshot of record, one file per member, the index, and
//! the Atom feed. This module checks that they do, for the two
//! NTRanch layers (`ntranch-skill-index/1` and
//! `ntranch-tooling-index/1`). It reads and never writes.
//!
//! Every disagreement becomes one finding with a `BSP-REG-*`
//! code; a set with any finding is verdict `fail`. A check that
//! was not run is named in the verdict, never implied.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::ops::Failure;

pub const FORMAT_SKILLS: &str = "ntranch-skill-index/1";
pub const FORMAT_TOOLING: &str = "ntranch-tooling-index/1";

const SNAPSHOT_MISSING: &str = "BSP-REG-SNAPSHOT-MISSING";
const ENTRY_DRIFT: &str = "BSP-REG-ENTRY-DRIFT";
const INDEX_DRIFT: &str = "BSP-REG-INDEX-DRIFT";
const FEED_INVALID: &str = "BSP-REG-FEED-INVALID";
const COUNT_MISMATCH: &str = "BSP-REG-COUNT-MISMATCH";
const LANE: &str = "BSP-REG-LANE";

/// Labels that may appear in an NSFW registry set.
const LANE_LABELS: [&str; 2] = ["nsfw", "nsfw-pure"];

/// The largest file this validator will read.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// JSON with object key order kept. The published encoding keeps
/// the snapshot's key order, which `serde_json::Value` sorts
/// away, so byte equality needs this. A repeated key is refused:
/// two readers could disagree about which value it has.
#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(serde_json::Number),
    Text(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Json::Text(s)) => Some(s),
            _ => None,
        }
    }

    fn array(&self, key: &str) -> Option<&[Json]> {
        match self.get(key) {
            Some(Json::Array(items)) => Some(items),
            _ => None,
        }
    }

    /// The registry's one encoding: indent 1, no ASCII escaping,
    /// trailing newline (`scripts/generate.py`, `dump`).
    fn published_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
        let mut ser = serde_json::Serializer::with_formatter(&mut out, formatter);
        self.serialize(&mut ser)
            .expect("a parsed JSON tree serialises to memory");
        out.push(b'\n');
        out
    }
}

impl Serialize for Json {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Json::Null => serializer.serialize_unit(),
            Json::Bool(b) => serializer.serialize_bool(*b),
            Json::Number(n) => n.serialize(serializer),
            Json::Text(s) => serializer.serialize_str(s),
            Json::Array(items) => items.serialize(serializer),
            Json::Object(pairs) => {
                let mut map = serializer.serialize_map(Some(pairs.len()))?;
                for (key, value) in pairs {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Json, D::Error> {
        struct JsonVisitor;
        impl<'de> Visitor<'de> for JsonVisitor {
            type Value = Json;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Json, E> {
                Ok(Json::Null)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Json, E> {
                Ok(Json::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Json, E> {
                Ok(Json::Number(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Json, E> {
                Ok(Json::Number(v.into()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Json, E> {
                serde_json::Number::from_f64(v)
                    .map(Json::Number)
                    .ok_or_else(|| E::custom("number is not finite"))
            }
            fn visit_str<E>(self, v: &str) -> Result<Json, E> {
                Ok(Json::Text(v.to_string()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Json::Array(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
                let mut pairs = Vec::new();
                let mut seen = BTreeSet::new();
                while let Some((key, value)) = map.next_entry::<String, Json>()? {
                    if !seen.insert(key.clone()) {
                        return Err(de::Error::custom(format!("repeated key '{key}'")));
                    }
                    pairs.push((key, value));
                }
                Ok(Json::Object(pairs))
            }
        }
        deserializer.deserialize_any(JsonVisitor)
    }
}

/// Where one layer's four parts live, relative to the root, and
/// which fields its index repeats.
struct Layer {
    format: &'static str,
    snapshot: &'static str,
    members_dir: &'static str,
    feed: &'static str,
    /// The entry field that names the member's file.
    key: &'static str,
    /// The index's member array.
    index_array: &'static str,
    /// Entry fields the index repeats verbatim.
    index_fields: &'static [&'static str],
    /// The index field holding the link to the member file, and
    /// the link's prefix.
    link: (&'static str, &'static str),
}

const LAYERS: [Layer; 2] = [
    Layer {
        format: FORMAT_SKILLS,
        snapshot: "registry/skills-snapshot.json",
        members_dir: "public/registry/skills/v1",
        feed: "public/registry/changes.atom",
        key: "dir_name",
        index_array: "skills",
        index_fields: &["name", "dir_name", "content_label", "description"],
        link: ("entry", "/registry/skills/v1/"),
    },
    Layer {
        format: FORMAT_TOOLING,
        snapshot: "registry/tooling-snapshot.json",
        members_dir: "public/registry/tooling/v1",
        feed: "public/registry/tooling/changes.atom",
        key: "slug",
        index_array: "members",
        index_fields: &["slug", "kind", "name"],
        link: ("href", ""),
    },
];

pub fn known_format(format: &str) -> bool {
    LAYERS.iter().any(|layer| layer.format == format)
}

#[derive(Default)]
struct Findings(Vec<Value>);

impl Findings {
    fn add(&mut self, code: &str, member: Option<&str>, detail: impl Into<String>) {
        self.0
            .push(json!({"code": code, "member": member, "detail": detail.into()}));
    }
}

/// Validate the registry tree at `root`: the named layer, or
/// both when `format` is `None`. With `skill_files`, each skill's
/// recorded SHA-256 is also recomputed from
/// `<skill_files>/<dir_name>/SKILL.md`.
pub fn registry_verify(
    root: &Path,
    format: Option<&str>,
    skill_files: Option<&Path>,
) -> Result<Value, Failure> {
    if let Some(format) = format
        && !known_format(format)
    {
        return Err(Failure::params(format!(
            "unknown registry format '{format}' (known: {FORMAT_SKILLS}, {FORMAT_TOOLING})"
        )));
    }
    if skill_files.is_some() && format == Some(FORMAT_TOOLING) {
        return Err(Failure::params(format!(
            "skill files can only be checked with {FORMAT_SKILLS}"
        )));
    }
    let layers: Vec<Value> = LAYERS
        .iter()
        .filter(|layer| format.is_none_or(|wanted| wanted == layer.format))
        .map(|layer| verify_layer(root, layer, skill_files))
        .collect();
    let passed = layers.iter().all(|layer| layer["verdict"] == "pass");
    Ok(json!({
        "root": root.display().to_string(),
        "layers": layers,
        "verdict": if passed { "pass" } else { "fail" },
    }))
}

fn verify_layer(root: &Path, layer: &Layer, skill_files: Option<&Path>) -> Value {
    let mut findings = Findings::default();
    let mut counts = json!({"snapshot": null, "files": null, "index": null});
    let mut identity = "not checked";
    match read_snapshot(root, layer) {
        Err(detail) => findings.add(SNAPSHOT_MISSING, None, detail),
        Ok(snapshot) => {
            let raw_entries = snapshot.array("entries").unwrap_or_default();
            let entries = check_members(raw_entries, layer, &mut findings);
            let files = check_files(root, layer, &entries, &mut findings);
            let index = check_index(root, layer, &snapshot, &entries, &mut findings);
            let snapshot_count = raw_entries.len();
            counts = json!({"snapshot": snapshot_count, "files": files, "index": index});
            if files != snapshot_count || index != Some(snapshot_count) {
                findings.add(
                    COUNT_MISMATCH,
                    None,
                    format!(
                        "snapshot has {snapshot_count} members, {files} member files are \
                         published, the index lists {}",
                        index.map_or("an unreadable set".to_string(), |n| n.to_string())
                    ),
                );
            }
            identity = check_identity(layer, &entries, skill_files, &mut findings);
            check_feed(root, layer, &entries, snapshot_count, &mut findings);
        }
    }
    json!({
        "format": layer.format,
        "counts": counts,
        "content_identity": identity,
        "findings": findings.0,
        "verdict": if findings.0.is_empty() { "pass" } else { "fail" },
    })
}

/// Read a regular file, refusing links and oversized files.
fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{}: {} bytes is over the {MAX_FILE_BYTES}-byte limit",
            path.display(),
            meta.len()
        ));
    }
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_json(path: &Path) -> Result<Json, String> {
    let bytes = read_file(path)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_snapshot(root: &Path, layer: &Layer) -> Result<Json, String> {
    let snapshot = read_json(&root.join(layer.snapshot))?;
    let format = snapshot.text("format");
    if format != Some(layer.format) {
        return Err(format!(
            "{}: format is {format:?}, expected '{}'",
            layer.snapshot, layer.format
        ));
    }
    if snapshot.array("entries").is_none() {
        return Err(format!("{}: no entries array", layer.snapshot));
    }
    Ok(snapshot)
}

/// A member key becomes a file name, so it must be one plain
/// path component and must not collide with the index.
fn safe_key(key: &str) -> bool {
    !key.is_empty()
        && key != "index"
        && !key.starts_with('.')
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// Key the snapshot's entries and hold each to the lane law.
fn check_members<'a>(
    raw_entries: &'a [Json],
    layer: &Layer,
    findings: &mut Findings,
) -> BTreeMap<&'a str, &'a Json> {
    let mut entries = BTreeMap::new();
    for (position, entry) in raw_entries.iter().enumerate() {
        let Some(key) = entry.text(layer.key).filter(|key| safe_key(key)) else {
            findings.add(
                ENTRY_DRIFT,
                None,
                format!("snapshot entry {position} has no usable '{}'", layer.key),
            );
            continue;
        };
        if entries.insert(key, entry).is_some() {
            findings.add(
                ENTRY_DRIFT,
                Some(key),
                "the snapshot lists this member twice",
            );
        }
        // Tooling entries carry no label field; a label that is
        // present must still be this lane's. Skills must have one.
        let label = entry.get("content_label");
        let in_lane = match label {
            Some(Json::Text(label)) => LANE_LABELS.contains(&label.as_str()),
            Some(_) => false,
            None => layer.format == FORMAT_TOOLING,
        };
        if !in_lane {
            let shown = entry.text("content_label").unwrap_or("absent or not text");
            findings.add(
                LANE,
                Some(key),
                format!("content label '{shown}' may not appear in an NSFW registry set"),
            );
        }
    }
    entries
}

/// Compare the published member files with the snapshot, both
/// ways. Returns how many member files are published.
fn check_files(
    root: &Path,
    layer: &Layer,
    entries: &BTreeMap<&str, &Json>,
    findings: &mut Findings,
) -> usize {
    let dir = root.join(layer.members_dir);
    let mut published = BTreeSet::new();
    match fs::read_dir(&dir) {
        Err(e) => findings.add(ENTRY_DRIFT, None, format!("{}: {e}", layer.members_dir)),
        Ok(listing) => {
            for item in listing {
                match item {
                    Ok(item) => {
                        published.insert(item.file_name().to_string_lossy().into_owned());
                    }
                    Err(e) => {
                        findings.add(ENTRY_DRIFT, None, format!("{}: {e}", layer.members_dir));
                    }
                }
            }
        }
    }
    published.remove("index.json");
    for (key, entry) in entries {
        let name = format!("{key}.json");
        if !published.contains(&name) {
            findings.add(ENTRY_DRIFT, Some(key), "no published member file");
            continue;
        }
        let expected = if layer.format == FORMAT_TOOLING {
            Json::Object(vec![
                ("format".to_string(), Json::Text(layer.format.to_string())),
                ("entry".to_string(), (*entry).clone()),
            ])
            .published_bytes()
        } else {
            entry.published_bytes()
        };
        match read_file(&dir.join(&name)) {
            Err(detail) => findings.add(ENTRY_DRIFT, Some(key), detail),
            Ok(actual) if actual != expected => findings.add(
                ENTRY_DRIFT,
                Some(key),
                format!(
                    "published file differs from the snapshot entry: sha256 {} published, {} expected",
                    sha256_hex(&actual),
                    sha256_hex(&expected)
                ),
            ),
            Ok(_) => {}
        }
    }
    for name in &published {
        let known = name
            .strip_suffix(".json")
            .is_some_and(|key| entries.contains_key(key));
        if !known {
            findings.add(
                ENTRY_DRIFT,
                None,
                format!("'{name}' is published but the snapshot has no such member"),
            );
        }
    }
    published.len()
}

/// Compare the index with the snapshot. Returns its member
/// count, or `None` when it cannot be read.
fn check_index(
    root: &Path,
    layer: &Layer,
    snapshot: &Json,
    entries: &BTreeMap<&str, &Json>,
    findings: &mut Findings,
) -> Option<usize> {
    let index = match read_json(&root.join(layer.members_dir).join("index.json")) {
        Ok(index) => index,
        Err(detail) => {
            findings.add(INDEX_DRIFT, None, detail);
            return None;
        }
    };
    if index.text("format") != Some(layer.format) {
        findings.add(
            INDEX_DRIFT,
            None,
            format!("index format is {:?}", index.text("format")),
        );
    }
    let head = snapshot.get("snapshot");
    let stamped = if layer.format == FORMAT_TOOLING {
        index.get("generated_at") == head.and_then(|head| head.get("generated_at"))
    } else {
        index.get("snapshot") == head
    };
    if !stamped || head.is_none() {
        findings.add(INDEX_DRIFT, None, "the index names a different snapshot");
    }
    let Some(members) = index.array(layer.index_array) else {
        findings.add(
            INDEX_DRIFT,
            None,
            format!("index has no '{}' array", layer.index_array),
        );
        return None;
    };
    let mut seen = BTreeSet::new();
    for member in members {
        let key = member.text(layer.key).unwrap_or_default();
        let Some(entry) = entries.get(key) else {
            findings.add(
                INDEX_DRIFT,
                Some(key),
                "the index lists a member the snapshot does not have",
            );
            continue;
        };
        if !seen.insert(key) {
            findings.add(INDEX_DRIFT, Some(key), "the index lists this member twice");
        }
        for field in layer.index_fields {
            if member.get(field) != entry.get(field) {
                findings.add(
                    INDEX_DRIFT,
                    Some(key),
                    format!("index field '{field}' differs from the snapshot"),
                );
            }
        }
        let (link_field, prefix) = layer.link;
        if member.text(link_field) != Some(format!("{prefix}{key}.json").as_str()) {
            findings.add(
                INDEX_DRIFT,
                Some(key),
                format!("index field '{link_field}' does not point at the member file"),
            );
        }
    }
    for key in entries.keys().filter(|key| !seen.contains(*key)) {
        findings.add(INDEX_DRIFT, Some(key), "missing from the index");
    }
    Some(members.len())
}

/// Recompute content identity as far as the inputs allow, and
/// say how far that was.
fn check_identity(
    layer: &Layer,
    entries: &BTreeMap<&str, &Json>,
    skill_files: Option<&Path>,
    findings: &mut Findings,
) -> &'static str {
    if layer.format == FORMAT_TOOLING {
        // No digest field exists: the canonical form compared in
        // `check_files` is the whole identity.
        return "entry canonical form";
    }
    for (key, entry) in entries {
        let sha = entry.text("content_sha256").unwrap_or_default();
        let hex = sha.len() == 64
            && sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex {
            findings.add(
                ENTRY_DRIFT,
                Some(key),
                "content_sha256 is not a lowercase SHA-256",
            );
            continue;
        }
        if entry.text("version") != Some(&sha[..12]) {
            findings.add(
                ENTRY_DRIFT,
                Some(key),
                "version is not the first 12 digits of content_sha256",
            );
        }
        let Some(dir) = skill_files else { continue };
        match read_file(&dir.join(key).join("SKILL.md")) {
            Err(detail) => findings.add(ENTRY_DRIFT, Some(key), detail),
            Ok(bytes) => {
                let actual = sha256_hex(&bytes);
                if actual != sha {
                    findings.add(
                        ENTRY_DRIFT,
                        Some(key),
                        format!("SKILL.md is sha256 {actual}, the snapshot records {sha}"),
                    );
                }
                let size = Json::Number(bytes.len().into());
                if entry.get("content_bytes") != Some(&size) {
                    findings.add(
                        ENTRY_DRIFT,
                        Some(key),
                        format!("SKILL.md is {} bytes, not the recorded size", bytes.len()),
                    );
                }
            }
        }
    }
    if skill_files.is_some() {
        "SKILL.md sha256 recomputed"
    } else {
        "recorded form only; SKILL.md not read (no --skill-files)"
    }
}

/// The feed must parse and cover the member set. The tooling
/// feed has one entry per member. The skills layer publishes a
/// single seed entry whose summary opens with the member count.
fn check_feed(
    root: &Path,
    layer: &Layer,
    entries: &BTreeMap<&str, &Json>,
    snapshot_count: usize,
    findings: &mut Findings,
) {
    let text = match read_file(&root.join(layer.feed))
        .and_then(|bytes| String::from_utf8(bytes).map_err(|e| format!("{}: {e}", layer.feed)))
    {
        Ok(text) => text,
        Err(detail) => return findings.add(FEED_INVALID, None, detail),
    };
    let feed = match roxmltree::Document::parse(&text) {
        Ok(feed) => feed,
        Err(e) => return findings.add(FEED_INVALID, None, format!("{}: {e}", layer.feed)),
    };
    const ATOM: &str = "http://www.w3.org/2005/Atom";
    if !feed.root_element().has_tag_name((ATOM, "feed")) {
        return findings.add(
            FEED_INVALID,
            None,
            format!("{}: the root is not an Atom feed", layer.feed),
        );
    }
    let child_text = |node: roxmltree::Node, name: &str| {
        node.children()
            .find(|child| child.has_tag_name((ATOM, name)))
            .and_then(|child| child.text())
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let rows: Vec<(String, String)> = feed
        .root_element()
        .children()
        .filter(|node| node.has_tag_name((ATOM, "entry")))
        .map(|node| (child_text(node, "id"), child_text(node, "summary")))
        .collect();

    if layer.format == FORMAT_SKILLS {
        let seeds: Vec<&String> = rows
            .iter()
            .filter(|(id, _)| id.ends_with(":skills:seeded"))
            .map(|(_, summary)| summary)
            .collect();
        let [summary] = seeds[..] else {
            return findings.add(
                FEED_INVALID,
                None,
                format!("expected one skills seed entry, found {}", seeds.len()),
            );
        };
        let said = summary.split(' ').next().unwrap_or_default();
        if said != snapshot_count.to_string() {
            findings.add(
                FEED_INVALID,
                None,
                format!(
                    "the skills seed entry says '{said}' members, the snapshot has {snapshot_count}"
                ),
            );
        }
        return;
    }
    let mut seen = BTreeSet::new();
    for (id, _) in &rows {
        let key = id
            .strip_prefix("urn:ntranch-registry:tooling:")
            .unwrap_or_default();
        if !entries.contains_key(key) {
            findings.add(
                FEED_INVALID,
                None,
                format!("feed id '{id}' names no snapshot member"),
            );
        } else if !seen.insert(key) {
            findings.add(FEED_INVALID, Some(key), "the feed lists this member twice");
        }
    }
    for key in entries.keys().filter(|key| !seen.contains(*key)) {
        findings.add(FEED_INVALID, Some(key), "missing from the feed");
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
