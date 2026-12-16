//! record-seal/1 verification, shared by the artefact
//! registry (receipt evidence) and adapt-check/2 (AC-10
//! evidence binding).
//!
//! The convention (record-integrity checker of record,
//! 2026-12-09): a record of consequence ends with a seal
//! line
//!
//! ```text
//! <!-- record-seal/1 sha256=<64 lowercase hex> -->
//! ```
//!
//! carrying the SHA-256 of every byte above it. This module
//! verifies that shape and nothing more: a verifying seal
//! proves byte custody, never semantic correctness — the
//! binding of a record to an artefact is the caller's
//! further check (the record must name the artefact and
//! carry its current digest).

/// SHA-256 of `bytes`, as lowercase hex (the sha2 crate,
/// bespoke's established hash dependency).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

const SEAL_PREFIX: &str = "<!-- record-seal/1 sha256=";
const SEAL_SUFFIX: &str = " -->";

/// The classification of one record's seal state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealStatus {
    /// One terminal seal line, and its hash verifies.
    Present,
    /// No seal line at all (and no damage signature this
    /// module judges).
    Unsealed,
    /// A seal exists but does not verify, is not terminal,
    /// or is one of several.
    Broken,
}

impl SealStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SealStatus::Present => "present",
            SealStatus::Unsealed => "unsealed",
            SealStatus::Broken => "broken",
        }
    }
}

/// One seal verification: the status, the hash the seal
/// carries (when one is present), and the findings behind
/// a non-PRESENT reading.
#[derive(Debug, Clone)]
pub struct SealCheck {
    pub status: SealStatus,
    pub seal_hash: Option<String>,
    pub findings: Vec<String>,
}

fn parse_seal_line(line: &str) -> Option<String> {
    let inner = line
        .trim_end()
        .strip_prefix(SEAL_PREFIX)?
        .strip_suffix(SEAL_SUFFIX)?;
    if inner.len() == 64
        && inner
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Some(inner.to_string())
    } else {
        None
    }
}

/// Verify the record-seal/1 seal over `bytes`, under the
/// checker's own rules: at most one seal line; the seal is
/// the last non-empty line; the hash is the SHA-256 of
/// every byte before the seal line.
pub fn verify_seal(bytes: &[u8]) -> SealCheck {
    // Byte spans of each line (without the `\n`).
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            spans.push((start, i));
            start = i + 1;
        }
    }
    if start < bytes.len() {
        spans.push((start, bytes.len()));
    }
    let line_text = |span: (usize, usize)| -> String {
        String::from_utf8_lossy(&bytes[span.0..span.1]).into_owned()
    };
    let seals: Vec<(usize, String)> = spans
        .iter()
        .enumerate()
        .filter_map(|(idx, &span)| parse_seal_line(&line_text(span)).map(|h| (idx, h)))
        .collect();
    let last_nonempty = spans
        .iter()
        .rposition(|&span| !line_text(span).trim().is_empty());
    match seals.len() {
        0 => SealCheck {
            status: SealStatus::Unsealed,
            seal_hash: None,
            findings: vec!["no record-seal/1 seal line".to_string()],
        },
        1 => {
            let (idx, hash) = &seals[0];
            if Some(*idx) != last_nonempty {
                return SealCheck {
                    status: SealStatus::Broken,
                    seal_hash: Some(hash.clone()),
                    findings: vec![
                        "seal-not-terminal: content follows the seal line".to_string()
                    ],
                };
            }
            let computed = sha256_hex(&bytes[..spans[*idx].0]);
            if computed == *hash {
                SealCheck {
                    status: SealStatus::Present,
                    seal_hash: Some(hash.clone()),
                    findings: Vec::new(),
                }
            } else {
                SealCheck {
                    status: SealStatus::Broken,
                    seal_hash: Some(hash.clone()),
                    findings: vec![format!(
                        "seal-hash-mismatch: seal carries {hash}, body computes {computed}"
                    )],
                }
            }
        }
        n => SealCheck {
            status: SealStatus::Broken,
            seal_hash: seals.last().map(|(_, h)| h.clone()),
            findings: vec![format!("multiple-seal-lines: {n} seal lines present")],
        },
    }
}

/// Seal a body of record text (test/support helper, and the
/// deterministic inverse of [`verify_seal`]): normalise to
/// exactly one trailing newline, append the seal line.
pub fn seal_text(body: &str) -> String {
    let mut body = body.trim_end_matches('\n').to_string();
    body.push('\n');
    let hash = sha256_hex(body.as_bytes());
    format!("{body}{SEAL_PREFIX}{hash}{SEAL_SUFFIX}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_text_verifies_present() {
        let sealed = seal_text("# Record\n\nbody bytes\n");
        let check = verify_seal(sealed.as_bytes());
        assert_eq!(check.status, SealStatus::Present, "{check:?}");
    }

    #[test]
    fn tampered_body_breaks_the_seal() {
        let sealed = seal_text("# Record\n\nbody bytes\n");
        let tampered = sealed.replacen("body", "bofy", 1);
        let check = verify_seal(tampered.as_bytes());
        assert_eq!(check.status, SealStatus::Broken, "{check:?}");
    }

    #[test]
    fn unsealed_text_reads_unsealed() {
        let check = verify_seal(b"# Record\n\nno seal here\n");
        assert_eq!(check.status, SealStatus::Unsealed);
    }

    #[test]
    fn appended_content_breaks_the_seal() {
        let sealed = seal_text("# Record\n");
        let appended = format!("{sealed}extra line\n");
        let check = verify_seal(appended.as_bytes());
        assert_eq!(check.status, SealStatus::Broken, "{check:?}");
    }
}
