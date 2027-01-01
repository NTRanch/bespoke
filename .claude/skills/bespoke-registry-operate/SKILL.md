---
name: bespoke-registry-operate
description: >-
  Operate bespoke, the NSFW artefact-registry twin (gunsmith is the SFW
  twin): register artefact cards, file task contracts, submit gate receipts,
  and read task-run verdicts — with the cured run semantics of 2026-12-17:
  the 262,144-file manifest bound, self-excluded receipt binding for records
  inside an output root (the binding_manifest_digest), the contract-time
  parent baseline for the emitted-child scan, per-output registry assignment
  with peer-store joins, the producer-resolution order, and the receipt
  envelope stated in the twin's own errors. Use when a lane registers
  outputs with bespoke, when task-run blocks on an unregistered emitted
  child, a partial manifest, a wrong producer, or an unbinding receipt, or
  when a receipt is refused. Trigger keywords: bespoke, artifact-register,
  artifact-gates, task-contract, task-run, binding_manifest_digest, parent
  baseline, emitted child, peer_store_dir, receipt envelope,
  lane-close-check, skill-verify. Do not use as a general file registry or
  for SFW surfaces.
metadata:
  origin_lane: bespoke-twin-cure-20261217
  content_label: nsfw
allowed-tools: Read Bash
compatibility: >-
  Requires primo with the bespoke install of record under /opt/bespoke and the primo mirror ~/.GH/NTRanch/bespoke; card acts additionally require the gunsmith route of record.
---

# Bespoke — the NSFW registry twin, as cured

Sources of record: primo `~/.GH/NTRanch/bespoke` (mirror;
main is the source of record — the mirror's checked-out
branch, pax/agents-tier-flip-20261211, predates the
registry work, so inspect `main`, never the checkout);
the cure record, hatch
`~/workspace/modification-app-pipeline-20261217/RECORD-CURE-BESPOKE.md`.
The cure branch `pax/bespoke-twin-cure-20261217` @ ebe1e64
is LANDED: verified 2026-12-19, ebe1e64 is an ancestor of
main @ `6c54f26` (2026-12-19, twin-registry-workflow
merge). The gunsmith twin's skill is
`gunsmith-registry-operate`; where the twins' cured
semantics differ, this skill says so.

## Live state (verified 2026-12-19, GQ-05 refresh)

- Version **0.10.0** on every live surface: main's
  Cargo.toml, main's `.well-known/agent-card.json`, and
  the installed primo `/opt/bespoke/specs/server.json` +
  `agent-card.json` (generator "bespoke 0.10.0",
  sourceCommit `29c58a1`, generated 2026-12-18). The
  mirror CHECKOUT's Cargo.toml reads 0.2.0 — that is the
  stale checkout, not the system.
- Install of record: primo `/opt/bespoke/bin/bespoke`
  (built 2026-12-18 20:28 PT, sha256 `82f0e6a9…`;
  `bespoke.bak-20261217-pre-cures` and later backups stand
  beside it). The deployed card lists **20 tools**,
  including the registry surface this skill covers
  (artifact_register, artifact_gate_status,
  artifact_reconcile, task_contract_check, task_run_check)
  and the card/skill-manager surface (fleet_census,
  card_verify, card_regenerate, skill_census, skill_verify,
  drift_report, catalogue_*, skill_trim, tree_trim,
  adapt_verify, xdg_conformance_check,
  extension_conformance_check, artifact_card_verify).
- Registry identity: this skill is **SK-0060** in the
  skill-trust registry (hatch `skill-trust.py registry
  check` clean, 2026-12-19). Counts by snapshot: the live
  hatch registry holds **635** entries at this refresh;
  the SCOPE.md derivation on branch
  `pax/scope-docs-20261219` @ `1a6e4f6a` (pushed,
  unlanded) describes an earlier snapshot of **622**
  skills (registry updated 2026-12-20T03:16:00Z). Do not
  mix the two snapshots' counts.

## Manifest bound (cured 2026-12-17)

A content manifest covers at most **262,144 files**
(2^18); one file is hashed at most 32,000,000 bytes.
Exceeding either makes the manifest PARTIAL, and a
partial manifest never admits. The bound counts files
only (directories and `.git` children never spend it)
and is a runaway guard, not a ration — the estate's
largest documented output at the cure was 7,001 files.
Pre-cure the bound was 4,096 and parked lane A's texture
output at partial forever. Note: `collect_files`
silently skips entries it cannot stat or read, so a
manifest can be complete over fewer files than the tree
holds if permissions are broken — a missing file in a
card's children is a permissions question first.

## Receipt binding — two forms (cured 2026-12-17)

