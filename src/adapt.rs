//! Adapt verification: the ADAPT-CHECK spec (adapt-check/1)
//! run over a skill artefact — the checks an adaptation must
//! pass to be called adapted, per the adapt-validation lane's
//! SPEC.md of record (2026-12-15).
//!
//! The spec is artefact-facing: everything it requires must
//! be findable IN the artefact (its SKILL.md and the files it
//! carries with it), not only in the lane record that produced
//! it. Ten checks, AC-01…AC-10, each with a named `ADAPT-*`
//! failure; a check that cannot be evaluated says SKIP with
//! the reason, never a silent pass. The checker reports; it
//! does not cure.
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
use crate::skills::SkillFacts;

/// The spec this module implements.
pub const SPEC_ID: &str = "adapt-check/1";

/// Bounds, as in the prototype: files read at most this many
/// bytes; references checked at most this many.
pub const MAX_FILE_BYTES: u64 = 4_000_000;
const MAX_REFS: usize = 200;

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
    frontmatter: String,
    companions: Vec<(PathBuf, String)>,
    corpus: String,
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

    let mut companions: Vec<(PathBuf, String)> = Vec::new();
    // references/ beside the primary document.
    let refs_dir = art_dir.join("references");
    if refs_dir.is_dir() {
        let mut names: Vec<PathBuf> = Vec::new();
        if let Ok(rd) = fs::read_dir(&refs_dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|x| x == "md") {
                    names.push(p);
                }
            }
        }
        names.sort();
        for p in names {
            if let Ok(text) = read_bounded(&p) {
                companions.push((p, text));
            }
        }
    }
    // seeds/*.json under the target (format-proposal lanes
    // carry their provenance in the data files).
    let seeds_dir = target.join("seeds");
    if seeds_dir.is_dir() {
        let mut names: Vec<PathBuf> = Vec::new();
        if let Ok(rd) = fs::read_dir(&seeds_dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|x| x == "json") {
                    names.push(p);
                }
            }
        }
        names.sort();
        for p in names {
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

    Ok(Artefact {
        dir: art_dir,
        primary,
        frontmatter,
        companions,
        corpus,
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
    let lower = corpus.to_lowercase();
    let idx = lower.find("provenance")?;
    let tail = &corpus[idx..];
    let end = tail.find("\n\n").unwrap_or(tail.len().min(1600));
    Some(tail[..end.min(1600)].to_string())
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

fn check_ac03(art: &Artefact, record: &Option<RecordInput>) -> Outcome {
    let Some(record) = record else {
        return Outcome::Skip("no record of record supplied (record/source_key)".to_string());
    };
    let Some(record_lic) = record_licence(&record.text, &record.source_key) else {
        return Outcome::Skip(format!(
            "record carries no Licence line in the section matching '{}'",
            record.source_key
        ));
    };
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

fn check_ac05(art: &Artefact, record: &Option<RecordInput>) -> Outcome {
    // Prefer the record's licence (ground truth) over the
    // artefact's claim.
    let family = record
        .as_ref()
        .and_then(|r| record_licence(&r.text, &r.source_key))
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
    // Markdown links with relative targets.
    let bytes = art.primary.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b']' && bytes[i + 1] == b'(' {
            let start = i + 2;
            let mut j = start;
            while j < bytes.len() && bytes[j] != b')' {
                j += 1;
            }
            if j < bytes.len() {
                let target = art.primary[start..j].trim().to_string();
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
    // Backticked path-like tokens and sibling skill names.
    for token in art.primary.split('`').skip(1).step_by(2) {
        let t = token.trim();
        let path_like = (t.contains('/')
            && [".md", ".py", ".rs", ".json", ".toml", ".yaml", ".yml"]
                .iter()
                .any(|e| t.ends_with(e)))
            || t.ends_with('/');
        // Home-absolute and root-absolute paths are not
        // artefact-relative references — they are record
        // references (AC-10's business), and resolving them
        // against the artefact dir would false-fail.
        if path_like
            && !t.contains("://")
            && !t.contains(char::is_whitespace)
            && !t.starts_with('~')
            && !t.starts_with('/')
        {
            refs.insert(t.to_string());
        } else if t.starts_with("local-")
            && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && own_name.as_deref() != Some(t)
        {
            refs.insert(format!("@skill:{t}"));
        }
        if refs.len() >= MAX_REFS {
            break;
        }
    }
    // Sibling skill names are also named in plain prose, not
    // only in backticks; the `local-` prefix is distinctive
    // enough to scan raw.
    for word in art
        .primary
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
    {
        if word.starts_with("local-") && word.len() > 6 && own_name.as_deref() != Some(word) {
            refs.insert(format!("@skill:{word}"));
        }
        if refs.len() >= MAX_REFS {
            break;
        }
    }
    refs
}

fn check_ac09(art: &Artefact, skills_roots: &[PathBuf]) -> Outcome {
    let refs = extract_refs(art);
    if refs.is_empty() {
        return Outcome::Skip("the artefact makes no file or sibling-skill references".to_string());
    }
    let mut dead: Vec<String> = Vec::new();
    for r in &refs {
        if let Some(skill) = r.strip_prefix("@skill:") {
            if !skills_roots.iter().any(|root| root.join(skill).is_dir()) {
                dead.push(format!(
                    "{r} (no such skill in {})",
                    skills_roots
                        .iter()
                        .map(|root| root.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        } else {
            let p = art.dir.join(r.trim_end_matches('/'));
            if !p.exists() {
                dead.push(r.clone());
            }
        }
    }
    if dead.is_empty() {
        Outcome::Pass(format!("{} references resolve", refs.len()))
    } else {
        Outcome::Fail(
            "ADAPT-DEAD-LINK",
            format!(
                "{} of {} references dead: {}",
                dead.len(),
                refs.len(),
                dead.join(", ")
            ),
        )
    }
}

fn check_ac10(art: &Artefact) -> Outcome {
    for token in art
        .corpus
        .split(|c: char| c.is_whitespace() || c == '`' || c == '"' || c == '(' || c == ')')
    {
        let t = token.trim_matches(|c| c == ',' || c == ';');
        if t.ends_with("RECORD.md") || t.ends_with("CENSUS.md") {
            return Outcome::Pass(format!("record reference: {t}"));
        }
    }
    if contains_ci(&art.corpus, "\"record\":") {
        return Outcome::Pass("record reference carried in a data file's provenance".to_string());
    }
    Outcome::Fail(
        "ADAPT-NO-RECORD-REF",
        "no reference to the lane record / census that carries this adaptation".to_string(),
    )
}

/// The ten checks, in spec order: (id, name, outcome).
fn run_checks(
    art: &Artefact,
    skills_roots: &[PathBuf],
    record: &Option<RecordInput>,
) -> Vec<(&'static str, &'static str, Outcome)> {
    vec![
        ("AC-01", "source-named", check_ac01(art)),
        ("AC-02", "licence-stated", check_ac02(art)),
        ("AC-03", "licence-matches-record", check_ac03(art, record)),
        ("AC-04", "adaptation-basis-stated", check_ac04(art)),
        (
            "AC-05",
            "study-marker-where-forbidden",
            check_ac05(art, record),
        ),
        ("AC-06", "attribution-present", check_ac06(art)),
        ("AC-07", "validation-note", check_ac07(art)),
        ("AC-08", "bloch-label", check_ac08(art)),
        ("AC-09", "links-resolve", check_ac09(art, skills_roots)),
        ("AC-10", "record-reference", check_ac10(art)),
    ]
}

/// Run the spec over one censused skill. `extra_roots` are
/// the census's configured skills roots; the artefact's own
/// root (its parent dir's parent) is always added for AC-09
/// sibling resolution. The record of record is the caller's
/// explicit input (`None` in census surfaces: AC-03 SKIPs,
/// named, and AC-05 falls back to the stated licence).
pub fn verify_facts(
    facts: &SkillFacts,
    extra_roots: &[PathBuf],
    record: Option<&RecordInput>,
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
    let outcomes = run_checks(&art, &roots, &record_owned);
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
    let adapted = failing.is_empty();
    AdaptVerdict {
        json: json!({
            "spec": SPEC_ID,
            "bloch_label": label,
            "checks": checks,
            "failing": failing,
            "verdict": if adapted { "adapted" } else { "not-yet" },
        }),
        bloch_label: label,
        adapted,
    }
}

/// [`verify_facts`] in the `adapt_verify` op's shape: the
/// verdict block plus the skill's census identity fields,
/// matching `skill_verify`'s flat output shape.
pub fn verify_skill(
    cfg: &crate::Config,
    facts: &SkillFacts,
    record: Option<&RecordInput>,
) -> Value {
    let verdict = verify_facts(facts, &cfg.skills_roots, record);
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

    const CLEAN_SKILL: &str = "---\nname: local-fixture\ndescription: fixture\nlicense: MIT\nmetadata:\n  content_label: nsfw\n---\n\n# Fixture\n\n**Provenance.** Adapted clean-room from example/fixture-skill\n(https://github.com/example/fixture-skill), MIT, © 2026 Example.\nSee `references/NOTES.md`. Lane record: `~/workspace/fixture-lane/RECORD.md`.\n\n## Checker\n\nRun the adapt checks over this skill; it must pass before the skill counts.\n";

    #[test]
    fn clean_skill_is_adapted() {
        let dir = fixture("clean");
        write(&dir.join("SKILL.md"), CLEAN_SKILL);
        write(&dir.join("references/NOTES.md"), "# notes\n");
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(verdict.adapted, "{}", verdict.json);
        assert_eq!(verdict.bloch_label.as_deref(), Some("nsfw"));
        assert_eq!(verdict.json["verdict"], json!("adapted"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn licence_fraud_against_the_record_is_named() {
        let dir = fixture("fraud");
        write(&dir.join("SKILL.md"), CLEAN_SKILL);
        write(&dir.join("references/NOTES.md"), "# notes\n");
        let record = RecordInput {
            text: "## 1. example/fixture-skill — STUDY\n\nLicence: **none** (no LICENSE file).\n"
                .to_string(),
            source_key: "fixture-skill".to_string(),
        };
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], Some(&record));
        assert!(!verdict.adapted);
        assert!(
            verdict.json["failing"]
                .as_array()
                .expect("failing list")
                .iter()
                .any(|f| f.as_str() == Some("AC-03 ADAPT-LICENCE-MISMATCH")),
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
            "---\nname: local-fixture\ndescription: fixture\nlicense: MIT\n---\n\n# Fixture\n\n**Provenance.** Adapted clean-room from example/fixture-skill, MIT, © 2026 Example.\nRecord: `~/workspace/fixture-lane/RECORD.md`.\n\n## Validation\n\nValidated.\n",
        );
        let facts = facts_for(&dir);
        let verdict = verify_facts(&facts, &[], None);
        assert!(!verdict.adapted);
        assert_eq!(verdict.bloch_label, None);
        assert!(
            verdict.json["failing"]
                .as_array()
                .expect("failing list")
                .iter()
                .any(|f| f.as_str() == Some("AC-08 ADAPT-NO-BLOCH-LABEL")),
            "{}",
            verdict.json
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
