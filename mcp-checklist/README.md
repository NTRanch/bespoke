# mcp-checklist — the MCP Repo Checklist as a shared flake module

The fleet-standard flake module for MCP server repos, adopted by Owner
ruling 2027-01-01 after a head-to-head trial (spina vs qudit; trial
record in the checklist-flake programme files). It carries the
contained halves of the MCP Repo Checklist: the pinned toolchain and
its gates, the protocol proof, the furniture generators, the
conformance checks, and the MCPB bundle. Its discipline is the
determination's: *the flake owns the tools, the canonical texts, and
the proofs; the repo owns the files.* The module never places a file
in a working tree and never reads one at evaluation time.

This is the **NTRanch twin** of the cell homed at `qompassai/nix`
(landed 2027-01-01), built under Owner ruling 2027-01-01
(Decision 113): the same module, check for check, with the org
bindings changed. Home: `NTRanch/bespoke` — the org's tooling home of
record. No NTRanch repo plays the shared-nix-monorepo role the
qompassai cell found in qompassai/nix (census of record in the
fleet-disposition walk, Decision 113: no NTRanch tree carries the
monorepo markers and no NTRanch flake consumes a cross-repo `?dir=`
input), so the twin follows the same standalone sub-flake shape
beside bespoke's own tree, and its cardgen measurement app binds
**bespoke** — the org's card generator of record (Decision 105) —
not gunsmith.

## Consumption

```nix
inputs = {
  nixpkgs.url = "github:NixOS/nixpkgs/7a0f122f5090cf4c2ade2a13a0e229d4e19ba71f";
  checklist = {
    url = "github:NTRanch/bespoke?dir=mcp-checklist";
    inputs.nixpkgs.follows = "nixpkgs";
  };
};

outputs = { self, nixpkgs, checklist, ... }:
  let
    system = "x86_64-linux";
    pkgs = nixpkgs.legacyPackages.${system};
    cl = checklist.lib.mkChecklistModule {
      inherit pkgs;
      src = self;
      licenseSpdx = "Apache-2.0";
      licenseCopyright = "Copyright 2026 Nice Thoughts Ranch";
      # bindings below are per-repo; shown with boudoir's values
      serveArg = null; # boudoir is a no-verb server
      appsUri = "ui://boudoir/catalogue-browser";
      probeTool = "catalogue_list";
      cardVerbs = null; # boudoir carries no in-tree generator
    };
  in {
    packages.${system} = cl.packages;
    checks.${system} = cl.checks // { inherit devShell; };
    apps.${system} = cl.apps;
    formatter.${system} = cl.formatter;
    devShells.${system}.default = devShell; # the repo's own (bacon) shell
  };
```

That is the whole per-repo residue: the bindings, plus the repo's own
devShell. Everything else — the module's ~870 lines of flake and
Python — lives here, once.

## Bindings

| Binding | Default | Meaning |
|---|---|---|
| `pkgs` | required | The consumer's nixpkgs package set. |
| `src` | required | The consumer flake's `self` (its source snapshot). |
| `licenseSpdx` | required | SPDX id of the repo's LICENSE text (e.g. `"Apache-2.0"`). |
| `licenseCopyright` | required | The copyright line substituted into the canonical licence text. |
| `manifestPath` | `"Cargo.toml"` | The package manifest to read crate facts from. For a workspace repo, the server member's manifest (e.g. `"crates/qudit-mcp/Cargo.toml"`); builds are then scoped with `-p <crate>`. |
| `serveArg` | `"mcp"` | The argv[1] that starts the stdio server; also the MCPB entry args. `null` for a no-verb server: the proof launches it with the argument omitted and the MCPB args are `[ ]`. |
| `appsUri` | `null` | The server's `ui://` Apps resource. `null` skips the surface assertions in the protocol proof. |
| `probeTool` | `null` | A read-only tool whose text result the proof compares byte-for-byte across sessions. `null` skips that comparison. |
| `proofEnv` | `{ }` | Environment variables exported for the two proof checks (name → value), for servers that find their runtime data through the environment. |
| `proofFixtures` | `{ }` | Paths staged into the proof checks' working directory before the server launches: destination → path in the consumer's tree (e.g. `{ "catalog" = "catalog"; }` for a server that loads `./catalog` at startup). |
| `cardVerbs` | `{ card = "card"; serverJson = "server-json"; }` | The in-tree generator's CLI verbs. `null` where the repo carries no in-tree generator: the `furnitureGen` check and the `cardgen` app are then omitted. |
| `mcpbAuthor` | `"Nice Thoughts Ranch"` | Author name written into the MCPB manifest. |
| `extraCraneArgs` | `{ }` | Extra attributes merged into the crane build arguments. |

## What a consumer gets

- `packages.default` — the server, built by crane; `packages.mcpb` —
  the unsigned .mcpb bundle (manifest generated from server.json +
  the manifest).
- `checks` — toolchainPin, fmt, clippy (−D warnings), unitTests,
  protocolProof, instructionsLimits, slotGate, gitignoreCoverage,
  cargoConformance, cardJoin, citationZenodo, gitattributes, license,
  and furnitureGen (where `cardVerbs` is set). Merge the repo's own
  devShell in as the fifteenth check, as the trial form did.
- `apps` — slotsync and clientconfig generators; cardgen where
  `cardVerbs` is set.
- `formatter` — nixfmt + cargo fmt on the module toolchain.

## Build form (the cold-cost cure)

The dependency tree is compiled **once**: crane's `buildDepsOnly`
produces `cargoArtifacts`, and the package, clippy, and test
derivations all reuse it (the estate's crane form, as in broadside).
The trial's pasted form compiled the same tree three times in three
sandboxes (~323 s cold on spina); the shared form's measured figures
are in the build-out record.

## Named exceptions and limits

- **Part 3's agent-card half is a measurement app, never a gate**
  (adoption exception, 2027-01-01). Two card generators exist
  (in-tree and bespoke) and produce different cards; bespoke is this
  org's named generator of record (Decision 105), and `cardgen` only
  exposes the divergence. The server.json half round-trips exactly
  and gates via `furnitureGen` where an in-tree generator exists.
- **The canonical `.gitattributes` text** carried here
  (`gitattributes.txt`) is the fleet canonical text, ratified by
  Owner ruling 2027-01-01 (Decision 107) — byte-identical to the
  qompassai cell's copy; it is org-neutral.
- **The licence byte-identity check carries the Apache-2.0 canonical
  text** (hash-pinned input, copyright line substituted). A repo
  under another licence gets the license-join checks but needs its
  canonical text added here first.
- The toolchain is single-sourced from the consumer's
  `rust-toolchain.toml` via rust-overlay, as trialled; the
  toolchainPin check asserts the pinned nightly, as trialled.
  **Twin divergence, named:** NTRanch toolchain files are
  channel-only (bespoke's own included), so where a consumer's
  toolchain file names no `components`, the twin defaults the list
  to none instead of failing evaluation; consumers that declare
  components are unaffected. The qompassai cell is unchanged.