A gate receipt's evidence record must (a) verify under
record-seal/1 and (b) bind the artefact: name its id and
carry the manifest digest the receipt attests.

- **Plain form** — the record lives OUTSIDE the artefact
  root and carries the full manifest digest (the
  register response's `manifest_digest`).
- **Self-excluded form** — the record lives INSIDE the
  root (a lane record evidencing its own task_run
  output). It carries the digest of the root EXCLUDING
  the record file: the only digest it can state
  truthfully, since any digest over its own final bytes
  is falsified by the stating. Register with
  `binding_record: <path inside the root>` and the
  register response returns `binding_manifest_digest`
  (plus `binding_manifest_partial`; null when the path
  is not inside the root). Write that digest into the
  record, seal it, re-register to refresh the card, and
  submit receipts naming the record as `record_path`.
  The digest is stable under any later edit of the
  record itself; the record's own bytes stay bound by
  its record-seal, and every other file by the digest.

Pre-cure only the plain form existed, and lanes closed
through separate BINDING documents outside the root for
exactly this reason (BINDING-F.md is the specimen).

## The receipt envelope (cured 2026-12-17)

A receipt is ONE JSON object. Via the CLI
(`artifact-gates <id> --receipt FILE`) it is the whole
file; on the ops surface it is the value of the `submit`
key. Do not wrap it in a further `submit` key — bespoke
refuses that shape and its error restates the envelope.
The gunsmith twin does the same: a wrapped receipt is
REFUSED, not unwrapped, on both twins (lockstep ruling,
gunsmith-scan-port-20261217, adopting refuse-and-teach
over gunsmith's earlier silent unwrap). An earlier
version of this skill claimed gunsmith unwraps one
level; that claim was struck 2026-12-19 (L09 grill).

Fields the registry reads:

- `gate` (string, required) — one of the artefact
  class's required gates; `artifact-gates <id>` with no
  receipt lists them for a card.
- `result` (string, required) — `"pass"` for the gate
  to count; any other value records a fail.
- `manifest_digest` (string, required) — from the
  register response (see binding above).
- `toolchain_digest` (string, required) — the card's
  toolchain digest from the register response.
- `record_path` (string, required) — the sealed,
  binding evidence record.
- `examined` (integer) + `target_nonempty` (boolean) —
  census-class gates only.

Any other fields are stored with the receipt and not
read. Submission REFUSES, with the expected value named,
a receipt missing `result` or missing/mismatching
`toolchain_digest`: pre-cure such a receipt was stored
and could only read as a fail or as stale (lane C burned
three shape rounds and one toolchain-stale round
learning this). The full envelope text is
`registry::receipt_envelope_help`, carried by every
submit error and by the CLI usage on gates failures.

## Producer resolution (cured 2026-12-17)

`artifact-register` resolves the stored card's producer
in this order: (1) the flat `producer_identity` /
`producer_revision` args, when either is present
(lane-close-check's shape; keeps precedence); (2) a
nested `producer` object `{identity, revision}` — the
shape a task contract itself carries; (3) a `producer`
string `identity@revision`, split at the LAST `@` (the
gunsmith twin's rule, kept in lockstep). The resolved
values feed the card and the toolchain-digest fallback.
Pre-cure only the flat pair was read: cards filed in
either other shape stored producer `@` and task-run
failed the join as "wrong producer".

## Task runs — baselines and peer joins (cured 2026-12-17)

The emitted-child clause, at its cured width (per the
sibling-scan determination, RECORD-DET-SIBLING-SCAN):
a run is charged only with a sibling that **appeared
after the contract was stored and is claimed by no card
in either registry**. At first filing, the twin stores
a parent baseline on the contract — the child-directory
names standing beside each declared output root — and
supersessions preserve the FIRST baseline. What already
stood in a shared parent (the fleet's lane-records
directory, a repo worktree's crates) never charges the
run. Residual class, accepted deliberately: a foreign
sibling created after filing, registered in neither
twin, still charges — it is indistinguishable from the
run's own unregistered emission; the charge clears the
moment its owner registers it (verdicts are derived at
every read, never stored). Legacy contracts stored
before the cure carry no baseline and keep the stricter
pre-cure scan. `artifact_reconcile`'s parent scan is a
discovery/reporting op and is deliberately unchanged.

A contract output may declare `registry: "bespoke"` or
`"gunsmith"` (anything else is refused at filing). For
a dual-registry run, pass the peer store —
`peer_store_dir` on the ops surface, `task-run <id>
--peer-store-dir D` on the CLI — and peer-assigned
outputs join class/root/producer/bounds/admission from
the peer store; peer-registered roots count as claimed
in the sibling scan. Without the peer store, a
peer-assigned output blocks with a reason naming the
assignment. Cards still live only in their own twin's
store (lane law); contract INPUTS still resolve in the
contract's own store — the peer join covers outputs.

## The close contract — two shapes, both sound

The gunsmith lane's close cure (see its skill) keeps the
lane RECORD out of the contract's outputs entirely;
lane-close-check registers it afterwards as the run's
record artefact. Bespoke additionally supports the
older shape — the record AS a declared task_run output
inside its own root — through the self-excluded binding
above. Either closes; do not mix them in one contract,
and do not resurrect the pre-cure third shape (record
declared as an output but evidenced by an external
binding document) except when closing a legacy contract
that already carries it.

## Named observations (not cured here)

Both re-verified still standing 2026-12-19 (GQ-05
refresh): hatch `~/workspace/bin/lane-close-check` still
passes `--data-dir` and still passes no peer store;
bespoke main's CLI still expects `--state-dir`.

- lane-close-check passes `--data-dir` to the twin; the
  twin CLI's flag is `--state-dir` (or BESPOKE_STATE_DIR).
  Until the consolidation step aligns them, drive the
  checker through a `--twin-bin` wrapper translating
  `--data-dir D` → `--state-dir D`.
- lane-close-check does not yet pass a peer store, so a
  dual-registry close through the checker alone still
  cannot join; run `task-run --peer-store-dir` directly
  for such runs until the follow-on lands.

## Beyond the registry — bespoke as fleet skill/agent-card manager (probed 2026-12-20)

The registry surface above is five subcommands of a
25-subcommand binary. The rest is bespoke's core job as
the NTRanch fleet skill/agent-card manager. Surface
probed firsthand 2026-12-20 via primo-ssh against primo
`/opt/bespoke/bin/bespoke` (usage line, plus the
read-only `census`, `drift`, `skills`, `events`,
`catalogue` and `skills-list` probes); full probe record
in `references/beyond-registry-probe-20261220.md`. The
binaries refuse `--version`; `--help` is likewise an
unknown command and prints the usage line.

Global flags (bespoke's own spellings — note
`--state-dir`, not gunsmith's `--data-dir`):
`--opt-root D`, `--roster F`, `--skills-root D`,
`--trim-root D`, `--mirror-root D`, `--state-dir D`,
`--catalogue-root D`. `serve` and `tui` are the server
and interactive modes; neither is a probe.

### The card workflow: census → verify → regenerate → drift

1. ** `bespoke census` (read-only).** One JSON object:
   `member_count`, `card_states` (`present` /
   `stale-suspect` / `missing`), `colocated_count`, and
   per member: `bins`, the card's `declared_tools`,
   `interface`, `version`, `state` and `reasons`,
   `server_json` (name/present/version),
   `roster_commit` / `roster_note` / `roster_source`,
   `install_state` and `colocated`. The 2026-12-20 probe
   returned 12 members: 5 present, 7 stale-suspect, with
   reasons such as "card is older than the newest binary
   in bin/". Census is an observation, not a verdict to
   act on wholesale — it names WHICH members to verify.
2. **`bespoke verify <member>` (check only).** Verifies
   one named member's card. With no member it refuses:
   "verify needs a member name", followed by the usage
   line. Verify the stale-suspect members census named,
   one at a time; do not verify the whole roster blind.
3. **`bespoke regenerate <member>` (STATE-CHANGING).**
   Regenerates one named member's card. Run it only for
   a member verify has shown stale, only under a named
   authorisation for that member, and re-run `verify`
   and `census` afterwards to confirm the state moved.
   Never regenerate every stale-suspect member as a
   blanket cure — census reasons are suspects, not
   proven defects.
4. **`bespoke drift [--live]` (read-only).** One JSON
   object with `by_kind` counts and per-entry
   `{kind, member, detail}`. Kinds seen live:
   `card-stale`, `repo-tier` (e.g. ".ai/ missing in
   mirror", "AGENTS.md missing in mirror") and `skill`.
   The 2026-12-20 probe: card-stale 7, repo-tier 14,
   skill 25. Plain `drift` reads recorded state;
   `--live` re-derives it. Drift is the re-check after
   a regenerate, and the standing list between censuses.

Related card checks: `bespoke artifact-verify <id>`
verifies one registered artefact card (distinct from
`verify <member>`, which is about fleet members), and
`bespoke registry-verify <root> [--format F]
[--skill-files DIR]` verifies a whole registry root.

### The skill-manager surface

- `bespoke skills` (read-only): the skill census —
  `skill_count`, `malformed_count`, `adapt_scope`
  ("nsfw" on this twin) and per skill: `name`, `home`,
  `path`, `format_ok`, `issues`, its `evals` block
  (present/valid/case counts) and `trim_state` /
  `trim_verdict`. Probe: 645 skills, 25 malformed.
- `bespoke skill-verify <skill>`: verify one skill.
- `bespoke adapt-verify <skill> [--record FILE
  --source-key KEY]`: verify a skill's adaptation
  record against its source key.
- `bespoke skills-list [--cursor C]` /
  `bespoke skills-get <uri>`: the served-skills surface
  (SEP-2640 shape) — paged list with a `nextCursor`
  (probe: `bsk1:50`, `resultType: complete`) and
  frontmatter, then fetch one skill by URI.
- `bespoke skill-trim <skill> [--stage S] [--caps F]
  [--candidate D] [--freeze-dir D]` and
  `bespoke tree-trim <path> [--stage S] ...` are
  STATE-CHANGING trim operations: staged, capped and
  freeze-directed by their flags. Never run one as a
  probe; it needs a named authorisation naming the
  skill/path and the stage.

### Events

`bespoke events` (read-only) lists the event catalogue;
`bespoke events-poll <event-name> [--member M]
[--cursor C] [--max-events N] [--max-age-ms N]` polls
one event, poll delivery only. Two events exist:
`fleet.census.changed` (member added/removed/changed,
or a card verdict changed; payload carries `change`,
`member`, `card_state`, `fields`, `reasons`) and
`fleet.drift.transition`. Poll with a member filter and
a cursor instead of re-running a full census to watch
for change.

### Catalogue queue and enrol

`bespoke catalogue` (read-only) reports the catalogue
this twin manages — probe: root primo
`~/.GH/NTRanch/boudoir`, a `catalogue_head`, the
`change_kinds` map, enrolment counts and the enrolled
entries (id/path/sha256/status/content_label). The
`change_kinds` map is the enrolment gate contract: each
kind names the gates an enrolment of that kind must
pass — e.g. `payload-change` requires format-strict,
freeze-hash, resolve, provenance, catalogue-verify,
docs-complete and adapt-check; `docs-pack` requires
only catalogue-verify and docs-complete.

- `bespoke catalogue-queue <entry> <kind> <evidence>
  [--summary TEXT] [--proposed-ref SHA]
  [--proposed-path PATH]` (STATE-CHANGING): queue one
  entry for a change of the named kind, with evidence.
  With arguments missing it refuses naming what it
  needs ("catalogue-queue needs an entry, a change
  kind, and evidence").
- `bespoke catalogue-enrol <queue-id> <new-ref>
  --gate <gate>=<evidence> ...` (STATE-CHANGING):
  enrol a queued entry at a new ref, supplying one
  `--gate` evidence pair per gate the entry's change
  kind requires per the `catalogue` map. An enrolment
  missing a required gate's evidence is not complete —
  do not substitute a summary for gate evidence.

Read-only probes in this section: census, drift,
skills, events, catalogue, skills-list, verify-class
checks. State-changing, always named-authorisation
only: regenerate, skill-trim, tree-trim,
catalogue-queue, catalogue-enrol.

## Avatar-transfer fit: NOT-FIT (2026-12-19)

Bespoke was determined NOT-FIT as an avatar-transfer
adapter host — it holds no avatar representation (no node
tree, components, or blendshape weights) for an adapter
to bind to. Record: hatch
`~/workspace/avatar-transfer-adapters-20261219/bespoke.md`.
What would change the verdict: bespoke taking ownership
of a stored avatar corpus (GLB/VRM with the node tree
retained as data), or a rostered member whose card
surface bespoke itself manipulates as avatar documents.

## Guardrails

- **Preconditions:** the manifest bound and receipt-binding sections of this skill are read before any register or close act; the producer is resolved before a receipt is accepted.
- **Forbidden:** closing a task without a receipt in one of the two sound forms; registering an artefact whose manifest digest does not match its bytes; enrolling or serving NSFW content into any SFW surface (bloch law — nothing crosses).
- **Stop conditions:** a binding or digest check fails — stop and name the mismatch; the close does not proceed on a partial receipt.
- **Owner escalation:** a new artefact class for the registry, or a receipt form outside the two sound shapes, is the Owner's call.

## Outputs

- **Artefacts:** registry receipts in the receipt envelope of record, task-run records with their parent baselines and emitted children, and regenerated cards where the card route was commissioned.
- **Homes:** the bespoke registry of record on primo; cards land by the gunsmith card route of record, nowhere else.
- **Formats:** the receipt envelope (structured, machine-consumed) — prose-only delivery to a machine consumer is a defect, per §(h) of the grill checklist this skill was cured under.
- **Verification:** receipt binding verified at close (digest + producer + envelope completeness); card acts verified by read-back.
- **Failure output:** the binding failure or gate refusal, named with the digest or field that failed — never a close reported over a failed check.
