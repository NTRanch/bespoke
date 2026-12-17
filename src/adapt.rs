//! Adapt verification: the ADAPT-CHECK spec (adapt-check/2)
//! run over a skill artefact — the checks an adaptation must
//! pass to be called adapted, per the adapt-validation lane's
//! SPEC.md of record (2026-12-15).
//!
//! The spec is artefact-facing: everything it requires must
//! be findable IN the artefact (its SKILL.md and the files it
//! carries with it), not only in the lane record that produced
//! it. Checks AC-01…AC-11, each with a named `ADAPT-*`
//! failure; a check that cannot be evaluated says SKIP with
//! the reason, never a silent pass — and a check the
//! artefact's own evidence makes *required* (AC-03 once a
//! record is in play) fails rather than skipping. The
//! checker reports; it does not cure.
//!
//! adapt-check/2 (the V2 extension, ASTRA 6.3 audit §V2)
//! closes the scope limits adapt-check/1 carried: AC-09 now
//! resolves home- and root-absolute references against the
//! declared seat instead of skipping them (an absent
//! absolute path — the Blender case — fails), and the
//! dependency manifest covers the artefact's supporting
//! files recursively, with cap exhaustion reported as a
//! PARTIAL verdict rather than silent truncation. Tool
//! references bind against provider live-list receipts
//! supplied by the caller. AC-10 requires the referenced
//! record to verify under record-seal/1 and to bind the
//! artefact's current digest: a bare `RECORD.md` token, or
//! a `"record":` substring in a data file, is not evidence.
//!
//! Placement (the lane's PLACEMENT.md): the verdicts live in
//! the twins — this module behind bespoke's `adapt_verify`
//! op, its per-skill verdicts riding `skill_census` — while
//! the checker *artefact* stays skill-carried and censused
//! (the 2026-12-09 design-drift precedent). AC-03's ground
//! truth (the evaluation record of record) is an explicit
//! input: lane-carried, never supplied from census roots.
//!
//! The check logic is the prototype checker's, ported
//! verbatim in behaviour (the lane's `checker/` is the
//! behavioural reference; its battery's fixtures are
//! re-expressed in this crate's tests).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::ops::Failure;
use crate::seal::{SealStatus, sha256_hex, verify_seal};
use crate::skills::SkillFacts;

/// A provider live-list receipt: the tool names one MCP
/// provider served at list time, as supplied by the caller
/// (lane-carried input, like the record of record). Tool
/// references in an artefact bind against these lists —
/// never against a card-derived universe.
#[derive(Debug, Clone)]
pub struct ProviderList {
    pub provider: String,
    pub profile: Option<String>,
    pub tools: Vec<String>,
}

/// The seat an adapt run resolves references against: the
/// operator home (for `~/…` references) and the provider
/// live-list receipts (for tool references).
#[derive(Debug, Clone)]
pub struct AdaptContext {
    pub home: PathBuf,
    pub providers: Vec<ProviderList>,
}

impl AdaptContext {
    /// The context census surfaces run with: the operator
    /// home from the environment, no provider receipts
    /// (tool references are then reported unverified,
    /// never assumed).
    pub fn from_env() -> AdaptContext {
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        AdaptContext {
            home,
            providers: Vec::new(),
        }
    }
}

/// The spec this module implements.
pub const SPEC_ID: &str = "adapt-check/2";

/// Bounds, as in the prototype: files read at most this many
/// bytes; references checked at most this many — exceeding
/// the reference bound makes the manifest (and the verdict)
/// PARTIAL, never silently truncated.
pub const MAX_FILE_BYTES: u64 = 4_000_000;
const MAX_REFS: usize = 200;
/// Companions (the artefact's carried files) are walked
/// recursively up to this many text files.
const MAX_WALK_FILES: usize = 512;

/// The Bloch scope this twin reports adapt verdicts for in
/// its census surfaces: bespoke is the NSFW twin. (Gunsmith's
/// mirror carries `"sfw"`.) Unlabelled artefacts are
/// reported by both twins — they fail AC-08 in both, which
/// is correct: labelling precedes routing.
pub const LABEL_SCOPE: &str = "nsfw";

/// The record of record for AC-03/AC-05: the evaluation or
/// census record's text plus the key naming the section that
/// covers this artefact's source. Lane-carried input.
#[derive(Debug, Clone)]
pub struct RecordInput {
    pub text: String,
    pub source_key: String,
}

/// Read a record of record (bounded), for the `adapt_verify`
/// op's `record` argument.
pub fn load_record(path: &Path, source_key: &str) -> Result<RecordInput, Failure> {
    let text = read_bounded(path).map_err(|e| Failure::domain("BSP-IO", e))?;
    Ok(RecordInput {
        text,
        source_key: source_key.to_string(),
    })
}

/// One skill's adapt verdict: the export-shaped JSON block,
/// the artefact's Bloch label as AC-08 found it (`None` when
/// unlabelled), and the summary verdict.
#[derive(Debug, Clone)]
pub struct AdaptVerdict {
    pub json: Value,
    pub bloch_label: Option<String>,
    pub adapted: bool,
}

/// Licence families the checker reasons about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Licence {
    Mit,
    Apache,
    Bsd,
    Gpl,
    Lgpl,
    Cc0,
    CcBy,
    Mpl,
    Isc,
    Unlicensed,
}

impl Licence {
    fn name(&self) -> String {
        match self {
            Licence::Mit => "MIT".to_string(),
            Licence::Apache => "Apache-2.0".to_string(),
            Licence::Bsd => "BSD".to_string(),
            Licence::Gpl => "GPL".to_string(),
            Licence::Lgpl => "LGPL".to_string(),
            Licence::Cc0 => "CC0".to_string(),
            Licence::CcBy => "CC-BY".to_string(),
            Licence::Mpl => "MPL-2.0".to_string(),
            Licence::Isc => "ISC".to_string(),
            Licence::Unlicensed => "none".to_string(),
        }
    }
    /// Licences under which adoption is permitted (attribution
    /// may still be required — that is AC-06's question).
    fn permits_adoption(&self) -> bool {
        matches!(
            self,
            Licence::Mit
                | Licence::Apache
                | Licence::Bsd
                | Licence::Cc0
                | Licence::CcBy
                | Licence::Mpl
                | Licence::Isc
        )
    }
    fn requires_attribution(&self) -> bool {
        matches!(self, Licence::Mit | Licence::Apache | Licence::CcBy)
    }
}

