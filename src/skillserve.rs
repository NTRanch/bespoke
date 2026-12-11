//! Skills over MCP: the Skills extension, `io.modelcontextprotocol/skills`
//! (SEP-2640, Final; extension spec at Beta) — the *delivery*
//! layer over bespoke's skill census.
//!
//! The census ([`crate::skills`]) is the findability layer: it
//! names every skill in the corpus and judges its Agent Skills
//! format. This module is the layer beneath it that the audit
//! (mcp-extensions-audit §5, ADAPT) commissioned: a client that
//! negotiates the extension can *load* the skills the census
//! found, with integrity the filesystem route cannot offer —
//! every entry carries the complete frontmatter and a manifest
//! of every file with its SHA-256 digest and byte size, and the
//! bytes themselves move via `resources/read`, verifiable
//! against the manifest before use.
//!
//! Shape of record (SEP-2640, kept exactly):
//!
//! - The extension is declared in `server/discover` with an
//!   empty settings object (support, no optional features —
//!   `directoryRead` stays off, so `resources/directory/read`
//!   is not implemented), alongside the `resources` capability
//!   the extension depends on.
//! - `skills/list` (paginated, entries atomic) and
//!   `skills/get` (by `SKILL.md` URI, independent of the
//!   listing) return entries of `{uri, frontmatter, resources}`;
//!   `resources` is the complete file manifest
//!   (`{uri, digest: "sha256:…", size}` per file). Results carry
//!   `resultType`, plus `ttlMs` / `cacheScope` on the list
//!   (SEP-2549 list caching, 2026-07-28).
//! - Skill URIs are `skill://<skill-path>/<file-path>`; the
//!   final segment of `<skill-path>` is the skill's `name`.
//!   Corpus skills serve at `skill://<name>/…`; a name that
//!   collides across corpus roots serves the later root's copy
//!   under `skill://root-<n>/<name>/…`.
//! - An unknown skill or file URI is `-32602`, the code
//!   `resources/read` uses for unknown resources.
//!
//! What is served: the census's own well-formed set over the
//! corpus roots (`cfg.skills_roots` — the shared custom-skills
//! tree of record), nothing else. Malformed skills are withheld
//! (the registry appearance gate, mirrored), as are skills over
//! the extension's per-skill limits (512 files, 16 MiB total —
//! a host is not guaranteed to load those, so publishing them
//! would promise what cannot be kept). Repo-side skills
//! (`repo:<member>` census homes) stay census-only: the tree of
//! record for delivery is the corpus. Nested `SKILL.md` files
//! inside a skill are ordinary supporting files of the
//! enclosing skill's manifest, never separate entries.
//!
//! This module is gunsmith's Skills mechanism mirrored across
//! Bloch's line (the ruled twin pair): same wire shape, same
//! refusal behaviour, bespoke's own cursor namespace and
//! failure codes. The delivery tree is the shared corpus —
//! bespoke's default skills scope aligns with gunsmith's
//! (Owner ruling 2026-12-10, recorded on [`crate::Config`]) —
//! so the twins serve the same corpus by design; what never
//! crosses is fleet state: bespoke's roster, its repo-side
//! census homes, and its trim artefacts stay NTRanch-side.
//!
//! Nothing is cached server-side: every call re-reads the
//! corpus, so a listing is a point-in-time snapshot of the disk
//! (the census's own discipline — the records are the truth,
//! this is a channel over them).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rmcp::model::{Resource, ResourceContents};
use serde_json::{Value, json};
use sha2::Digest;

use crate::Config;
use crate::ops;
use crate::skills;

pub const EXTENSION_ID: &str = "io.modelcontextprotocol/skills";

