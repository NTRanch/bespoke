# bespoke

<a href="./LICENSE"><img src="https://img.shields.io/badge/License-Apache%202.0-blue.svg" alt="License: Apache 2.0"></a>

**Bespoke** — the NTRanch fleet skill/agent-card manager:
gunsmith's NSFW twin. It censuses the NTRanch-side members
installed under `/opt` on primo, verifies each member's agent
card against its live `tools/list`, regenerates cards from the
live surface, censuses the NSFW-side skill corpus, and carries
the `nanolize` trim surface (`skill_trim` / `tree_trim`) at
parity with gunsmith's v1.1 trim spec.

One Rust library, three faces (dual-usability):

- **MCP server** — bare `bespoke` (or `bespoke serve`): rmcp
  `=3.8.0`, modern era only (2026-07-28), twelve tools:
  `fleet_census`, `card_verify`, `card_regenerate`,
  `skill_census`, `skill_verify`, `adapt_verify`,
  `drift_report`, `skill_trim`, `tree_trim`,
  `catalogue_status`, `catalogue_queue`, `catalogue_enrol`.
- **CLI** — `bespoke census | verify <member> | regenerate
  <member> | skills | skill-verify <skill> | adapt-verify
  <skill> [--record FILE --source-key KEY] | drift [--live] |
  skill-trim <skill> [--stage S] | tree-trim <path>
  [--stage S] | catalogue | catalogue-queue <entry> <kind>
  <evidence> | catalogue-enrol <queue-id> <new-ref>
  --gate <gate>=<evidence>...`, printing the same JSON the
  tools return. CLI only: `bespoke registry-verify <root>
  [--format F] [--skill-files DIR]` checks a published
  registry file set (snapshot, member files, index, Atom
  feed) and exits 1 when they disagree.
- **TUI** — `bespoke tui`: the ratatui roll-call (Members /
  Drift / Skills, `v` verifies the selected member live).

## Scope and Bloch law

Bespoke's world is the NTRanch side only. Its roster
(`specs/bespoke-roster.md`) is its own file; its mirror root
is `~/.GH/NTRanch` only; an `/opt` directory joins the roll
only when rostered or registered under
`io.github.NTRanch/`. Its trim workspaces, freeze artefacts,
eval suites, and state live in its own state dir
(`~/.local/share/bespoke` by default). No artefact crosses
between bespoke and gunsmith in either direction; the shared
elements are the mechanism and the `nanolize` crate
(`vendor/nanolize`, a path dependency — mechanism only).

## Trim

`skill_trim` / `tree_trim` run the nano-freeze/1 pipeline in
stages — census → propose → freeze → verify — by calling
`nanolize::ops` at function grain. The freeze is fail-closed:
a capability leaf no eval detects refuses the freeze, and the
refusal is surfaced verbatim. Skill verdicts are reported in
eval-grade confidence vocabulary; a trimmed candidate edited
after its pass reports **pass-voided**, never the stale
verdict.

## Configuration

Environment: `BESPOKE_OPT_ROOT`, `BESPOKE_ROSTER`,
`BESPOKE_MIRROR_ROOT`, `BESPOKE_STATE_DIR`. Flags:
`--opt-root`, `--roster`, `--mirror-root`, `--skills-root`
(repeatable), `--state-dir`.

## Status

Development register 0.1.0. Repo home: NTRanch/bespoke
(creation is an Owner act — this tree is local only, no
push). Install home: `/opt/bespoke` (directory creation is an
Owner act; until it exists bespoke is
BUILT-AWAITING-DIRECTORY).