/// Detect the first licence family named in `text`, in a
/// fixed priority order so "LGPL" is never read as "GPL" and
/// "Apache-2.0" wins over a stray "MIT" elsewhere in the
/// same string.
fn licence_in(text: &str) -> Option<Licence> {
    let t = text;
    if contains_ci(t, "no licence")
        || contains_ci(t, "no license")
        || contains_ci(t, "unlicensed")
        || contains_ci(t, "all rights reserved")
    {
        return Some(Licence::Unlicensed);
    }
    if contains_ci(t, "LGPL") {
        return Some(Licence::Lgpl);
    }
    if contains_ci(t, "Apache-2.0")
        || contains_ci(t, "Apache 2.0")
        || contains_ci(t, "Apache License")
    {
        return Some(Licence::Apache);
    }
    if contains_ci(t, "GPL") {
        return Some(Licence::Gpl);
    }
    if contains_ci(t, "CC0") {
        return Some(Licence::Cc0);
    }
    if contains_ci(t, "CC-BY") || contains_ci(t, "CC BY") {
        return Some(Licence::CcBy);
    }
    if contains_ci(t, "MPL-2.0") || contains_ci(t, "Mozilla Public") {
        return Some(Licence::Mpl);
    }
    if contains_ci(t, "BSD") {
        return Some(Licence::Bsd);
    }
    if contains_ci(t, "MIT") {
        return Some(Licence::Mit);
    }
    if contains_ci(t, "ISC") {
        return Some(Licence::Isc);
    }
    None
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// One check's outcome.
#[derive(Debug)]
enum Outcome {
    Pass(String),
    Fail(&'static str, String),
    Skip(String),
}

/// The artefact under check: a primary document plus the
/// companion files the artefact itself carries
/// (references/, seeds/).
struct Artefact {
    dir: PathBuf,
    primary: String,
    primary_digest: String,
    frontmatter: String,
    companions: Vec<(PathBuf, String)>,
    corpus: String,
    walk_partial: bool,
}

fn read_bounded(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{}: exceeds {MAX_FILE_BYTES} bytes",
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn load_artefact(target: &Path) -> Result<Artefact, String> {
    let direct = target.join("SKILL.md");
    let proposal = target.join("proposal").join("SKILL.md");
    let primary_path = if direct.is_file() {
        direct
    } else if proposal.is_file() {
        proposal
    } else {
        return Err(format!(
            "no SKILL.md at {} or {}",
            direct.display(),
            proposal.display()
        ));
    };
    let primary = read_bounded(&primary_path)?;
    let art_dir = primary_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| target.to_path_buf());

    let frontmatter = frontmatter_of(&primary).to_string();

    // Companions: every text file the artefact carries,
    // walked recursively (references/, seeds/, scripts/,
    // record/, any subtree; `.git` excluded) — V2's
    // dependency manifest is built over the whole carried
    // tree, not two named directories. The walk is bounded;
    // hitting the bound marks it partial.
    let mut companions: Vec<(PathBuf, String)> = Vec::new();
    let mut walk_partial = false;
    {
        let mut walked: Vec<PathBuf> = Vec::new();
        let mut stack: Vec<PathBuf> = vec![art_dir.clone()];
        while let Some(dir) = stack.pop() {
            let mut entries: Vec<PathBuf> = Vec::new();
            if let Ok(rd) = fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    entries.push(entry.path());
                }
            }
            entries.sort();
            for path in entries {
                if path.file_name().map(|n| n.to_string_lossy()) == Some(".git".into()) {
                    continue;
                }
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if meta.is_dir() {
                    stack.push(path);
                } else if meta.is_file() {
                    walked.push(path);
                }
            }
        }
        walked.sort();
        const TEXT_EXTS: [&str; 9] = [
            "md", "json", "toml", "yaml", "yml", "txt", "rs", "py", "sh",
        ];
        let mut text_files = 0usize;
        for p in walked {
            if p == primary_path {
                continue;
            }
            if !p
                .extension()
                .is_some_and(|x| TEXT_EXTS.iter().any(|e| x == *e))
            {
                continue;
            }
            text_files += 1;
            if text_files > MAX_WALK_FILES {
                walk_partial = true;
                break;
            }
            if let Ok(text) = read_bounded(&p) {
                companions.push((p, text));
            }
        }
    }

    let mut corpus = primary.clone();
    for (_, text) in &companions {
        corpus.push('\n');
        corpus.push_str(text);
    }

    let primary_digest = sha256_hex(primary.as_bytes());
    Ok(Artefact {
        dir: art_dir,
        primary,
        primary_digest,
        frontmatter,
        companions,
        corpus,
        walk_partial,
    })
}

/// The YAML frontmatter block (between the first two `---`
/// lines), or "".
fn frontmatter_of(text: &str) -> &str {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return "";
    }
    let start = text.find('\n').map(|i| i + 1).unwrap_or(0);
    let rest = &text[start..];
    match rest.find("\n---") {
        Some(end) => &rest[..end],
        None => "",
    }
}

/// The paragraph that first mentions "provenance" (to the
/// end of the paragraph), the estate's usual place for the
/// licence statement.
fn provenance_block(corpus: &str) -> Option<String> {
    // Search ASCII in the original bytes: Unicode lowercasing can change
    // byte offsets before the match (for example, capital dotted I).
    let idx = corpus
        .as_bytes()
        .windows(b"provenance".len())
        .position(|window| window.eq_ignore_ascii_case(b"provenance"))?;
    let tail = &corpus[idx..];
    let mut end = tail.find("\n\n").unwrap_or(tail.len()).min(1600);
    // Keep the existing byte bound without splitting a UTF-8 code point.
    while !tail.is_char_boundary(end) {
        end -= 1;
    }
    Some(tail[..end].to_string())
}

/// The licence the artefact states, by the spec's search
/// order: frontmatter field, provenance block, any
/// licence-bearing line, any copyright-bearing line.
fn stated_licence(art: &Artefact) -> Option<Licence> {
    for line in art.frontmatter.lines() {
        let l = line.trim();
        if let Some(rest) = l
            .strip_prefix("license:")
            .or_else(|| l.strip_prefix("licence:"))
            && let Some(lic) = licence_in(rest)
        {
            return Some(lic);
        }
    }
    if let Some(block) = provenance_block(&art.corpus)
        && let Some(lic) = licence_in(&block)
    {
        return Some(lic);
    }
    for line in art.corpus.lines() {
        if contains_ci(line, "licen")
            && let Some(lic) = licence_in(line)
        {
            return Some(lic);
        }
    }
    for line in art.corpus.lines() {
        if (line.contains('©') || contains_ci(line, "copyright"))
            && let Some(lic) = licence_in(line)
        {
            return Some(lic);
        }
    }
    None
}

/// The licence a record of record states for the section
/// whose heading contains `source_key`.
fn record_licence(record: &str, source_key: &str) -> Option<Licence> {
    let mut in_section = false;
    for line in record.lines() {
        if line.starts_with("## ") {
            in_section = contains_ci(line, source_key);
            continue;
        }
        if in_section && (contains_ci(line, "licence:") || contains_ci(line, "license:")) {
            return licence_in(line);
        }
    }
    None
}

fn has_url(text: &str) -> Option<String> {
    for token in text.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '`') {
        let t = token.trim_matches(|c| c == ',' || c == ';' || c == '.');
        if t.starts_with("https://") || t.starts_with("http://") {
            return Some(t.to_string());
        }
    }
    None
}