/// Entries per `skills/list` page. An entry is atomic: a
/// skill's manifest is never split across pages.
const PAGE_SIZE: usize = 50;
/// Resources per `resources/list` page.
const RESOURCE_PAGE_SIZE: usize = 100;
/// SEP-2640 per-skill limits: a skill beyond either is withheld.
const MAX_FILES_PER_SKILL: usize = 512;
const MAX_SKILL_BYTES: u64 = 16 * 1024 * 1024;
/// SEP-2549 freshness hint for the listing: the corpus is
/// disk-backed and re-read per call; five minutes spares a
/// client re-enumerating a tree that changes by hand, rarely.
const LIST_TTL_MS: u64 = 300_000;
const CURSOR_PREFIX: &str = "bsk1:";

// JSON-RPC codes (SEP-2640: unknown skill/file is -32602, the
// resources/read unknown-resource code).
const INVALID_PARAMS: i32 = -32602;
const INTERNAL_ERROR: i32 = -32603;

/// A protocol-level failure of a skills request: a JSON-RPC
/// error code, a message, and optional typed `data`.
#[derive(Debug)]
pub struct SkillError {
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

impl SkillError {
    fn invalid_params(message: impl Into<String>) -> SkillError {
        SkillError {
            code: INVALID_PARAMS,
            message: message.into(),
            data: None,
        }
    }
    fn internal(message: impl Into<String>) -> SkillError {
        SkillError {
            code: INTERNAL_ERROR,
            message: message.into(),
            data: None,
        }
    }
}

type SkillResult<T> = Result<T, SkillError>;

// ---------- the served set ----------

/// One corpus skill located by the census, before its manifest
/// is built: identity and frontmatter are cheap (the census
/// already judged the format); file hashing is not, so it
/// happens per skill, on demand.
struct SkillDir {
    name: String,
    /// The `<skill-path>`: `<name>`, or `root-<n>/<name>` for a
    /// name collision from a later corpus root.
    uri_path: String,
    dir: PathBuf,
    frontmatter: Value,
}

/// One file of a served skill, as the manifest carries it.
struct ServedFile {
    /// Path relative to the skill dir, `/`-separated.
    rel: String,
    uri: String,
    size: u64,
    /// `sha256:<64 lowercase hex>`.
    digest: String,
}

/// Locate every servable skill: the census's well-formed set
/// over the corpus roots, in census order (roots in config
/// order, directories sorted within a root).
fn skill_index(cfg: &Config) -> Vec<SkillDir> {
    let facts = skills::census(cfg);
    let mut out: Vec<SkillDir> = Vec::new();
    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
    let mut used_paths: HashSet<String> = HashSet::new();
    for fact in &facts {
        if fact.home != "custom-skills" || !fact.frontmatter_ok {
            continue;
        }
        let Some(dir) = fact.path.parent().map(Path::to_path_buf) else {
            continue;
        };
        if !seen_dirs.insert(dir.clone()) {
            continue; // the same directory censused twice (a repeated root)
        }
        let Ok(text) = std::fs::read_to_string(&fact.path) else {
            continue;
        };
        let Some((fm_raw, _body)) = skills::split_frontmatter(&text) else {
            continue;
        };
        let frontmatter = frontmatter_json(&fm_raw);
        let uri_path = if used_paths.insert(fact.name.clone()) {
            fact.name.clone()
        } else {
            // Name collision: a later root's copy serves under a
            // root prefix, keeping the final segment == name.
            let root_idx = cfg
                .skills_roots
                .iter()
                .position(|r| fact.path.starts_with(r))
                .unwrap_or(0);
            let prefixed = format!("root-{}/{}", root_idx + 1, fact.name);
            if used_paths.insert(prefixed.clone()) {
                prefixed
            } else {
                continue; // no conforming URI left for this copy
            }
        };
        out.push(SkillDir {
            name: fact.name.clone(),
            uri_path,
            dir,
            frontmatter,
        });
    }
    out
}

/// Build one skill's manifest: every file under its directory,
/// recursively, with digest and size. `None` when the skill
/// cannot be served whole — a file unreadable, or the skill
/// over the extension's limits (withheld, per the module docs).
fn build_manifest(skill: &SkillDir) -> Option<Vec<ServedFile>> {
    let mut files: Vec<ServedFile> = Vec::new();
    let mut total: u64 = 0;
    let mut visited: HashSet<PathBuf> = HashSet::new();
    if let Ok(canon) = skill.dir.canonicalize() {
        visited.insert(canon);
    }
    let mut stack: Vec<PathBuf> = vec![skill.dir.clone()];
    while let Some(dir) = stack.pop() {
        let read = std::fs::read_dir(&dir).ok()?;
        let mut entries: Vec<_> = read.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let is_dir = path.is_dir();
            if is_dir {
                // Directory symlinks are followed once per
                // canonical target, so a link cycle cannot loop.
                if let Ok(canon) = path.canonicalize()
                    && visited.insert(canon)
                {
                    stack.push(path);
                }
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(&skill.dir)
                    .ok()?
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = std::fs::read(&path).ok()?;
                total += bytes.len() as u64;
                if files.len() >= MAX_FILES_PER_SKILL || total > MAX_SKILL_BYTES {
                    return None;
                }
                files.push(ServedFile {
                    uri: format!("skill://{}/{rel}", skill.uri_path),
                    size: bytes.len() as u64,
                    digest: format!("sha256:{}", sha256_hex(&bytes)),
                    rel,
                });
            }
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Some(files)
}

/// One skill's entry, exactly as `skills/list` and `skills/get`
/// carry it. `None` when the skill is withheld.
fn entry(skill: &SkillDir) -> Option<Value> {
    let files = build_manifest(skill)?;
    Some(json!({
        "uri": format!("skill://{}/SKILL.md", skill.uri_path),
        "frontmatter": skill.frontmatter,
        "resources": files
            .iter()
            .map(|f| json!({"uri": f.uri, "digest": f.digest, "size": f.size}))
            .collect::<Vec<_>>(),
    }))
}

/// Every servable entry, sorted by URI (deterministic order is
/// what makes cursor pagination stable across calls).
fn all_entries(cfg: &Config) -> Vec<Value> {
    let index = skill_index(cfg);
    let mut entries: Vec<Value> = index.iter().filter_map(entry).collect();
    entries.sort_by(|a, b| a["uri"].as_str().cmp(&b["uri"].as_str()));
    entries
}

// ---------- pagination ----------

fn encode_cursor(offset: usize) -> String {
    format!("{CURSOR_PREFIX}{offset}")
}

fn decode_cursor(params: &Value) -> SkillResult<usize> {
    match params.get("cursor") {
        None | Some(Value::Null) => Ok(0),
        Some(Value::String(raw)) => raw
            .strip_prefix(CURSOR_PREFIX)
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or_else(|| SkillError::invalid_params("invalid pagination cursor")),
        Some(_) => Err(SkillError::invalid_params("cursor must be a string")),
    }
}

fn page<T>(items: &[T], offset: usize, size: usize) -> (&[T], Option<String>) {
    if offset >= items.len() {
        return (&[], None);
    }
    let end = (offset + size).min(items.len());
    let next = (end < items.len()).then(|| encode_cursor(end));
    (&items[offset..end], next)
}

// ---------- skills/list ----------

/// `skills/list` — the served skills, one page. Params: an
/// optional `cursor`; anything else is ignored (the base list
/// contract), a non-object params is refused.
pub fn list(cfg: &Config, params: &Value) -> SkillResult<Value> {
    if !params.is_null() && !params.is_object() {
        return Err(SkillError::invalid_params(
            "skills/list params must be an object",
        ));
    }
    let offset = decode_cursor(params)?;
    let entries = all_entries(cfg);
    let (page_entries, next) = page(&entries, offset, PAGE_SIZE);
    let mut result = json!({
        "resultType": "complete",
        "skills": page_entries,
        "ttlMs": LIST_TTL_MS,
        "cacheScope": "public",
    });
    if let Some(next) = next {
        result["nextCursor"] = json!(next);
    }
    Ok(result)
}

// ---------- skills/get ----------

/// The `<skill-path>` a `SKILL.md` URI names, or the refusal
/// every malformed or non-skill URI earns.
fn skill_path_of(uri: &str) -> SkillResult<&str> {
    let rest = uri
        .strip_prefix("skill://")
        .ok_or_else(|| SkillError::invalid_params(format!("not a skill URI: {uri}")))?;
    rest.strip_suffix("/SKILL.md")
        .filter(|p| !p.is_empty())
        .ok_or_else(|| SkillError::invalid_params(format!("not a SKILL.md URI: {uri}")))
}

/// `skills/get` — one skill's entry by its `SKILL.md` URI,
/// independent of the listing. A URI that names no served
/// skill (unknown, malformed at census, or over the limits)
/// is `-32602`.
pub fn get(cfg: &Config, params: &Value) -> SkillResult<Value> {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return Err(SkillError::invalid_params("skills/get requires a uri"));
    };
    let path = skill_path_of(uri)?;
    let index = skill_index(cfg);
    let Some(skill) = index.iter().find(|s| s.uri_path == path) else {
        return Err(SkillError::invalid_params(format!("unknown skill: {uri}")));
    };
    match entry(skill) {
        Some(entry) => Ok(json!({"resultType": "complete", "skill": entry})),
        None => Err(SkillError::invalid_params(format!("unknown skill: {uri}"))),
    }
}

// ---------- resources ----------

/// The MIME type a file is listed and (when text) served with,
/// by extension; `None` for the binary rest.
fn mime_for(rel: &str) -> Option<&'static str> {
    let ext = rel.rsplit('.').next().unwrap_or("");
    Some(match ext.to_ascii_lowercase().as_str() {
        "md" => "text/markdown",
        "txt" => "text/plain",
        "json" => "application/json",
        "toml" => "application/toml",
        "yaml" | "yml" => "application/yaml",
        "html" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "ts" => "text/typescript",
        "py" => "text/x-python",
        "sh" => "text/x-shellscript",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

/// Every file of every served skill as a listable resource,
/// sorted by URI. `SKILL.md` resources carry the skill's name
/// and frontmatter description (SEP-2640 Resource Metadata).
fn all_resources(cfg: &Config) -> Vec<Resource> {
    let index = skill_index(cfg);
    let mut out: Vec<Resource> = Vec::new();
    for skill in &index {
        let Some(files) = build_manifest(skill) else {
            continue;
        };
        for file in &files {
            let mut resource = Resource::new(
                file.uri.clone(),
                file.rel.rsplit('/').next().unwrap_or(&file.rel).to_string(),
            );
            if file.rel == "SKILL.md" {
                resource.name = skill.name.clone();
                if let Some(desc) = skill.frontmatter["description"].as_str() {
                    resource.description = Some(desc.to_string());
                }
            }
            resource.mime_type = mime_for(&file.rel).map(str::to_string);
            resource.size = Some(file.size);
            out.push(resource);
        }
    }
    out.sort_by(|a, b| a.uri.cmp(&b.uri));
    out
}

/// `resources/list` over the skill namespace, one page.
pub fn list_resources(
    cfg: &Config,
    params: &Value,
) -> SkillResult<(Vec<Resource>, Option<String>)> {
    let offset = decode_cursor(params)?;
    let resources = all_resources(cfg);
    let (slice, next) = page(&resources, offset, RESOURCE_PAGE_SIZE);
    Ok((slice.to_vec(), next))
}

/// `resources/read` over the skill namespace: the bytes of one
/// file of one served skill. The URI must appear in the
/// skill's manifest — an unlisted file is not served, exactly
/// as a host must treat it as a verification failure. Text is
/// served as text when the bytes are valid UTF-8, as a blob
/// otherwise (the base resource contract).
pub fn read(cfg: &Config, uri: &str) -> SkillResult<ResourceContents> {
    let rest = uri
        .strip_prefix("skill://")
        .ok_or_else(|| SkillError::invalid_params(format!("unknown resource: {uri}")))?;
    let index = skill_index(cfg);
    // The owning skill is the longest skill-path that prefixes
    // the URI — skill paths nest (root-<n>/<name>), file paths
    // always follow.
    let mut owner: Option<&SkillDir> = None;
    for skill in &index {
        if rest.starts_with(&format!("{}/", skill.uri_path))
            && owner.is_none_or(|o| skill.uri_path.len() > o.uri_path.len())
        {
            owner = Some(skill);
        }
    }
    let Some(skill) = owner else {
        return Err(SkillError::invalid_params(format!(
            "unknown resource: {uri}"
        )));
    };
    let files = build_manifest(skill)
        .ok_or_else(|| SkillError::invalid_params(format!("unknown resource: {uri}")))?;
    let Some(file) = files.iter().find(|f| f.uri == uri) else {
        return Err(SkillError::invalid_params(format!(
            "unknown resource: {uri}"
        )));
    };
    let bytes = std::fs::read(skill.dir.join(&file.rel))
        .map_err(|e| SkillError::internal(format!("read {}: {e}", file.rel)))?;
    let mime = mime_for(&file.rel).map(str::to_string);
    match String::from_utf8(bytes) {
        Ok(text) => Ok(ResourceContents::TextResourceContents {
            uri: uri.to_string(),
            mime_type: mime,
            text,
            meta: None,
        }),
        Err(e) => Ok(ResourceContents::BlobResourceContents {
            uri: uri.to_string(),
            mime_type: mime,
            blob: base64_encode(e.as_bytes()),
            meta: None,
        }),
    }
}

// ---------- CLI faces ----------

fn to_failure(e: SkillError) -> ops::Failure {
    match e.code {
        INVALID_PARAMS => ops::Failure::params(e.message),
        _ => ops::Failure::domain("BSP-SKILLS", e.message),
    }
}

pub fn list_cli(cfg: &Config, params: &Value) -> ops::OpResult {
    list(cfg, params).map_err(to_failure)
}

pub fn get_cli(cfg: &Config, params: &Value) -> ops::OpResult {
    get(cfg, params).map_err(to_failure)
}

// ---------- frontmatter: YAML block -> JSON ----------

/// Render a SKILL.md frontmatter block as a JSON object: the
/// complete frontmatter, unchanged in content (SEP-2640: the
/// entry's `frontmatter` is a verbatim copy of the YAML,
/// rendered as JSON — hosts compare it field by field against
/// the served SKILL.md, so this parser follows YAML's own
/// reading of the shapes the corpus uses: top-level and nested
/// maps, block sequences, folded/literal block scalars, quoted
/// and plain scalars with core-schema typing). The census's
/// scalar reader ([`crate::skills`]) judges format; this
/// renderer is the delivery-side parse of the same block.
pub fn frontmatter_json(block: &str) -> Value {
    let lines: Vec<Line> = block
        .lines()
        .map(|raw| Line {
            indent: raw.len() - raw.trim_start_matches([' ', '\t']).len(),
            text: raw.trim_start().to_string(),
        })
        .collect();
    let mut pos = 0;
    let value = parse_node(&lines, &mut pos, 0);
    match value {
        Value::Object(_) => value,
        _ => json!({}),
    }
}

#[derive(Clone)]
struct Line {
    indent: usize,
    text: String,
}

/// The next line index at or after `pos` that carries content.
fn next_content(lines: &[Line], mut pos: usize) -> Option<usize> {
    while pos < lines.len() {
        if !lines[pos].text.is_empty() {
            return Some(pos);
        }
        pos += 1;
    }
    None
}

/// Parse the node starting at the first content line at or
/// after `*pos` whose indent is >= `min_indent`; consumes the
/// node's lines.
fn parse_node(lines: &[Line], pos: &mut usize, min_indent: usize) -> Value {
    let Some(start) = next_content(lines, *pos) else {
        return Value::Null;
    };
    let indent = lines[start].indent;
    if indent < min_indent {
        return Value::Null;
    }
    if lines[start].text.starts_with("- ") || lines[start].text == "-" {
        parse_sequence(lines, pos, indent)
    } else if split_key(&lines[start].text).is_some() {
        parse_map(lines, pos, indent)
    } else {
        // A bare scalar node: fold its lines together.
        let mut parts = Vec::new();
        while let Some(i) = next_content(lines, *pos) {
            if lines[i].indent != indent {
                break;
            }
            parts.push(lines[i].text.clone());
            *pos = i + 1;
        }
        parse_scalar(&parts.join(" "))
    }
}

/// Split a `key: rest` line at the first colon that ends the
/// key (followed by a space or end of line). Keys are the
/// corpus's plain scalars; a quoted key is not supported (the
/// census's charset discipline means served frontmatter does
/// not carry one at a key position this parser must split).
fn split_key(text: &str) -> Option<(String, String)> {
    let mut idx = 0;
    for (i, c) in text.char_indices() {
        if c == ':' && (i + 1 == text.len() || text.as_bytes()[i + 1] == b' ') {
            idx = i;
            break;
        }
        if c == ':' {
            return None;
        }
    }
    if idx == 0 {
        return None;
    }
    let key = text[..idx].trim().to_string();
    if key.is_empty()
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return None;
    }
    Some((key, text[idx + 1..].trim().to_string()))
}

fn parse_map(lines: &[Line], pos: &mut usize, indent: usize) -> Value {
    let mut map = serde_json::Map::new();
    while let Some(i) = next_content(lines, *pos) {
        let line = &lines[i];
        if line.indent != indent {
            break;
        }
        let Some((key, rest)) = split_key(&line.text) else {
            break;
        };
        *pos = i + 1;
        let value = if rest.is_empty() {
            // Nested block, or an explicit null.
            match next_content(lines, *pos) {
                Some(j) if lines[j].indent > indent => parse_node(lines, pos, lines[j].indent),
                _ => Value::Null,
            }
        } else if is_block_scalar_header(&rest) {
            parse_block_scalar(lines, pos, indent, &rest)
        } else {
            parse_scalar(&rest)
        };
        map.insert(key, value);
    }
    Value::Object(map)
}

fn parse_sequence(lines: &[Line], pos: &mut usize, indent: usize) -> Value {
    let mut items = Vec::new();
    while let Some(i) = next_content(lines, *pos) {
        let line = &lines[i];
        if line.indent != indent || !(line.text.starts_with("- ") || line.text == "-") {
            break;
        }
        let rest = line.text[1..].trim().to_string();
        *pos = i + 1;
        if rest.is_empty() {
            match next_content(lines, *pos) {
                Some(j) if lines[j].indent > indent => {
                    items.push(parse_node(lines, pos, lines[j].indent));
                }
                _ => items.push(Value::Null),
            }
        } else if split_key(&rest).is_some() {
            // An inline first pair: re-parse the item as a map
            // whose first line sits at the dash's content
            // column, over a synthetic line list (the dash line
            // plus the item's deeper-indented content lines),
            // then consume the real lines the parse covered.
            let mut synthetic = vec![Line {
                indent: indent + 2,
                text: rest,
            }];
            let mut ahead = *pos;
            while let Some(j) = next_content(lines, ahead) {
                if lines[j].indent <= indent {
                    break;
                }
                synthetic.push(lines[j].clone());
                ahead = j + 1;
            }
            let mut spos = 0;
            let value = parse_node(&synthetic, &mut spos, indent + 2);
            // spos counts synthetic lines; the first is the
            // dash line itself, the rest are real content lines.
            let mut real = spos.saturating_sub(1);
            let mut scan = *pos;
            while real > 0 {
                match next_content(lines, scan) {
                    Some(j) => {
                        scan = j + 1;
                        real -= 1;
                    }
                    None => break,
                }
            }
            *pos = scan;
            items.push(value);
        } else {
            items.push(parse_scalar(&rest));
        }
    }
    Value::Array(items)
}

fn is_block_scalar_header(rest: &str) -> bool {
    matches!(rest, ">" | ">-" | ">+" | "|" | "|-" | "|+")
}

/// Consume a block scalar: the lines more indented than the
/// owning key. Folded (`>`) joins lines with spaces (a blank
/// line becomes a newline); literal (`|`) keeps newlines.
/// Chomping: `-` strips the final newline, `+` keeps the
/// block's own trailing blank lines, default clips to one.
fn parse_block_scalar(lines: &[Line], pos: &mut usize, key_indent: usize, header: &str) -> Value {
    let folded = header.starts_with('>');
    let chomp = if header.ends_with('-') {
        "strip"
    } else if header.ends_with('+') {
        "keep"
    } else {
        "clip"
    };
    // Collect the block's raw lines (blank lines included).
    let mut block: Vec<&Line> = Vec::new();
    let mut scan = *pos;
    while scan < lines.len() {
        let line = &lines[scan];
        if line.text.is_empty() || line.indent > key_indent {
            block.push(line);
            scan += 1;
        } else {
            break;
        }
    }
    *pos = scan;
    // Trailing blank lines are chomping's business, not content.
    let mut trailing_blanks = 0;
    while block.last().is_some_and(|l| l.text.is_empty()) {
        block.pop();
        trailing_blanks += 1;
    }
    let body_lines: Vec<&str> = block.iter().map(|l| l.text.as_str()).collect();
    let mut body = if folded {
        let mut out = String::new();
        for (i, text) in body_lines.iter().enumerate() {
            if text.is_empty() {
                out.push('\n');
            } else {
                if i > 0 && !body_lines[i - 1].is_empty() {
                    out.push(' ');
                }
                out.push_str(text);
            }
        }
        out
    } else {
        body_lines.join("\n")
    };
    match chomp {
        "strip" => {}
        "keep" => {
            body.push('\n');
            for _ in 0..trailing_blanks {
                body.push('\n');
            }
        }
        _ => body.push('\n'),
    }
    Value::String(body)
}

/// One YAML scalar as JSON: quoted scalars unquote, plain
/// scalars take YAML core-schema typing (bool / null / number /
/// string). A trailing ` #` comment on a plain scalar is cut,
/// as YAML cuts it.
fn parse_scalar(raw: &str) -> Value {
    let text = raw.trim();
    if let Some(inner) = text.strip_prefix('"') {
        // Double-quoted: the corpus's quoted scalars are
        // JSON-shaped; parse as JSON, falling back to a manual
        // unescape of the common sequences.
        let token = format!("\"{inner}");
        if let Ok(Value::String(s)) = serde_json::from_str::<Value>(&token) {
            return Value::String(s);
        }
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                },
                '"' => break,
                _ => out.push(c),
            }
        }
        return Value::String(out);
    }
    if let Some(inner) = text.strip_prefix('\'') {
        let inner = inner.strip_suffix('\'').unwrap_or(inner);
        return Value::String(inner.replace("''", "'"));
    }
    let plain = match text.find(" #") {
        Some(i) => text[..i].trim_end(),
        None => text,
    };
    match plain {
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        "null" | "Null" | "NULL" | "~" | "" => return Value::Null,
        _ => {}
    }
    if let Ok(n) = plain.parse::<i64>() {
        return json!(n);
    }
    if let Ok(n) = plain.parse::<f64>()
        && plain.chars().any(|c| c == '.' || c == 'e' || c == 'E')
    {
        return json!(n);
    }
    Value::String(plain.to_string())
}

