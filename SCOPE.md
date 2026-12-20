## Scope

This repo is bespoke, the estate's NSFW-side repo (NTRanch). This file and `.out-of-scope/` record which of the estate's skills belong to this side of the fleet: the NSFW skills are in scope here, the SFW skills are gunsmith's, and the two lists are kept in these documents so the split is auditable rather than remembered.

The lists in this file are derived, not asserted. The derivation rule, applied to the skill-trust registry (`fleet-skill-trust-record/registry.json`, format `skill-registry/1`, snapshot updated 2026-12-20T03:16:00Z), 622 skills:

1. A skill is **NSFW** if its registered name's top segment is `game-nsfw`.
2. A skill is **unclassified** if its name carries conflicting signals — an `nsfw` or `adult` segment under a different top segment — or if its sole subject is an NSFW-side system (torogao, boudoir, ache, ardor, mesmer, netorare, torori, bespoke) with no segment marker and no classification on its skill card. Unclassified skills are listed under Unclear and belong to neither repo's scope until the Owner rules.
3. Every other registered skill is **SFW**.

Skill cards carry no per-skill classification field, and bloch holds no per-skill label table, so the name segments of record are the classifying evidence; where they conflict or run out, rule 2 parks the skill instead of guessing.

## The bar

A skill is in scope for bespoke only if it clears **both** parts:

1. **Classified NSFW.** It classifies NSFW under the derivation rule above.
2. **Not decided out.** It does not appear in `.out-of-scope/` or in the Unclear list. Unclassified skills are not in scope by default: they wait for an Owner ruling. (Where a bespoke-side record is unclassified, bloch lane law's default — unclassified NTRanch defaults NSFW — is a sharing rule, not a classification; it does not put a skill on this list.)

## By bucket

The NSFW skills, grouped by top segment (47):

- **game-nsfw** (47): `game-nsfw-3d-author-scenes` (SK-0282), `game-nsfw-authoring-author-moondeep-animation` (SK-0283), `game-nsfw-character-bind-cup-grade` (SK-0284), `game-nsfw-character-build-fleet-parametric` (SK-0285), `game-nsfw-character-build-mature-avatars` (SK-0286), `game-nsfw-character-extract-nsfw-personality` (SK-0287), `game-nsfw-character-produce-kotama-style` (SK-0288), `game-nsfw-character-run-finish-tranche` (SK-0289), `game-nsfw-direction-reframe` (SK-0290), `game-nsfw-face-author-ahegao-scenes` (SK-0291), `game-nsfw-face-specify-nsfw-face-states` (SK-0292), `game-nsfw-grammar-author-cinematic-locked-3d` (SK-0293), `game-nsfw-grammar-author-dialogue-ensemble-scenes` (SK-0294), `game-nsfw-grammar-author-drawn-pose-cadence` (SK-0295), `game-nsfw-grammar-author-emissive-3d` (SK-0296), `game-nsfw-grammar-author-frame-exact-long-loop` (SK-0297), `game-nsfw-grammar-author-full-cadence-scenes` (SK-0298), `game-nsfw-grammar-author-held-cel-animation` (SK-0299), `game-nsfw-grammar-author-held-composition-2d` (SK-0300), `game-nsfw-grammar-author-house-style-3d-ensemble` (SK-0301), `game-nsfw-grammar-author-image-chain-sequences` (SK-0302), `game-nsfw-grammar-author-long-cycle-full-cadence` (SK-0303), `game-nsfw-grammar-author-multi-animator-3d-set` (SK-0304), `game-nsfw-grammar-author-pixel-art-micro-loops` (SK-0305), `game-nsfw-grammar-author-pixel-staging` (SK-0306), `game-nsfw-grammar-author-seamless-micro-loops` (SK-0307), `game-nsfw-grammar-author-short-cycle-vignettes` (SK-0308), `game-nsfw-grammar-author-smooth-3d-interpolation` (SK-0309), `game-nsfw-grammar-author-tweened-panel-motion` (SK-0310), `game-nsfw-grammar-author-tweened-puppet-loops` (SK-0311), `game-nsfw-grammar-author-voiced-long-form-scenes` (SK-0312), `game-nsfw-image-generate-nsfw-content` (SK-0313), `game-nsfw-image-matte-harness` (SK-0314), `game-nsfw-library-govern-opennsfw` (SK-0315), `game-nsfw-library-operate-torori-catalogue` (SK-0316), `game-nsfw-mechanism-design-audio-mechanisms` (SK-0317), `game-nsfw-music-run-demucs-oracle` (SK-0318), `game-nsfw-production-enforce-corrections` (SK-0319), `game-nsfw-scene-author-formats` (SK-0320), `game-nsfw-scene-author-nsfw-intimate-scenes` (SK-0321), `game-nsfw-scene-build-nsfw-hypnosis-scenes` (SK-0322), `game-nsfw-scene-judge-two-body` (SK-0323), `game-nsfw-scene-score-audio-renders` (SK-0324), `game-nsfw-sfx-voice-ftune` (SK-0402), `game-nsfw-voice-author-hypno-technique` (SK-0325), `game-nsfw-voice-build-voice-pipeline` (SK-0326), `game-nsfw-voice-stage-nsfw-vocalization` (SK-0327)

## Already decided

Each file in `.out-of-scope/` records one excluded class and why. Read it before proposing a change to the split:

- [`sfw-skills.md`](.out-of-scope/sfw-skills.md)

## Unclear

These skills (11) cannot be classified from the records of authority. They are in neither repo's scope until the Owner rules on each:

- `ai-mcp-mcp-skill-over-mcp-async-drive-torogao` (SK-0028) — sole subject is the NSFW-side system `torogao` but the name carries no NSFW segment marker and no card classification
- `ai-mcp-mcp-skill-over-mcp-async-enrol-boudoir-templates` (SK-0029) — sole subject is the NSFW-side system `boudoir` but the name carries no NSFW segment marker and no card classification
- `ai-mcp-mcp-skill-over-mcp-async-operate-ache` (SK-0032) — sole subject is the NSFW-side system `ache` but the name carries no NSFW segment marker and no card classification
- `ai-mcp-mcp-skill-over-mcp-async-operate-ardor` (SK-0033) — sole subject is the NSFW-side system `ardor` but the name carries no NSFW segment marker and no card classification
- `ai-mcp-mcp-skill-over-mcp-async-operate-mesmer` (SK-0038) — sole subject is the NSFW-side system `mesmer` but the name carries no NSFW segment marker and no card classification
- `ai-mcp-mcp-skill-over-mcp-async-operate-netorare` (SK-0039) — sole subject is the NSFW-side system `netorare` but the name carries no NSFW segment marker and no card classification
- `bespoke-registry-operate` (SK-0060) — sole subject is the NSFW-side system `bespoke` but the name carries no NSFW segment marker and no card classification
- `game-design-write-nsfw-dialogue` (SK-0365) — top segment is `game` but the name carries an `nsfw` segment — the records conflict
- `game-engine-operate-torogao-editor` (SK-0375) — sole subject is the NSFW-side system `torogao` but the name carries no NSFW segment marker and no card classification
- `game-mechanics-apply-adult-patterns` (SK-0390) — top segment is `game` but the name carries an `adult` segment — the records do not settle whether the content is NSFW-class
- `game-mechanics-rebuild-nsfw-mechanics` (SK-0392) — top segment is `game` but the name carries an `nsfw` segment — the records conflict