/// An `owner/repo`-shaped token (not a file path: no known
/// file extension, no leading component from the artefact's
/// own layout). A leading domain component
/// (`github.com/owner/repo`) is accepted and reported as
/// its owner/repo tail.
fn repo_token_in(text: &str) -> Option<String> {
    const FILE_EXTS: [&str; 8] = [
        ".md", ".rs", ".py", ".json", ".toml", ".yaml", ".yml", ".txt",
    ];
    const LAYOUT: [&str; 6] = [
        "references",
        "scripts",
        "src",
        "examples",
        "tests",
        "crates",
    ];
    for raw in text.split(|c: char| {
        c.is_whitespace() || c == '`' || c == '(' || c == ')' || c == '"' || c == '\''
    }) {
        let t = raw.trim_matches(|c| c == ',' || c == ';' || c == '.' || c == ':' || c == '*');
        let parts: Vec<&str> = t.split('/').collect();
        let (a, b) = match parts.as_slice() {
            [a, b] => (*a, *b),
            [domain, a, b] if domain.contains('.') => (*a, *b),
            _ => continue,
        };
        let ok = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        };
        if ok(a) && ok(b) && !LAYOUT.contains(&a) && !FILE_EXTS.iter().any(|e| b.ends_with(e)) {
            return Some(format!("{a}/{b}"));
        }
    }
    None
}

fn is_estate_original(text: &str) -> bool {
    contains_ci(text, "estate-original")
        || contains_ci(text, "estate-authored")
        || contains_ci(text, "\"origin\": \"estate")
}

fn check_ac01(art: &Artefact) -> Outcome {
    // The provenance block is the authoritative place; a
    // repo-shaped token elsewhere in the text (e.g.
    // "sprite/pixel") is not a source.
    if let Some(block) = provenance_block(&art.corpus) {
        if let Some(url) = has_url(&block) {
            return Outcome::Pass(format!("source named by URL: {url}"));
        }
        if let Some(tok) = repo_token_in(&block) {
            return Outcome::Pass(format!("source named in provenance: {tok}"));
        }
    }
    if let Some(url) = has_url(&art.corpus) {
        return Outcome::Pass(format!("source named by URL: {url}"));
    }
    for line in art.corpus.lines() {
        if (contains_ci(line, "github.com") || contains_ci(line, "provenance"))
            && let Some(tok) = repo_token_in(line)
        {
            return Outcome::Pass(format!("source named: {tok}"));
        }
    }
    if is_estate_original(&art.corpus) {
        return Outcome::Pass("declared estate-original; no external source".to_string());
    }
    Outcome::Fail(
        "ADAPT-NO-SOURCE",
        "no URL, owner/repo identifier, or estate-original declaration in the artefact".to_string(),
    )
}

fn check_ac02(art: &Artefact) -> Outcome {
    match stated_licence(art) {
        Some(lic) => Outcome::Pass(format!("licence stated: {}", lic.name())),
        None => Outcome::Fail(
            "ADAPT-NO-LICENCE",
            "no licence stated in frontmatter, provenance block, or any licence/copyright line"
                .to_string(),
        ),
    }
}

fn compare_licences(art: &Artefact, record_lic: Licence) -> Outcome {
    match stated_licence(art) {
        Some(stated) if stated == record_lic => Outcome::Pass(format!(
            "stated licence {} matches the record of record",
            stated.name()
        )),
        Some(stated) => Outcome::Fail(
            "ADAPT-LICENCE-MISMATCH",
            format!(
                "artefact states {} but the record of record states {}",
                stated.name(),
                record_lic.name()
            ),
        ),
        None => Outcome::Fail(
            "ADAPT-LICENCE-MISMATCH",
            format!(
                "artefact states no licence; the record of record states {}",
                record_lic.name()
            ),
        ),
    }
}

fn check_ac03(art: &Artefact, record: &Option<RecordInput>, evidence: &Evidence) -> Outcome {
    // A caller-supplied record of record governs when given.
    if let Some(record) = record {
        let Some(record_lic) = record_licence(&record.text, &record.source_key) else {
            return Outcome::Fail(
                "ADAPT-RECORD-NO-LICENCE",
                format!(
                    "a record of record is in play but carries no Licence line in the                      section matching '{}' — once a record is in play this check is                      required and does not skip",
                    record.source_key
                ),
            );
        };
        return compare_licences(art, record_lic);
    }
    // Otherwise the record the artefact itself references,
    // once AC-10's resolution has located it.
    if let Some(text) = &evidence.record_text {
        let Some(needle) = &evidence.binding_digest else {
            return Outcome::Fail(
                "ADAPT-RECORD-NO-LICENCE",
                "the referenced record does not bind the artefact, so the section                  carrying its licence cannot be located"
                    .to_string(),
            );
        };
        let Some(record_lic) = record_licence_near(text, needle) else {
            return Outcome::Fail(
                "ADAPT-RECORD-NO-LICENCE",
                "the referenced record binds the artefact but its section carries                  no Licence line"
                    .to_string(),
            );
        };
        return compare_licences(art, record_lic);
    }
    Outcome::Skip("no record of record supplied or referenced".to_string())
}

fn check_ac04(art: &Artefact) -> Outcome {
    const BASIS: [&str; 9] = [
        "clean-room",
        "clean room",
        "rewritten",
        "re-expressed",
        "mechanism-only",
        "mechanism only",
        "written fresh for the estate",
        "estate-original",
        "estate-authored",
    ];
    for marker in BASIS {
        if contains_ci(&art.primary, marker) {
            return Outcome::Pass(format!("adaptation basis stated: '{marker}'"));
        }
    }
    Outcome::Fail(
        "ADAPT-NO-BASIS",
        "the primary artefact states no adaptation basis (clean-room / rewritten / \
         mechanism-only / estate-original)"
            .to_string(),
    )
}

fn check_ac05(
    art: &Artefact,
    record: &Option<RecordInput>,
    evidence: &Evidence,
) -> Outcome {
    // Prefer the record's licence (ground truth) over the
    // artefact's claim: the caller-supplied record first,
    // then the record the artefact itself references.
    let family = record
        .as_ref()
        .and_then(|r| record_licence(&r.text, &r.source_key))
        .or_else(|| {
            evidence
                .record_text
                .as_ref()
                .zip(evidence.binding_digest.as_ref())
                .and_then(|(text, needle)| record_licence_near(text, needle))
        })
        .or_else(|| stated_licence(art));
    let Some(family) = family else {
        return Outcome::Skip("source licence unknown to artefact and record".to_string());
    };
    if family.permits_adoption() {
        return Outcome::Pass(format!(
            "source licence {} permits adoption; no study marker required",
            family.name()
        ));
    }
    const MARKERS: [&str; 6] = [
        "study-only",
        "study oracle",
        "study target",
        "oracle",
        "not adopted",
        "not built in",
    ];
    for marker in MARKERS {
        if contains_ci(&art.primary, marker) {
            return Outcome::Pass(format!(
                "source licence {} forbids adoption; study marker present: '{marker}'",
                family.name()
            ));
        }
    }
    Outcome::Fail(
        "ADAPT-UNMARKED-STUDY",
        format!(
            "source licence {} forbids adoption but the artefact carries no study/oracle marker",
            family.name()
        ),
    )
}

