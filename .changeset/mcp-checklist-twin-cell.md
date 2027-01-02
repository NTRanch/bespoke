---
"bespoke": minor
---

Add the mcp-checklist twin cell (`mcp-checklist/`): the MCP Repo Checklist as a shared flake module for NTRanch repos — `lib.mkChecklistModule` carrying the toolchain pin, the gates, the protocol proof, the furniture generators, the conformance checks, and the MCPB bundle. Twin of the qompassai/nix cell (Owner ruling 2027-01-01, Decision 113), check for check, with the org bindings changed: cardgen binds bespoke, the org's generator of record (Decision 105), and the MCPB author default is Nice Thoughts Ranch. One named divergence: a consumer toolchain file without a `components` list defaults to none instead of failing evaluation (NTRanch toolchain files are channel-only, bespoke's included).
