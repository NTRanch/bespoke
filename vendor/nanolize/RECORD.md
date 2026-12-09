# nanolize tool — build + gate RECORD

**Commission:** Owner ruling 2026-12-08 18:01 PT — "Build our own
nanolize tooling from the protocol (skill already carries it)".
NVlabs' implementation is NOT adopted; this is a clean-room build
from the protocol as the estate has practised it.
**Sources of record:** `~/workspace/nanolize-review-20261208/REVIEW.md`
(arXiv:2612.10354v1, read as paper/protocol only); the skill
`local-nanolize-run` (protocol nano-freeze/1, SKILL.md +
references/protocol.md read first); the bunker pilot
`~/workspace/nanolize-bunker-pilot-20261208/{RECORD,SPEC}.md`.
**Image-exposure declaration:** none. No images viewed.
**Flag instances:** none fired in this lane.

## What was built

`nanolize` — a zero-dependency Rust CLI (stdlib only: own SHA-256
and JSON, so it builds offline anywhere cargo exists), Tiger Style
(bounded work, explicit contracts, fail-closed refusals), laid out
repo-ready in this directory:

- `src/main.rs` — subcommands + verify adjudication
- `src/nano.rs` — tree walking, tree hashing, token census,
  capability files, the unittest suite runner + output parser
- `src/json.rs` — minimal JSON value/parser/deterministic writer
  (sorted keys, 2-space indent, Python-compatible shape)
- `src/sha256.rs` — SHA-256 (FIPS 180-4)
- `tests/cli.rs` — end-to-end tests (below)
- `README.md` — the usage surface

Subcommands implement nano-freeze/1 end to end: `sizecensus`
(capability-leaf census + token accounting), `knockout` (per-leaf
fault-disable battery), `freeze` (hash-bound freeze manifest;
refuses stale knock-out reports, undetected leaves, unreadable
baselines), `verify` (sandboxed frozen-check run, verifier-owned
sentinel pair with fresh salt, tamper = INVALID, hash-bound pass
with `--validate-pass`), `report` (delivery report: verdict +
size comparison). Verdict vocabulary is the protocol's:
Succeeded / Completed with gaps / Delivered with failures /
INVALID; the top verdict renders as **Delivery: Succeeded**.

Home, as commissioned: this tree lives at
`~/workspace/nanolize-tool-20261208/` — a new qompassai repo is an
Owner act to create remotely; no remote exists, so the mirror rule
has nothing to attach to yet and **nothing was pushed**.

## Tool's own gates

- `cargo build --release` — clean (hatch and primo).
- `cargo clippy --release --all-targets` — **0 warnings**.
- `cargo fmt` — applied.
- `cargo test --release` — **17/17 pass** (8 unit + 9 end-to-end),
  split half validation / half adversarial:
  - Validation: SHA-256 known vectors (incl. the 1M-'a' FIPS case),
    JSON round-trip + sorted keys, tokenizer/parser shapes,
    sizecensus attribution (exact counts), knock-out detection
    2/2 on the fixture, freeze determinism (twin freeze manifests
    byte-identical), verify-good-candidate Succeeded + pass binding.
  - Adversarial: candidate carrying an altered frozen check →
    **INVALID** (tamper named); neutered harness (a fake runner
    reporting everything ok) → **INVALID**, caught by the must-fail
    sentinel passing; behavior-broken candidate → **Delivered with
    failures** with the failing check named; post-pass edit →
    `--validate-pass` reports **VOID**; a capability no check
    exercises → knock-out reports it undetected and freeze
    **refuses**.

## Pilot re-run gate (the decisive gate)

Run on primo, 2026-12-08 evening, in the gate seat
`~/.local/share/pax/nanolize-tool-gate-20261208/` (binary built
there from this source), under the heavy-broker cpu class lock
(declared peak 12 GiB; first launch was refused — lock held by the
/opt bunker install lane — and relaunched once free). Targets: the
pilot's own artefacts — original tree + caps file + candidate from
`~/.local/share/pax/nanolize-bunker-pilot-20261208/run/`
(base b08bdf8, candidate c7bd25d2). Every number the pilot recorded
was reproduced:

| Measure | Pilot (Python toolset) | This tool (Rust) |
|---|---|---|
| Original size | 171,042 tokens | **171,042** |
| Per-capability census | 20 leaves, e.g. artifacts 29,256, database 14,014, deployment 63 | **identical, all 20 leaves** |
| Candidate size | 62,694 tokens | **62,694** |
| Knock-out census | 20/20 detected, undetected [] | **20/20, undetected []** |
| Freeze baseline | 91 checks, 0 excluded | **91 checks, 0 excluded** |
| checks_hash | 34c4cc2b1043da314… | **34c4cc2b1043da314…** |
| capabilities_hash | f468c01032d52ebcc… | **f468c01032d52ebcc…** |
| original_tree_hash | 51b380843ec6ecae1… | **51b380843ec6ecae1…** |
| Freeze manifest hash | 5593a67933025ef1d… (bound in pilot verify-3) | **5593a67933025ef1d… — the manifest this tool emits is byte-identical to the pilot's** |
| Verify verdict | Succeeded, 93 checks run, 0 failures, 0 gaps | **Succeeded, 93 checks run, 0 failures, 0 gaps** |
| candidate_hash | 8e1da8b42606a168d… | **8e1da8b42606a168d…** |
| Sentinel pair | must-pass ok, must-fail fail | **must-pass ok, must-fail fail** (fresh salt) |
| `--validate-pass` | "pass binding intact" | **pass binding intact** |
| Delivery | Succeeded, 63.3% reduction | **Delivery: Succeeded, 171,042 → 62,694, 63.3%** |

No material divergence occurred; nothing needed
investigate-and-reproduce beyond two build-environment facts on
hatch (the sandbox sccache/Redis wrapper fails locally — bypassed
with `RUSTC_WRAPPER=`; the ephemeral clang symlinks were restored
with `~/workspace/bin/ensure-sandbox-clang`, the documented route).

## Cleanup

Gate-seat build artefacts (`src/target/` in the primo gate seat)
and the local `target/` were removed at task end; the gate
artefacts themselves (knockout.json, freeze/, verify.json,
delivery.json, size-*.json, gate.log) are kept in the primo gate
seat as evidence. The source tree here is the deliverable.

## Hand-off checklist

- Assets that must land with this: the source tree in this
  directory (Cargo.toml, Cargo.lock, src/, tests/, README.md, this
  RECORD.md) — all present.
- Not landed, by design: any git remote or push (repo creation is
  an Owner act); /opt installation (not commissioned); skill
  amendment pointing at the Rust tool (the skill's graduation rule
  speaks of two completed runs consuming the toolset — this build +
  pilot re-run is the tool's first; a skill update is a follow-on
  decision, not silently folded in).

## Addendum — 2026-12-08 evening (absorption)

The two follow-ons named above were discharged the same evening:
the tool was restructured into a library crate + thin CLI
(version 0.2.0), the pilot re-proved through both surfaces, and
the `local-nanolize-run` skill repointed at the crate + CLI — all
under the Owner's absorption ruling (2026-12-08 20:12 PT). The
"/opt installation (not commissioned)" line above is closed by
that ruling: there is no /opt home and no server surface, by
decision. Record of the lane: **ABSORPTION.md** in this directory.