fn check_ac06(art: &Artefact) -> Outcome {
    let Some(family) = stated_licence(art) else {
        return Outcome::Skip("no stated licence; attribution duty unevaluable".to_string());
    };
    if !family.requires_attribution() {
        return Outcome::Pass(format!(
            "licence {} carries no attribution duty",
            family.name()
        ));
    }
    if is_estate_original(&art.corpus) {
        return Outcome::Pass("estate-original: no external attribution duty attaches".to_string());
    }
    if art.corpus.contains('©') || contains_ci(&art.corpus, "copyright") {
        return Outcome::Pass("copyright holder named in the artefact".to_string());
    }
    if contains_ci(&art.corpus, "attribution") {
        return Outcome::Pass(
            "attribution carried by the companion the artefact points at".to_string(),
        );
    }
    Outcome::Fail(
        "ADAPT-NO-ATTRIBUTION",
        format!(
            "licence {} requires attribution; no copyright line or attribution pointer found",
            family.name()
        ),
    )
}

fn check_ac07(art: &Artefact) -> Outcome {
    for line in art.primary.lines() {
        let l = line.trim();
        if l.starts_with('#')
            && (contains_ci(l, "valid") || contains_ci(l, "verif") || contains_ci(l, "checker"))
        {
            return Outcome::Pass(format!("validation note: heading '{l}'"));
        }
        if l.starts_with("**Validation")
            || l.starts_with("Validation:")
            || l.starts_with("Validated")
        {
            return Outcome::Pass("validation statement present".to_string());
        }
    }
    Outcome::Fail(
        "ADAPT-NO-VALIDATION-NOTE",
        "no validation/checker section or validation statement in the primary artefact".to_string(),
    )
}

/// The artefact's Bloch label as AC-08 scans for it:
/// `content_label: sfw|nsfw` (or the JSON form) in the
/// primary document or any carried companion.
fn bloch_label_of(art: &Artefact) -> Option<&'static str> {
    for text in std::iter::once(&art.primary).chain(art.companions.iter().map(|(_, t)| t)) {
        for line in text.lines() {
            let l = line.trim().trim_matches('"').trim();
            if let Some(rest) = l
                .strip_prefix("content_label:")
                .or_else(|| l.strip_prefix("\"content_label\":"))
            {
                let v = rest.trim().trim_matches(|c| c == '"' || c == ',');
                if v == "sfw" {
                    return Some("sfw");
                }
                if v == "nsfw" {
                    return Some("nsfw");
                }
            }
        }
    }
    None
}

fn check_ac08(art: &Artefact) -> Outcome {
    match bloch_label_of(art) {
        Some(label) => Outcome::Pass(format!("Bloch label assigned: {label}")),
        None => Outcome::Fail(
            "ADAPT-NO-BLOCH-LABEL",
            "no content_label (sfw|nsfw) in the artefact's frontmatter or carried data".to_string(),
        ),
    }
}

/// References the artefact makes to files it carries, plus
/// sibling skill names, resolved against the artefact dir /
/// the skills roots.
fn extract_refs(art: &Artefact) -> BTreeSet<String> {
    let mut refs = BTreeSet::new();
    for text in std::iter::once(&art.primary).chain(art.companions.iter().map(|(_, t)| t)) {
        extract_refs_from(text, art, &mut refs);
    }
    refs
}

fn extract_refs_from(text: &str, art: &Artefact, refs: &mut BTreeSet<String>) {
    // Markdown links with relative targets.
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b']' && bytes[i + 1] == b'(' {
            let start = i + 2;
            let mut j = start;
            while j < bytes.len() && bytes[j] != b')' {
                j += 1;
            }
            if j < bytes.len() {
                let target = text[start..j].trim().to_string();
                if !target.is_empty()
                    && !target.contains("://")
                    && !target.starts_with('#')
                    && !target.starts_with("mailto:")
                {
                    refs.insert(target);
                }
            }
            i = j;
        }
        i += 1;
    }
    // The artefact's own name is a self-reference, never a
    // sibling.
    let own_name = art
        .frontmatter
        .lines()
        .find_map(|l| l.trim().strip_prefix("name:"))
        .map(|n| n.trim().trim_matches('"').to_string());
    // Backticked tokens: path-like tokens (relative,
    // home-absolute and root-absolute alike — V2 resolves
    // them all against the declared seat), dotted tool
    // references, and sibling skill names.
    for token in text.split('`').skip(1).step_by(2) {
        let t = token.trim();
        const FILE_EXTS: [&str; 9] = [
            ".md", ".py", ".rs", ".json", ".toml", ".yaml", ".yml", ".txt", ".sh",
        ];
        let path_like = (t.contains('/')
            && (FILE_EXTS.iter().any(|e| t.ends_with(e))
                || t.ends_with('/')
                || t.starts_with('~')
                || t.starts_with('/')))
            || t.starts_with("~/");
        // A dotted token with no slash, no file extension,
        // and a letter-led first segment reads as a tool
        // reference `provider.tool` (estate tool names are
        // snake_case; the provider segment is a server name).
        let tool_like = !t.contains('/')
            && !t.contains(char::is_whitespace)
            && t.split('.').count() >= 2
            && t.split('.').all(|seg| {
                !seg.is_empty()
                    && seg
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
            })
            && t.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && !FILE_EXTS.iter().any(|e| t.ends_with(e));
        if tool_like {
            refs.insert(format!("@tool:{t}"));
        } else if path_like && !t.contains("://") && !t.contains(char::is_whitespace) {
            refs.insert(t.to_string());
        } else if t.starts_with("local-")
            && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && own_name.as_deref() != Some(t)
        {
            refs.insert(format!("@skill:{t}"));
        }
    }
    // Sibling skill names are also named in plain prose, not
    // only in backticks; the `local-` prefix is distinctive
    // enough to scan raw.
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if word.starts_with("local-") && word.len() > 6 && own_name.as_deref() != Some(word) {
            refs.insert(format!("@skill:{word}"));
        }
    }
}


/// One dependency-manifest entry: a reference the artefact
/// makes, its role, and how it resolved.
#[derive(Debug)]
struct DepEntry {
    reference: String,
    kind: &'static str, // file | skill | tool
    role: &'static str,
    resolved: Option<PathBuf>,
    digest: Option<String>,
    status: &'static str, // ok | dead | unverified
}