// ---------- SHA-256 (FIPS 180-4), via the crate's sha2 ----------
//
// The manifest needs digests; bespoke already carries the
// `sha2` crate for the catalogue freeze hashes, so the twin
// takes its digests from the same dependency rather than
// vendoring a second implementation (gunsmith's copy is
// in-module because its crate carries no hash dependency).
// The wrapper is pinned by the FIPS test vectors in this
// module's tests, exactly as gunsmith's implementation is.

/// SHA-256 of `bytes`, as lowercase hex (64 chars).
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = sha2::Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

// ---------- base64 (RFC 4648, standard alphabet) ----------
//
// Resource blobs ride as base64 and the crate carries no
// base64 dependency; this is the whole codec the read path
// needs, pinned by the RFC's vectors in the tests.

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

// ---------- tests ----------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_fips_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // The 56-byte FIPS vector (padding crosses a block edge).
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // One million 'a' (many blocks).
        let million = vec![b'a'; 1_000_000];
        assert_eq!(
            sha256_hex(&million),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn base64_rfc_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0xff, 0xfe, 0xfd]), "//79");
    }

    #[test]
    fn frontmatter_plain_and_quoted_scalars() {
        let fm = frontmatter_json(
            "name: local-demo\ndescription: \"A quoted description\"\norigin_lane: qompassai\nversion: 2\nflag: true\n",
        );
        assert_eq!(fm["name"], "local-demo");
        assert_eq!(fm["description"], "A quoted description");
        assert_eq!(fm["origin_lane"], "qompassai");
        assert_eq!(fm["version"], 2);
        assert_eq!(fm["flag"], true);
    }

    #[test]
    fn frontmatter_folded_block_scalar() {
        let fm = frontmatter_json(
            "name: local-demo\ndescription: >-\n  Work on the thing,\n  in two lines.\norigin_lane: qompassai\n",
        );
        assert_eq!(fm["description"], "Work on the thing, in two lines.");
        assert_eq!(fm["origin_lane"], "qompassai");
    }

    #[test]
    fn frontmatter_literal_block_scalar_keeps_newlines() {
        let fm = frontmatter_json("name: x\nnotes: |\n  line one\n  line two\nnext: y\n");
        assert_eq!(fm["notes"], "line one\nline two\n");
        assert_eq!(fm["next"], "y");
    }

    #[test]
    fn frontmatter_nested_map() {
        let fm = frontmatter_json(
            "name: local-ache\nmetadata:\n  evidence:\n    strength: self-reported\n  tier: 2\ncontent_label: nsfw\n",
        );
        assert_eq!(fm["metadata"]["evidence"]["strength"], "self-reported");
        assert_eq!(fm["metadata"]["tier"], 2);
        assert_eq!(fm["content_label"], "nsfw");
    }

    #[test]
    fn frontmatter_block_sequence() {
        let fm = frontmatter_json("name: x\ntags:\n  - alpha\n  - beta\n");
        assert_eq!(fm["tags"], json!(["alpha", "beta"]));
    }

    #[test]
    fn frontmatter_empty_value_is_null() {
        let fm = frontmatter_json("name: x\nlicense:\n");
        assert_eq!(fm["license"], Value::Null);
    }

    #[test]
    fn cursor_round_trip_and_refusals() {
        assert_eq!(decode_cursor(&json!({})).unwrap(), 0);
        assert_eq!(
            decode_cursor(&json!({"cursor": encode_cursor(50)})).unwrap(),
            50
        );
        assert!(decode_cursor(&json!({"cursor": "bogus"})).is_err());
        assert!(decode_cursor(&json!({"cursor": 7})).is_err());
        // Gunsmith's cursor namespace is foreign here.
        assert!(decode_cursor(&json!({"cursor": "gsk1:50"})).is_err());
    }

    #[test]
    fn skill_path_parsing() {
        assert_eq!(
            skill_path_of("skill://local-demo/SKILL.md").unwrap(),
            "local-demo"
        );
        assert_eq!(
            skill_path_of("skill://root-2/local-demo/SKILL.md").unwrap(),
            "root-2/local-demo"
        );
        assert!(skill_path_of("skill://local-demo/references/x.md").is_err());
        assert!(skill_path_of("https://example.com/SKILL.md").is_err());
        assert!(skill_path_of("skill:///SKILL.md").is_err());
    }
}
