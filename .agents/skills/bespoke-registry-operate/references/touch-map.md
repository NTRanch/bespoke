# Touch map — bespoke-registry-operate

What this skill touches across the estate, extracted from the
bundle's own text. Paths use $-variable form wherever a variable
form exists (path-variable convention, 2026-12-20) and are
machine-named (hatch / primo) where a concrete path remains.

mcp_servers:
  - none named in the bundle text
mcp_tools:
  - none named in the bundle text
binaries:
  - bespoke
  - git
  - pass
paths_read:
  - $HOME/.GH/NTRanch/boudoir (machine: hatch or primo (mirror trees exist on both))
  - $HOME/workspace/avatar-transfer-adapters-20261219/bespoke.md (machine: hatch or primo (mirror trees exist on both))
  - $HOME/workspace/bin/lane-close-check (machine: hatch or primo (mirror trees exist on both))
  - $HOME/workspace/bin/primo-ssh (machine: hatch or primo (mirror trees exist on both))
  - /opt/bespoke/specs/ (machine: primo)
paths_written:
  - $HOME/.GH/NTRanch/bespoke (machine: hatch or primo (mirror trees exist on both))
  - $HOME/workspace/modification-app-pipeline-20261217/RECORD-CURE-BESPOKE.md (machine: hatch or primo (mirror trees exist on both))
  - /opt/bespoke (machine: primo)
  - /opt/bespoke/bin/bespoke (machine: primo)
  - /opt/bespoke/specs/server.json (machine: primo)
processes_services:
  - none named in the bundle text
sibling_skills:
  - gunsmith-registry-operate (SK-0451)
external_services:
  - none named in the bundle text

provenance:
  generated_from: bundle text (text-extracted)
  sources: SKILL.md, references/beyond-registry-probe-20261220.md, references/live-census-20261219.md, skill-card.md
  date: 2026-12-20
  verification: pending batch spot-verification

provisioning:
  generated: 2026-12-20, skill-flakes tranche, from this map's binaries field
  flake: flake.nix + flake.lock in the bundle root
  rows:
    - binary: bespoke
      provisioned_by: mcp-server
    - binary: git
      provisioned_by: flake
      flake_attrs: git
    - binary: pass
      provisioned_by: flake
      flake_attrs: pass
