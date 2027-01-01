# Beyond-registry probe — bespoke (2026-12-20)

Firsthand read-only probes via hatch `~/workspace/bin/primo-ssh`
against primo `/opt/bespoke/bin/bespoke`, one call per step.
No state-changing subcommand was run; no server was started.

## Usage line (via `--help`, an unknown command)

```
usage: bespoke [--opt-root D] [--roster F] [--skills-root D] [--trim-root D] [--mirror-root D] [--state-dir D] [--catalogue-root D] [serve | tui | census | verify <member> | regenerate <member> | skills | skill-verify <skill> | adapt-verify <skill> [--record FILE --source-key KEY] | artifact-register <card.json> | artifact-verify <id> | artifact-gates <id> [--receipt FILE] | artifact-reconcile [ROOT ...] | task-contract <contract.json> | task-run <task-id> [--peer-store-dir D] | skills-list [--cursor C] | skills-get <uri> | drift [--live] | events | events-poll <event-name> [--member M] [--cursor C] [--max-events N] [--max-age-ms N] | skill-trim <skill> [--stage S] [--caps F] [--candidate D] [--freeze-dir D] | tree-trim <path> [--stage S] ... | catalogue | catalogue-queue <entry> <kind> <evidence> [--summary TEXT] [--proposed-ref SHA] [--proposed-path PATH] | catalogue-enrol <queue-id> <new-ref> --gate <gate>=<evidence>... | registry-verify <root> [--format F] [--skill-files DIR]]
```

25 subcommands. Registry subset previously covered by the skill:
artifact-register, artifact-gates, artifact-reconcile, task-contract,
task-run. Beyond-registry: serve, tui, census, verify, regenerate,
skills, skill-verify, adapt-verify, artifact-verify, skills-list,
skills-get, drift, events, events-poll, skill-trim, tree-trim,
catalogue, catalogue-queue, catalogue-enrol, registry-verify.

## Read-only probe results (2026-12-20)

- `census`: member_count 12; card_states present 5, stale-suspect 7;
  colocated_count 1. Per member: bins, card declared_tools/interface/
  version/state/reasons, server_json, roster_commit/note/source,
  install_state.
- `drift`: by_kind card-stale 7, repo-tier 14, skill 25.
- `skills`: skill_count 645, malformed_count 25, adapt_scope "nsfw";
  per skill evals block and trim_state.
- `events`: fleet.census.changed, fleet.drift.transition (poll only).
- `catalogue`: catalogue_root primo `~/.GH/NTRanch/boudoir`,
  catalogue_head 4105e515…, change_kinds map (payload-change →
  format-strict/freeze-hash/resolve/provenance/catalogue-verify/
  docs-complete/adapt-check; docs-pack → catalogue-verify/docs-complete),
  enrolments count 0, enrolled entries with sha256/status.
- `skills-list`: nextCursor `bsk1:50`, resultType complete.
- `verify` (no arg): "bespoke: verify needs a member name" + usage.
- `catalogue-queue` (no args): "bespoke: catalogue-queue needs an
  entry, a change kind, and evidence" + usage.