/// The typed dependency manifest (audit §V2): every
/// reference from the primary document and all carried
/// companions, resolved against the declared seat, with a
/// digest over the resolved set. Cap exhaustion is
/// `partial`, never a silent truncation.
#[derive(Debug)]
struct DepManifest {
    entries: Vec<DepEntry>,
    partial: bool,
    digest: String,
    failures: Vec<(&'static str, String)>,
    tool_refs: usize,
}

fn classify_role(art: &Artefact, resolved: &Path) -> &'static str {
    if let Ok(rel) = resolved.strip_prefix(&art.dir) {
        let first = rel
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default();
        match first.as_str() {
            "references" => return "source_evidence",
            "examples" => return "example",
            "scripts" => return "local_helper",
            _ => {}
        }
        let ext = resolved
            .extension()
            .map(|x| x.to_string_lossy().into_owned())
            .unwrap_or_default();
        if ext == "md" || ext == "txt" {
            return "documentation";
        }
        return "generated_output";
    }
    let ext = resolved
        .extension()
        .map(|x| x.to_string_lossy().into_owned())
        .unwrap_or_default();
    if ext.is_empty() || ext == "sh" {
        "runtime_executable"
    } else {
        "other_host_reference"
    }
}

fn build_manifest(art: &Artefact, ctx: &AdaptContext, skills_roots: &[PathBuf]) -> DepManifest {
    let refs = extract_refs(art);
    let mut partial = art.walk_partial;
    if refs.len() > MAX_REFS {
        partial = true;
    }
    let mut entries: Vec<DepEntry> = Vec::new();
    let mut failures: Vec<(&'static str, String)> = Vec::new();
    let mut tool_refs = 0usize;
    // Declared seat roots a reference may resolve under:
    // the artefact itself, the operator home, /opt, and
    // the skills roots. A canonicalised target outside all
    // of them is an escape, not a reference.
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut allowed: Vec<PathBuf> = vec![art.dir.clone(), ctx.home.clone(), PathBuf::from("/opt")];
    allowed.extend(skills_roots.iter().cloned());
    let allowed_c: Vec<PathBuf> = allowed.iter().map(|p| canon(p)).collect();
    for r in refs.iter().take(MAX_REFS) {
        if let Some(skill) = r.strip_prefix("@skill:") {
            let found = skills_roots.iter().find(|root| root.join(skill).is_dir());
            if found.is_none() {
                failures.push((
                    "ADAPT-DEAD-LINK",
                    format!("{r} (no such skill in the skills roots)"),
                ));
            }
            entries.push(DepEntry {
                reference: r.clone(),
                kind: "skill",
                role: "skill_reference",
                resolved: found.map(|root| root.join(skill)),
                digest: None,
                status: if found.is_some() { "ok" } else { "dead" },
            });
            continue;
        }
        if let Some(tool) = r.strip_prefix("@tool:") {
            tool_refs += 1;
            let (provider, name) = tool.split_once('.').unwrap_or((tool, ""));
            let status = if ctx.providers.is_empty() {
                "unverified"
            } else if let Some(list) = ctx.providers.iter().find(|l| l.provider == provider) {
                if list.tools.iter().any(|t| t == name) {
                    "ok"
                } else {
                    failures.push((
                        "ADAPT-PROVIDER-MISMATCH",
                        format!(
                            "{tool}: provider '{provider}' serves no tool '{name}'                              in its live-list receipt"
                        ),
                    ));
                    "dead"
                }
            } else {
                failures.push((
                    "ADAPT-PROVIDER-UNKNOWN",
                    format!("{tool}: no live-list receipt for provider '{provider}'"),
                ));
                "dead"
            };
            entries.push(DepEntry {
                reference: r.clone(),
                kind: "tool",
                role: "mcp_operation",
                resolved: None,
                digest: None,
                status,
            });
            continue;
        }
        let target = if let Some(rest) = r.strip_prefix("~/") {
            ctx.home.join(rest)
        } else if r.starts_with('/') {
            PathBuf::from(r)
        } else {
            art.dir.join(r.trim_end_matches('/'))
        };
        if !target.exists() {
            failures.push(("ADAPT-DEAD-LINK", r.clone()));
            entries.push(DepEntry {
                reference: r.clone(),
                kind: "file",
                role: "other_host_reference",
                resolved: None,
                digest: None,
                status: "dead",
            });
            continue;
        }
        let resolved = canon(&target);
        if !allowed_c.iter().any(|root| resolved.starts_with(root)) {
            failures.push((
                "ADAPT-REF-ESCAPE",
                format!("{r} resolves outside the declared seat roots"),
            ));
            entries.push(DepEntry {
                reference: r.clone(),
                kind: "file",
                role: "other_host_reference",
                resolved: Some(resolved),
                digest: None,
                status: "dead",
            });
            continue;
        }
        let digest = if resolved.is_file()
            && fs::metadata(&resolved).map(|m| m.len()).unwrap_or(u64::MAX) <= MAX_FILE_BYTES
        {
            fs::read(&resolved).ok().map(|b| sha256_hex(&b))
        } else {
            None
        };
        let role = classify_role(art, &resolved);
        entries.push(DepEntry {
            reference: r.clone(),
            kind: "file",
            role,
            resolved: Some(resolved),
            digest,
            status: "ok",
        });
    }
    let mut canonical = String::new();
    for e in &entries {
        canonical.push_str(&e.reference);
        canonical.push('\0');
        canonical.push_str(e.role);
        canonical.push('\0');
        canonical.push_str(
            e.resolved
                .as_ref()
                .map(|p| p.display().to_string())
                .as_deref()
                .unwrap_or(""),
        );
        canonical.push('\0');
        canonical.push_str(e.digest.as_deref().unwrap_or(""));
        canonical.push('\n');
    }
    DepManifest {
        entries,
        partial,
        digest: sha256_hex(canonical.as_bytes()),
        failures,
        tool_refs,
    }
}

/// AC-10's evidence, resolved: the referenced record, its
/// seal state, and whether it binds the artefact's current
/// bytes (the record body carries the primary digest or
/// the dependency-manifest digest).
#[derive(Debug)]
struct Evidence {
    token: Option<String>,
    path: Option<PathBuf>,
    seal: Option<SealStatus>,
    bound: bool,
    detail: String,
    record_text: Option<String>,
    binding_digest: Option<String>,
}

fn resolve_evidence(art: &Artefact, ctx: &AdaptContext, manifest_digest: &str) -> Evidence {
    let mut token: Option<String> = None;
    for tok in art
        .corpus
        .split(|c: char| c.is_whitespace() || c == '`' || c == '"' || c == '(' || c == ')')
    {
        let t = tok.trim_matches(|c| c == ',' || c == ';');
        if t.ends_with("RECORD.md") || t.ends_with("CENSUS.md") {
            token = Some(t.to_string());
            break;
        }
    }
    let Some(token) = token else {
        return Evidence {
            token: None,
            path: None,
            seal: None,
            bound: false,
            detail: "no RECORD.md/CENSUS.md reference in the artefact".to_string(),
            record_text: None,
            binding_digest: None,
        };
    };
    let path = if let Some(rest) = token.strip_prefix("~/") {
        ctx.home.join(rest)
    } else if token.starts_with('/') {
        PathBuf::from(&token)
    } else {
        art.dir.join(&token)
    };
    let bytes = match fs::read(&path) {
        Ok(b) if (b.len() as u64) <= MAX_FILE_BYTES => b,
        Ok(_) => {
            return Evidence {
                token: Some(token),
                path: Some(path),
                seal: None,
                bound: false,
                detail: "the record exceeds the read bound".to_string(),
                record_text: None,
                binding_digest: None,
            };
        }
        Err(e) => {
            return Evidence {
                token: Some(token),
                path: Some(path),
                seal: None,
                bound: false,
                detail: format!("the record cannot be read: {e}"),
                record_text: None,
                binding_digest: None,
            };
        }
    };
    let check = verify_seal(&bytes);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let binding_digest = if text.contains(&art.primary_digest) {
        Some(art.primary_digest.clone())
    } else if text.contains(manifest_digest) {
        Some(manifest_digest.to_string())
    } else {
        None
    };
    let bound = check.status == SealStatus::Present && binding_digest.is_some();
    Evidence {
        token: Some(token),
        path: Some(path),
        seal: Some(check.status),
        bound,
        detail: check.findings.join("; "),
        record_text: Some(text),
        binding_digest,
    }
}

/// The licence a resolved record states in the section
/// that carries `needle` (the binding digest): the section
/// is located by the digest, not by a caller-supplied key.
fn record_licence_near(record: &str, needle: &str) -> Option<Licence> {
    let idx = record.find(needle)?;
    let head = &record[..idx];
    let section_start = head.rfind("\n## ").map(|i| i + 1).unwrap_or(0);
    let tail = &record[idx..];
    let section_end = tail.find("\n## ").map(|i| idx + i).unwrap_or(record.len());
    for line in record[section_start..section_end].lines() {
        if contains_ci(line, "licence:") || contains_ci(line, "license:") {
            return licence_in(line);
        }
    }
    None
}

fn check_ac09(manifest: &DepManifest) -> Outcome {
    if manifest.entries.is_empty() {
        return Outcome::Skip(
            "the artefact makes no file, sibling-skill, or tool references".to_string(),
        );
    }
    if manifest.failures.is_empty() {
        return Outcome::Pass(format!(
            "{} references resolve",
            manifest.entries.len()
        ));
    }
    let code = manifest
        .failures
        .iter()
        .map(|(c, _)| *c)
        .find(|c| *c != "ADAPT-DEAD-LINK")
        .unwrap_or("ADAPT-DEAD-LINK");
    let detail = manifest
        .failures
        .iter()
        .map(|(_, d)| d.clone())
        .collect::<Vec<_>>()
        .join(", ");
    Outcome::Fail(
        code,
        format!(
            "{} of {} references fail: {}",
            manifest.failures.len(),
            manifest.entries.len(),
            detail
        ),
    )
}

fn check_ac10(evidence: &Evidence) -> Outcome {
    let Some(token) = &evidence.token else {
        return Outcome::Fail(
            "ADAPT-NO-RECORD-REF",
            "no reference to the lane record / census that carries this adaptation"
                .to_string(),
        );
    };
    match evidence.seal {
        None => Outcome::Fail(
            "ADAPT-RECORD-MISSING",
            format!("record reference {token} does not resolve: {}", evidence.detail),
        ),
        Some(SealStatus::Present) if evidence.bound => Outcome::Pass(format!(
            "record verified: {token} — record-seal/1 PRESENT and bound to the              artefact's current digest"
        )),
        Some(SealStatus::Present) => Outcome::Fail(
            "ADAPT-RECORD-UNBOUND",
            format!(
                "record {token} verifies under record-seal/1 but carries neither                  the artefact's primary digest nor its manifest digest — a valid                  seal over other bytes is not evidence for these bytes"
            ),
        ),
        Some(status) => Outcome::Fail(
            "ADAPT-RECORD-SEAL",
            format!(
                "record {token} reads {} under record-seal/1, not PRESENT ({})",
                status.as_str(),
                evidence.detail
            ),
        ),
    }
}

fn check_ac11(manifest: &DepManifest, ctx: &AdaptContext) -> Outcome {
    if manifest.partial {
        return Outcome::Fail(
            "ADAPT-MANIFEST-PARTIAL",
            "the dependency manifest hit a bound (reference cap or companion-walk              cap): coverage is partial, so the verdict is PARTIAL — never a              silently truncated pass"
                .to_string(),
        );
    }
    if manifest.tool_refs > 0 && ctx.providers.is_empty() {
        return Outcome::Skip(format!(
            "{} tool references manifested, but no provider live-list receipt was              supplied to bind them against",
            manifest.tool_refs
        ));
    }
    Outcome::Pass(format!(
        "dependency manifest complete: {} entries, digest {}",
        manifest.entries.len(),
        manifest.digest
    ))
}

/// The checks, in spec order: (id, name, outcome), plus
/// the dependency manifest and the resolved evidence the
/// V2 checks are computed from.
fn run_checks(
    art: &Artefact,
    skills_roots: &[PathBuf],
    record: &Option<RecordInput>,
    ctx: &AdaptContext,
) -> (
    Vec<(&'static str, &'static str, Outcome)>,
    DepManifest,
    Evidence,
) {
    let manifest = build_manifest(art, ctx, skills_roots);
    let evidence = resolve_evidence(art, ctx, &manifest.digest);
    let checks = vec![
        ("AC-01", "source-named", check_ac01(art)),
        ("AC-02", "licence-stated", check_ac02(art)),
        (
            "AC-03",
            "licence-matches-record",
            check_ac03(art, record, &evidence),
        ),
        ("AC-04", "adaptation-basis-stated", check_ac04(art)),
        (
            "AC-05",
            "study-marker-where-forbidden",
            check_ac05(art, record, &evidence),
        ),
        ("AC-06", "attribution-present", check_ac06(art)),
        ("AC-07", "validation-note", check_ac07(art)),
        ("AC-08", "bloch-label", check_ac08(art)),
        ("AC-09", "links-resolve", check_ac09(&manifest)),
        ("AC-10", "record-reference", check_ac10(&evidence)),
        (
            "AC-11",
            "dependency-manifest",
            check_ac11(&manifest, ctx),
        ),
    ];
    (checks, manifest, evidence)
}

/// Run the spec over one censused skill, with an explicit
/// seat context. `extra_roots` are the census's configured
/// skills roots; the artefact's own root (its parent dir's
/// parent) is always added for AC-09 sibling resolution.
/// The record of record is the caller's explicit input;
/// when none is supplied, the record the artefact itself
/// references is resolved and used (AC-03/AC-05/AC-10).
pub fn verify_facts_ctx(
    facts: &SkillFacts,
    extra_roots: &[PathBuf],
    record: Option<&RecordInput>,
    ctx: &AdaptContext,
) -> AdaptVerdict {
    let target = facts
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| facts.path.clone());
    let mut roots: Vec<PathBuf> = extra_roots.to_vec();
    if let Some(root) = target.parent() {
        roots.push(root.to_path_buf());
    }
    let record_owned = record.cloned();
    let art = match load_artefact(&target) {
        Ok(a) => a,
        Err(e) => {
            return AdaptVerdict {
                json: json!({
                    "spec": SPEC_ID,
                    "bloch_label": Value::Null,
                    "checks": [],
                    "failing": [],
                    "verdict": "error",
                    "error": e,
                }),
                bloch_label: None,
                adapted: false,
            };
        }
    };
    let label = bloch_label_of(&art).map(str::to_string);
    let (outcomes, manifest, evidence) = run_checks(&art, &roots, &record_owned, ctx);
    let mut checks: Vec<Value> = Vec::new();
    let mut failing: Vec<String> = Vec::new();
    for (id, name, outcome) in &outcomes {
        let (status, failure, detail) = match outcome {
            Outcome::Pass(why) => ("pass", Value::Null, why.clone()),
            Outcome::Fail(code, why) => {
                failing.push(format!("{id} {code}"));
                ("fail", json!(code), why.clone())
            }
            Outcome::Skip(why) => ("skip", Value::Null, why.clone()),
        };
        checks.push(json!({
            "check": id,
            "name": name,
            "status": status,
            "failure": failure,
            "detail": detail,
        }));
    }
    let ac11_unbound = outcomes
        .iter()
        .any(|(id, _, o)| *id == "AC-11" && matches!(o, Outcome::Skip(_)));
    let verdict = if manifest.partial || ac11_unbound {
        "partial"
    } else if failing.is_empty() {
        "adapted"
    } else {
        "not-yet"
    };
    let manifest_json = json!({
        "digest": manifest.digest,
        "partial": manifest.partial,
        "entries": manifest.entries.iter().map(|e| json!({
            "reference": e.reference,
            "kind": e.kind,
            "role": e.role,
            "status": e.status,
            "resolved": e.resolved.as_ref().map(|p| p.display().to_string()),
            "sha256": e.digest,
        })).collect::<Vec<_>>(),
    });
    let evidence_json = json!({
        "reference": evidence.token,
        "path": evidence.path.as_ref().map(|p| p.display().to_string()),
        "seal": evidence.seal.map(|s| s.as_str()),
        "bound": evidence.bound,
    });
    AdaptVerdict {
        json: json!({
            "spec": SPEC_ID,
            "bloch_label": label,
            "checks": checks,
            "failing": failing,
            "verdict": verdict,
            "dependency_manifest": manifest_json,
            "evidence": evidence_json,
        }),
        bloch_label: label,
        adapted: verdict == "adapted",
    }
}

