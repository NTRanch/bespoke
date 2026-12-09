# Bloch memory-trim — consumer integration spec

**Status:** paper spec (2026-12-08). Bloch is mid-flight (its /opt
install is blocked on the `/opt/bloch` directory); this spec is the
integration contract for when its build resumes. It is written
against the absorption ruling (Owner, 2026-12-08 20:12 PT): the
nano-freeze/1 engine is a **library crate** (`nanolize`,
`~/workspace/nanolize-tool-20261208/`), and consumers link it.
There is no nanolize server and no nanolize service to call.

## Why bloch, why memory trees

Every lane pays the token cost of the `.ai/` lane-law trees it
must read (lane/roadmap/attempts.jsonl + memory/ — the Bloch-live
shape). Those trees only grow. Bloch is their manager of record,
so verified trimming of them is bloch's own operation.

Memory trees are the *favourable* trim target — more favourable
than skills. A skill's capability freeze is behavioural and
eval-grade; a lane-law tree's freeze suite is **mechanical**:
bloch's lane-law checks are deterministic predicates over file
presence, shape, and cross-references. A trim verified against
them carries code-grade evidence, the same grade as the bunker
pilot's.

## Integration shape

- Bloch depends on the `nanolize` crate and calls its operations
  at function grain (`nanolize::ops::{size_census, knockout,
  freeze, verify, verify_validate_pass, report}`). Until the
  `qompassai/nanolize` repo exists (creation is an Owner act), the
  dependency is a path dependency on the tree of record; the
  integration must not assume a registry or a git remote.
- **No runtime dependency on gunsmith.** Bloch and gunsmith are
  independent consumers of the same crate — the lumen/torogao
  shared-core pattern: the mechanism is shared, neither consumer
  is the other's dependency, and neither's artefacts flow through
  the other.
- Bloch's own census remains the reporting surface: trim state is
  a census fact, reported by bloch, not by the crate.

## The operation: `memory-trim`

For one `.ai/` tree (or one named subtree/file set within it):

1. **Census.** `ops::size_census` over the tree with a
   capabilities file bloch maintains per tree shape. Leaves are
   the tree's capability units — e.g. per-file leaves for the
   memory files, per-section leaves where a file's sections are
   independently load-bearing. The census is the selection
   artefact: what may be trimmed is chosen on it, by the Owner or
   under the lane's standing authority, never by the trimmer.
2. **Knock-out.** `ops::knockout`: each leaf is fault-disabled
   (remove/rename in an isolated copy) and bloch's lane-law check
   battery runs. A leaf the battery cannot see die is
   **undetected** — see the fail-closed rule below.
3. **Freeze.** `ops::freeze` snapshots the lane-law check battery
   under verifier control: per-file hashes, baseline from repeated
   runs on the untrimmed tree, exclusions named (a check that does
   not pass on the original is excluded and named, never silently
   dropped). The freeze suite is bloch's own battery, by name:
   tree-shape checks (required files present, attempts.jsonl
   well-formed), decision-record integrity, cross-reference
   resolution (every referenced record exists), and the census
   reconciliation of the tree's file set.
4. **Trim.** The rewrite itself is author work under the
   protocol's blindness discipline (author blind to the frozen
   checks; failure feedback is summaries only). Bloch orchestrates
   and records; it does not author.
5. **Verify.** `ops::verify` against the frozen battery, sentinel
   pair injected by the crate as always. The verdict and the
   candidate hash are recorded in bloch's census for that tree;
   `ops::verify_validate_pass` re-binds the verdict to the tree
   whenever the tree is next read for a consequential purpose.
6. **Report.** `ops::report` gives the delivery artefact (verdict
   + token comparison) that bloch files with the tree's records.

## Fail-closed rules (inherited from the crate, not re-implemented)

- Freeze refuses an undetected leaf: if the lane-law battery
  cannot see a capability die, the battery is strengthened first
  or the leaf is whitelisted out of scope — the trim does not
  proceed on a blind suite (skill R-5, applied to memory).
- A candidate carrying altered frozen check files is INVALID
  (tamper), never a failure verdict.
- A missing or misbehaving sentinel pair is INVALID: the run's
  evidence is void and is re-run before any verdict rests on it.
- Any post-pass edit to the trimmed tree voids the pass; the
  census must show the void, not the stale verdict.

## Bloch separation

Bloch's trim artefacts (capabilities files, knock-out reports,
freeze manifests, eval/check suites, trimmed trees) are bloch's
own, held with the trees they describe. Nothing here crosses to
gunsmith or bespoke: the shared element with every other
consumer is the crate and the protocol, never an artefact.

## Acceptance sketch (for bloch's build record, when commissioned)

One production `.ai/` tree carried end to end — census, knock-out
with zero undetected leaves, freeze, trim, verify **Succeeded**,
the verdict and candidate hash visible in bloch's census output —
is the demonstration that memory-trim works. Until that lands,
this spec is paper only and bloch's record must say so.
