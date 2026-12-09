//! nanolize — the estate's nano-freeze/1 engine as a library crate.
//!
//! Clean-room build from the protocol as the estate has practised it
//! (skill `local-nanolize-run`, protocol nano-freeze/1). The engine
//! lives here, at function grain, in [`ops`]: sizecensus, knockout,
//! freeze, verify, report — the same operations the `nanolize` CLI
//! exposes. The CLI (src/main.rs) is a thin bin over this library;
//! fleet consumers (gunsmith/bespoke skill-trim, bloch memory-trim)
//! link the crate and call the same functions. There is no server
//! surface: consumers integrate at crate grain, per the absorption
//! ruling (2026-12-08; see ABSORPTION.md).
//!
//! Artefact formats are the protocol's deterministic JSON (sorted
//! keys), produced by the in-crate [`json`] writer so a freeze
//! manifest's bytes — and therefore its hash — are a property of
//! the protocol, not of the caller.

#![forbid(unsafe_code)]

pub mod json;
pub mod nano;
pub mod ops;
pub mod sha256;
