# nanolize — nano-freeze/1 verifier toolset

A Rust library crate with a thin CLI implementing the estate's
**nano-freeze/1** protocol end to
end: freeze a check suite on an original tree under verifier control,
prove the suite can see every selected capability die (knock-out
census), then verify a from-scratch candidate against the frozen
checks with a verifier-owned sentinel pair, and deliver a hash-bound
verdict with token-size accounting.

Clean-room build (Owner ruling 2026-12-08): written from the protocol
as the estate has practised it — the `local-nanolize-run` skill
(protocol nano-freeze/1) and the bunker pilot record. NVlabs'
implementation was not consulted or copied; the paper is Chen, Mao,
Ge, Ren et al., "nanolize Code with Agents", arXiv:2612.10354v1
(Apache-2.0).

Zero dependencies: stdlib-only Rust (own SHA-256 and JSON), so the
tool builds offline anywhere `cargo` exists.

## Usage

```
nanolize sizecensus --repo DIR --capabilities FILE --out REPORT.json [--checks-dir checks]
nanolize knockout   --repo DIR --capabilities FILE --out REPORT.json [--checks-dir checks]
nanolize freeze     --repo DIR --capabilities FILE --knockout-report FILE --out FREEZE_DIR [--runs 2]
nanolize verify     --freeze FREEZE_DIR --candidate DIR --out REPORT.json [--runner-cmd CMD]
nanolize verify     --validate-pass REPORT.json --candidate DIR
nanolize report     --original DIR --candidate DIR --capabilities FILE --verify-report FILE --out REPORT.json
```

Common options: `--python PATH` (default `python3`), `--timeout
SECONDS` (default 600, per suite run).

Dual surface, per estate doctrine:

- **By hand:** the subcommands above, with one-line human summaries
  on stdout and fail-closed refusals on stderr.
- **By code:** the same five operations at function grain —
  `nanolize::ops::{size_census, knockout, freeze, verify,
  verify_validate_pass, report}` — returning the report value, a
  summary, and the protocol exit code; this is the surface fleet
  consumers (gunsmith/bespoke trim tools, bloch memory-trim) link.
  Every artefact is deterministic JSON with sorted keys
  (`nano-sizecensus/1`, `nano-knockout/1`, `nano-freeze/1`,
  `nano-verify/1`, `nano-delivery/1`); verdicts map to exit codes —
  verify: 0 Succeeded, 3 Completed with gaps, 4 Delivered with
  failures, 5 INVALID; freeze refusal: 1; a voided pass: 1.

## Protocol semantics (identical to the practised toolset)

- **Check-suite contract:** the target tree carries a checks
  directory (default `checks/`) of Python `unittest` files; the code
  under test is importable from the tree root. The runner is
  `python -m unittest discover -s <checks> -t . -v`. A run whose
  parsed test count disagrees with the runner's own "Ran N" count is
  a harness failure, never a pass.
- **Token census:** one deterministic tokeniser (identifiers,
  numbers, single punctuation) over source+config files; check files
  and whitelisted files excluded. The same measure counts both trees.
- **Knock-out:** each capability leaf is disabled (remove/rename its
  paths) in an isolated copy of the original and the suite rerun; a
  leaf the suite cannot see die is UNDETECTED and blocks the freeze.
- **Freeze:** refuses a stale knock-out report (capabilities or
  checks hash mismatch), an undetected leaf, or an unreadable
  baseline. Checks that do not pass every baseline run are excluded
  *by name* in the manifest — they become delivery gaps, never
  silent absences. The manifest binds check-file hashes, the
  baseline, capability/census hashes, whitelist hashes, and the
  original tree hash.
- **Verify:** the candidate is copied to a sandbox; any
  candidate-carried checks are replaced by the frozen copies; a
  candidate carrying *altered* frozen check files is INVALID
  (tamper). The verifier injects the sentinel pair (one must-pass,
  one must-fail, fresh salt per run): a must-fail that passes, a
  must-pass that fails, or a missing sentinel makes the run INVALID —
  the harness demonstrably did not execute what it claims. Failure
  feedback is summaries only (check id, status, exception line),
  never check code.
- **Hash-bound pass:** the verdict binds to the candidate's content
  hash; `--validate-pass` recomputes it — any post-pass edit reports
  VOID and the candidate must be re-verified in full.
- **Delivery statuses:** `Succeeded` / `Completed with gaps` /
  `Delivered with failures` / `INVALID` (estate addition), recorded
  in the delivery report alongside the size comparison.

## Layout

```
Cargo.toml
src/lib.rs     the library crate (modules below)
src/ops.rs     the five operations at function grain + outcome/error types
src/nano.rs    tree walking, hashing, census, suite runner + parser
src/json.rs    minimal JSON value/parser/deterministic writer
src/sha256.rs  SHA-256 (FIPS 180-4)
src/main.rs    the CLI: a thin bin over src/ops.rs
tests/cli.rs   CLI end-to-end tests: half validation, half adversarial
tests/api.rs   library-API tests: pipeline at function grain + adversarial
examples/pilot_reproof.rs  the bunker-pilot re-proof driven via the API
RECORD.md      build + gate record (2026-12-08)
ABSORPTION.md  library-packaging record (2026-12-08): the crate is the
               consumer surface; no server, no /opt home
BLOCH-TRIM-SPEC.md  bloch's crate-integration spec (memory-trim)
```

## Tests

`cargo test --release` — 19 tests: SHA-256 known vectors, JSON
round-trip, tokenizer/parser shapes, plus end-to-end fixtures:
census attribution, knock-out detection, freeze determinism
(byte-identical twin manifests), verify + pass binding — and the
adversarial half: tampered frozen check → INVALID, neutered harness
(fake runner) → INVALID via the must-fail sentinel, broken candidate
→ Delivered with failures, post-pass edit → VOID, blind suite →
freeze refusal. The API tests drive the same fixtures through
`nanolize::ops` without a CLI process.
