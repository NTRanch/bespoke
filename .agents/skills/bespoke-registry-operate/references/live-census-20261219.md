# Live census — bespoke (GQ-05 refresh, 2026-12-19)

Read-only probes via primo-ssh against live artefacts;
no binary invoked, no service started.

## Mirror tree — primo `~/.GH/NTRanch/bespoke`

- Checkout: branch `pax/agents-tier-flip-20261211`, staged
  modification to `.well-known/agent-card.json`; checkout
  Cargo.toml version 0.2.0 (stale — predates registry work).
- main @ `6c54f26` (2026-12-19, merge of
  pax/twin-registry-workflow-20261218); main Cargo.toml
  version **0.10.0**; main `.well-known/agent-card.json`
  version 0.10.0, generator "bespoke 0.10.0".
- Cure branch `pax/bespoke-twin-cure-20261217` @ ebe1e64:
  `git merge-base --is-ancestor ebe1e64 main` = YES.
- Scope branch `pax/scope-docs-20261219` @ `1a6e4f6a`
  (SCOPE.md + .out-of-scope/, pushed, unlanded); its
  SCOPE.md derivation snapshot: skill-trust registry
  updated 2026-12-20T03:16:00Z, **622 skills**.

## Installed — primo `/opt/bespoke`

- `bin/bespoke` built 2026-12-18 20:28 PT, sha256
  `82f0e6a92d01f14ac1f95b6de9aa9af7acb36ad0bc12f33865db115524b6cf7a`;
  backups beside it incl. `bespoke.bak-20261217-pre-cures`,
  `bespoke.bak-20261218-pre-xdg-conformance`.
- `specs/server.json`: name `io.github.NTRanch/bespoke`,
  version **0.10.0**, generator "bespoke 0.10.0",
  sourceCommit `29c58a1`, date 2026-12-18.
- `specs/agent-card.json`: version 0.10.0, same
  generatedFrom; **20 tools** listed (see SKILL.md
  Live state section).

## Skill-trust registry (hatch, live)

- `skill-trust.py registry check`: 0 problems.
- This skill: **SK-0060** bespoke-registry-operate.
- Live registry size at refresh: **635** entries
  (distinct from the 622-skill SCOPE snapshot above).

## lane-close-check observations (hatch, live)

- `~/workspace/bin/lane-close-check` still passes
  `--data-dir` (no `--state-dir` translation) and passes
  no peer store; bespoke main's CLI still expects
  `--state-dir`. Both named observations in SKILL.md
  still stand.