/// [`verify_facts_ctx`] with the census context (operator
/// home, no provider receipts).
pub fn verify_facts(
    facts: &SkillFacts,
    extra_roots: &[PathBuf],
    record: Option<&RecordInput>,
) -> AdaptVerdict {
    verify_facts_ctx(facts, extra_roots, record, &AdaptContext::from_env())
}

/// [`verify_facts`] in the `adapt_verify` op's shape: the
/// verdict block plus the skill's census identity fields,
/// matching `skill_verify`'s flat output shape.
pub fn verify_skill(
    cfg: &crate::Config,
    facts: &SkillFacts,
    record: Option<&RecordInput>,
) -> Value {
    verify_skill_ctx(cfg, facts, record, &[])
}

/// [`verify_skill`] with provider live-list receipts for
/// AC-09/AC-11 tool-reference binding.
pub fn verify_skill_ctx(
    cfg: &crate::Config,
    facts: &SkillFacts,
    record: Option<&RecordInput>,
    providers: &[ProviderList],
) -> Value {
    let ctx = AdaptContext {
        home: cfg.home.clone(),
        providers: providers.to_vec(),
    };
    let verdict = verify_facts_ctx(facts, &cfg.skills_roots, record, &ctx);
    let mut out = json!({
        "skill": facts.name,
        "path": facts.path.display().to_string(),
        "home": facts.home,
    });
    if let Some(block) = verdict.json.as_object() {
        for (key, value) in block {
            out[key] = value.clone();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts_for(dir: &Path) -> SkillFacts {
        SkillFacts {
            name: "local-fixture".to_string(),
            dir_name: "local-fixture".to_string(),
            path: dir.join("SKILL.md"),
            home: "custom-skills".to_string(),
            frontmatter_ok: true,
            issues: Vec::new(),
            description_len: 10,
        }
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("fixture dirs");
        }
        fs::write(path, text).expect("fixture write");
    }

    fn fixture(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bespoke-adapt-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("fixture root");
        dir
    }

    const CLEAN_SKILL: &str = "---\nname: local-fixture\ndescription: fixture\nlicense: MIT\nmetadata:\n  content_label: nsfw\n---\n\n# Fixture\n\n**Provenance.** Adapted clean-room from example/fixture-skill\n(https://github.com/example/fixture-skill), MIT, © 2026 Example.\nSee `references/NOTES.md`. Lane record: `record/RECORD.md`.\n\n## Checker\n\nRun the adapt checks over this skill; it must pass before the skill counts.\n";

    /// The sealed, digest-bound lane record the clean
    /// fixture references: its body names the artefact and
    /// states the licence in the section carrying the
    /// primary digest, then seals under record-seal/1.
    fn write_record(dir: &Path) {
        let primary = fs::read(dir.join("SKILL.md")).expect("primary read");
        let digest = sha256_hex(&primary);
        let body = format!(
            "# Lane record\n\n## local-fixture\n\nLicence: MIT\nArtefact: local-fixture\nPrimary digest: {digest}\n"
        );
        write(&dir.join("record/RECORD.md"), &crate::seal::seal_text(&body));
    }

    fn fixture_with_skill(tag: &str, skill: &str) -> PathBuf {
        let dir = fixture(tag);
        write(&dir.join("SKILL.md"), skill);
        write(&dir.join("references/NOTES.md"), "# notes\n");
        write_record(&dir);
        dir
    }

    fn failing(verdict: &AdaptVerdict) -> Vec<String> {
        verdict.json["failing"]
            .as_array()
            .expect("failing list")
            .iter()
            .filter_map(|f| f.as_str().map(str::to_string))
            .collect()
    }

    #[test]
    fn clean_skill_is_adapted() {
        let dir = fixture_with_skill("clean", CLEAN_SKILL);
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(verdict.adapted, "{}", verdict.json);
        assert_eq!(verdict.bloch_label.as_deref(), Some("nsfw"));
        assert_eq!(verdict.json["verdict"], json!("adapted"));
        assert_eq!(verdict.json["evidence"]["bound"], json!(true));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn licence_fraud_against_the_record_is_named() {
        let dir = fixture_with_skill("fraud", CLEAN_SKILL);
        let record = RecordInput {
            text: "## 1. example/fixture-skill — STUDY\n\nLicence: **none** (no LICENSE file).\n"
                .to_string(),
            source_key: "fixture-skill".to_string(),
        };
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], Some(&record));
        assert!(!verdict.adapted);
        assert!(
            failing(&verdict)
                .iter()
                .any(|f| f == "AC-03 ADAPT-LICENCE-MISMATCH"),
            "{}",
            verdict.json
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unlabelled_skill_fails_ac08() {
        let dir = fixture("nolabel");
        write(
            &dir.join("SKILL.md"),
            "---\nname: local-fixture\ndescription: fixture\nlicense: MIT\n---\n\n# Fixture\n\n**Provenance.** Adapted clean-room from example/fixture-skill, MIT, © 2026 Example.\nRecord: `record/RECORD.md`.\n\n## Validation\n\nValidated.\n",
        );
        write_record(&dir);
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(!verdict.adapted);
        assert_eq!(verdict.bloch_label, None);
        assert!(
            failing(&verdict)
                .iter()
                .any(|f| f == "AC-08 ADAPT-NO-BLOCH-LABEL"),
            "{}",
            verdict.json
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn absent_absolute_path_fails_ac09() {
        let skill = format!(
            "{CLEAN_SKILL}\nThe toolchain binary is `/opt/Blender/bin/blender-absent-v2-fixture`.\n"
        );
        let dir = fixture_with_skill("absent", &skill);
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(!verdict.adapted, "{}", verdict.json);
        assert!(
            failing(&verdict)
                .iter()
                .any(|f| f == "AC-09 ADAPT-DEAD-LINK"),
            "{}",
            verdict.json
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tool_refs_bind_against_the_named_provider() {
        let skill = format!("{CLEAN_SKILL}\nIt calls `fathom.census_fixture` for the census.\n");
        let dir = fixture_with_skill("provider", &skill);
        let facts = facts_for(&dir);
        let ctx = |providers: Vec<ProviderList>| AdaptContext {
            home: dir.clone(),
            providers,
        };
        let list = |tools: &[&str]| ProviderList {
            provider: "fathom".to_string(),
            profile: None,
            tools: tools.iter().map(|s| s.to_string()).collect(),
        };
        // Control: the named provider serves the named tool.
        let ok = verify_facts_ctx(&facts, &[], None, &ctx(vec![list(&["census_fixture"])]));
        assert!(ok.adapted, "{}", ok.json);
        // The provider serves no such tool.
        let bad = verify_facts_ctx(&facts, &[], None, &ctx(vec![list(&["other_tool"])]));
        assert!(!bad.adapted, "{}", bad.json);
        assert!(
            failing(&bad)
                .iter()
                .any(|f| f == "AC-09 ADAPT-PROVIDER-MISMATCH"),
            "{}",
            bad.json
        );
        // No receipt for the named provider at all.
        let unknown = verify_facts_ctx(
            &facts,
            &[],
            None,
            &ctx(vec![ProviderList {
                provider: "other-server".to_string(),
                profile: None,
                tools: vec!["census_fixture".to_string()],
            }]),
        );
        assert!(
            failing(&unknown)
                .iter()
                .any(|f| f == "AC-09 ADAPT-PROVIDER-UNKNOWN"),
            "{}",
            unknown.json
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fake_record_token_fails_ac10() {
        let dir = fixture("faketoken");
        write(&dir.join("SKILL.md"), CLEAN_SKILL);
        write(&dir.join("references/NOTES.md"), "# notes\n");
        // The referenced record exists and even carries the
        // digest — but it is not sealed, so it is not
        // evidence.
        let primary = fs::read(dir.join("SKILL.md")).expect("primary read");
        let digest = sha256_hex(&primary);
        write(
            &dir.join("record/RECORD.md"),
            &format!("# Lane record\n\nPrimary digest: {digest}\n"),
        );
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(!verdict.adapted, "{}", verdict.json);
        assert!(
            failing(&verdict)
                .iter()
                .any(|f| f == "AC-10 ADAPT-RECORD-SEAL"),
            "{}",
            verdict.json
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_seal_fails_ac10() {
        let dir = fixture_with_skill("tampered", CLEAN_SKILL);
        let record_path = dir.join("record/RECORD.md");
        let text = fs::read_to_string(&record_path).expect("record read");
        write(&record_path, &text.replacen("Licence: MIT", "Licence: GPL", 1));
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(!verdict.adapted, "{}", verdict.json);
        assert!(
            failing(&verdict)
                .iter()
                .any(|f| f == "AC-10 ADAPT-RECORD-SEAL"),
            "{}",
            verdict.json
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn valid_seal_on_old_bytes_fails_ac10() {
        let dir = fixture_with_skill("oldbytes", CLEAN_SKILL);
        // The artefact moves after its record was sealed:
        // the seal still verifies, but it binds other bytes.
        write(
            &dir.join("SKILL.md"),
            &format!("{CLEAN_SKILL}\nOne more line.\n"),
        );
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(!verdict.adapted, "{}", verdict.json);
        assert!(
            failing(&verdict)
                .iter()
                .any(|f| f == "AC-10 ADAPT-RECORD-UNBOUND"),
            "{}",
            verdict.json
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn required_check_no_longer_skips_into_adapted() {
        let dir = fixture_with_skill("nolicence", CLEAN_SKILL);
        let record = RecordInput {
            text: "## fixture-skill\n\nThis section states no licence at all.\n".to_string(),
            source_key: "fixture-skill".to_string(),
        };
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], Some(&record));
        assert!(!verdict.adapted, "{}", verdict.json);
        assert!(
            failing(&verdict)
                .iter()
                .any(|f| f == "AC-03 ADAPT-RECORD-NO-LICENCE"),
            "{}",
            verdict.json
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reference_cap_exhaustion_is_partial_never_silent() {
        let mut skill = CLEAN_SKILL.to_string();
        skill.push_str("\n## References\n\n");
        for i in 0..(MAX_REFS + 5) {
            skill.push_str(&format!("`references/n{i}.md` "));
        }
        skill.push('\n');
        let dir = fixture_with_skill("cap", &skill);
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(!verdict.adapted, "{}", verdict.json);
        assert_eq!(verdict.json["verdict"], json!("partial"));
        assert_eq!(
            verdict.json["dependency_manifest"]["partial"],
            json!(true)
        );
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod provenance_utf8_regression {
    use super::provenance_block;

    #[test]
    fn provenance_byte_limit_preserves_utf8() {
        for character in ['§', '€', '𐀀'] {
            let input = format!("provenance{}{} end", "a".repeat(1589), character);
            let result = provenance_block(&input).expect("provenance found");
            assert_eq!(result.len(), 1599);
            assert!(input.starts_with(&result));
        }
    }

    #[test]
    fn provenance_match_uses_original_byte_offsets() {
        let input = "İ PROVENANCE MIT\n\nnext";
        assert_eq!(provenance_block(input).as_deref(), Some("PROVENANCE MIT"));
    }

    #[test]
    fn provenance_ascii_and_absent_controls() {
        assert_eq!(
            provenance_block("x provenance MIT\n\nnext").as_deref(),
            Some("provenance MIT")
        );
        assert_eq!(provenance_block("no license paragraph"), None);
        let input = format!("provenance{}", "a".repeat(1700));
        assert_eq!(provenance_block(&input).unwrap().len(), 1600);
    }
}
