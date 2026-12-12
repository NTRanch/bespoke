# Capability doc — bespoke

- **Server:** bespoke 0.4.0 (`io.github.NTRanch/bespoke`)
- **Implementation:** rmcp
- **Protocol era:** 2026-07-28
- **Transport:** stdio
- **Surface of record:**
  - The installed server at `/opt/bespoke/bin/bespoke` (specs at `/opt/bespoke/specs/`; `server.json` generated 2026-12-11 by bespoke 0.4.0 from source commit `486a4b1`)
  - This repo's source at `main` tip `486a4b1`
- **Probe basis:** LIVE — a stdio probe of the installed server on 2026-12-11 (`server/discover`, `tools/list`, `prompts/list`, `resources/list`, `resources/templates/list`; list/discover calls only, no tool was called), plus source named per claim.
- **Evidence rule:** every claim below traces to that live probe or to source in this tree — file named where it matters.
- **Scope:**
  - This doc is descriptive and prescriptive only; it changes no code.
  - Bespoke is gunsmith's NTRanch twin: its surface covers the NTRanch-side `/opt` members and the NSFW-side skill corpus only. This doc describes bespoke alone — no cross-side (Qompass-side) surface is rendered or implied.

---

## Format spec — the fixed section set for every fleet capability doc

- Every fleet MCP server carries one capability doc in its repo's docs, following this exact section set, in this order:
  - **0. Header**
    - Server name, version, registry name, implementation, protocol era, transport
    - The surface of record (installed binary / card / specs) and the date of the probe the doc rests on
    - Example:
    ```markdown
    # Capability doc — bespoke

    - **Server:** bespoke 0.4.0 (`io.github.NTRanch/bespoke`)
    - **Implementation:** rmcp
    - **Protocol era:** 2026-07-28
    - **Transport:** stdio
    - **Surface of record:** the installed server at `/opt/bespoke/bin/bespoke` (probe date 2026-12-11)
    ```
  - **1. Instructions**
    - The server's `instructions` string, drafted to the surveyed pattern (see the fleet instructions survey)
    - First line ≤ 250 chars carrying the key rule (some clients show only the first 250 chars of a deferred server's first line)
    - Call rules paired with skip rules
    - Failure behaviour stated
    - Total ≤ 2,048 chars (the known client truncation ceiling)
    - The doc prints the string verbatim and its two counts
    - Example (excerpt — the string as entered, first and last lines shown):
    ```json
    "instructions": "Call bespoke for NTRanch-side fleet truth — agent cards, census, drift, and the NSFW skill corpus — and never guess a member's card state from its file alone; verify it live.\n…\nMember and skill names are exactly as fleet_census and skill_census return them. If a name does not resolve, census again; never invent or approximate a name."
    ```
  - **2. Capability declarations**
    - Field by field, alphabetical (completions, experimental, extensions, logging, prompts, resources, tools)
    - Current declaration (from a live discover/probe or the code)
    - Recommended declaration
    - The behaviour that backs it — or why it stays undeclared
    - No recommended declaration without the behaviour that backs it
    - Example (one field, entered as bespoke enters it):
    ```json
    "tools": {}
    ```
    - Example (the field's doc entry):
    ```markdown
    - **Current:** declared `{}`
    - **Recommended:** keep `{}`
    - **Why:** 11 tools served from compiled-in definitions (`tool_definitions()`, `src/server.rs`); no `listChanged` (the list cannot change within a build).
    ```
  - **3. Per-tool annotations**
    - A table over *every* tool from a live `tools/list`
    - The four hints (readOnly, destructive, idempotent, openWorld)
    - Current value (or "unset → spec default") and recommended value
    - Each justified by what the tool does in code
    - The meaning of each hint, with its spec citation
    - Example (one tool's row, and the profile it should carry):
    ```markdown
    | fleet_census | unset → F | unset → T | unset → F | unset → T | **T** | **F** | **T** | **F** | Pure read: roster + /opt layout + file-level card state. |
    ```
    ```json
    "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
    ```
  - **4. Completions candidates**
    - Which prompt arguments / resource-template variables should complete, and from which server-held set
    - If no surface exists where completions apply, the doc says so plainly, with the evidence
    - Example (the exchange a candidate would serve):
    ```json
    → { "method": "completion/complete",
        "params": {
          "ref": { "type": "ref/prompt", "name": "verify-member" },
          "argument": { "name": "member", "value": "tor" } } }

    ← { "result": { "completion": {
          "values": ["torogao", "torori"],
          "total": 2, "hasMore": false } } }
    ```
    - Example (the no-surface verdict, as this doc states it):
    ```markdown
    - **Verdict: none.** Live probes return `-32601` for `prompts/list` and `resources/templates/list`, and every resource URI is concrete — there is no argument surface a `completion/complete` handler could serve.
    ```
  - **5. Structured-output candidates**
    - Which tools should declare `outputSchema` and return `structuredContent` (schema shape sketched for the top candidates)
    - Which stay text, and why
    - Example (one candidate's declaration):
    ```json
    "outputSchema": { "type": "object", "properties": { "member": { "type": "string" }, "source_commit": { "type": "string" }, "staged_repo_card": { "type": "string" } }, "required": ["member"] }
    ```
  - **6. Gaps summary**
    - The delta between current and recommended, ordered by value
    - The implementation backlog this doc creates
    - Example (one gap entry):
    ```markdown
    - **1. No tool carries annotations.**
      - Spec defaults present bespoke's six pure reads as destructive open-world writes, indistinguishable from `card_regenerate` and `catalogue_enrol`.
      - Fix: set the §3 profiles in `tool_definitions()` (`src/server.rs`).
    ```

---

## 1. Instructions

- **Current state: present, but mis-shaped for clients.**
  - A live `server/discover` against the installed server returns an `instructions` string of **1,854 chars on ONE line** (measured from the live result).
  - In source it is the `INSTRUCTIONS` constant in `src/server.rs`, set in `get_info` (`info.instructions = Some(INSTRUCTIONS.to_string())`).
  - The content is good — it covers the census/verify/regenerate division, the trim stages, the `catalogue_*` write path, the Apps dashboard, and the Events and Skills extensions.
  - The defect is shape, not content:
    - One line means the "first line" is all 1,854 chars — a client showing only the first 250 chars of a deferred server's first line cuts it mid-sentence, inside the `fleet_census` description, before any call/skip rule or failure behaviour appears.
    - No explicit skip rule (when *not* to call bespoke — e.g. a Qompass-side member) and no named failure behaviour beyond what the tool descriptions carry.
- **Counts (draft below):** 1,483 chars total; first line 174 chars.
- **Cite:** [MCP schema — `instructions` on the discover/initialize result](https://modelcontextprotocol.io/specification/2026-07-28/schema)
- **What you enter (DRAFT ONLY — not landed in `get_info`):**

```json
"instructions": "Call bespoke for NTRanch-side fleet truth — agent cards, census, drift, and the NSFW skill corpus — and never guess a member's card state from its file alone; verify it live.\nBespoke is gunsmith's NTRanch twin. It censuses the NTRanch-side /opt members from its own roster, verifies each member's committed agent card against that member's live tools/list, regenerates cards from the live surface, and censuses and verifies the NSFW-side skill corpus.\nCall fleet_census for the roll, card_verify for one member, and drift_report for every disagreement in one list; call skill_census and skill_verify for skills. If the member, skill, or tree is not NTRanch-side, do not call bespoke at all.\nWrites are single-step, never automatic: card_regenerate rebuilds one card from the live surface and stages the repo copy without committing; catalogue_queue only queues a boudoir supersession, and catalogue_enrol alone lands it as a pin-move commit; skill_trim and tree_trim advance exactly one stage (census, propose, freeze, verify) per call.\nRead every refusal by name — BSP-CAT-INPLACE, BSP-CAT-GATE-EVIDENCE, BSP-CAT-STALE-BASE, BSP-CAT-REF-INVALID, and the freeze stage's fail-closed refusal when no eval detects a leaf — and stop: a refusal is the gate working, not an error to route around. Bespoke never runs a gate itself.\nMember and skill names are exactly as fleet_census and skill_census return them. If a name does not resolve, census again; never invent or approximate a name."
```

- **Drafting notes:**
  - The `BSP-CAT-*` codes are verbatim from the `catalogue_queue` / `catalogue_enrol` tool definitions in `src/server.rs`; the freeze refusal is described, not coded, because the trim pipeline surfaces the nanolize crate's refusal verbatim (`src/trim.rs`).
  - The draft drops the current string's Events/Skills extension paragraphs to stay inside the ceiling with the call/skip and failure rules added; the extensions remain discoverable from `capabilities` and their own methods. If extension guidance must stay in `instructions`, it displaces the second paragraph, not the rules.
- **Maintenance note:** the roster is bespoke's own (`specs/bespoke-roster.md`); when a member joins or leaves the NTRanch roll, no wording in this string changes — it names no member.

## 2. Capability declarations

- **Source:** the live `server/discover` result (installed server, 2026-12-11).
- **Current declarations, as returned:**

```json
"capabilities": {
  "extensions": {
    "io.modelcontextprotocol/events": {},
    "io.modelcontextprotocol/skills": {},
    "io.modelcontextprotocol/ui": { "mimeTypes": ["text/html;profile=mcp-app"] }
  },
  "resources": {},
  "tools": {}
}
```

- **Net:**
  - The declared set is honest and fully backed (see extensions below).
  - Two probe-surface defects sit beside it, not inside it: `prompts/list` and `resources/templates/list` answer `-32601` instead of empty lists (gap 4, §6).

### completions

- **Current:** undeclared
- **Recommended:** stay undeclared
- **Why:**
  - No surface exists for completions to attach to: live `prompts/list` and `resources/templates/list` return `-32601` (no prompts, no templates), and every resource URI is concrete (see §4).
  - Declaring it would promise a handler with nothing to complete.
- **Cite:** [MCP — Completion](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/completion)
- **What you enter** (only if a surface existed — bespoke enters nothing):

```json
"completions": {}
```

### experimental

- **Current:** undeclared
- **Recommended:** stay undeclared
- **Why:**
  - The server offers no experimental, non-standard capability of its own.
  - Its non-core surfaces are the three declared extensions, each a named MCP extension, not `experimental` entries.
- **Cite:** [MCP schema — `experimental` capability map](https://modelcontextprotocol.io/specification/2026-07-28/schema)
- **What you enter** (bespoke enters nothing):

```json
"experimental": {}
```

### extensions

- **Current:** `io.modelcontextprotocol/events: {}`, `io.modelcontextprotocol/skills: {}`, `io.modelcontextprotocol/ui: { "mimeTypes": ["text/html;profile=mcp-app"] }`
- **Recommended:** keep, unchanged
- **Why:**
  - All three are backed in code (`get_info`, `src/server.rs`) and verified live:
    - **ui** — `src/app.rs` serves the census dashboard as the `ui://bespoke/census-dashboard` resource (present in live `resources/list`), and `fleet_census` carries the `_meta.ui.resourceUri` link.
    - **events** — poll mode only: `events/list` / `events/poll` are dispatched in `on_custom_request` over `src/events.rs`; `events/stream` and `events/subscribe` are deliberately refused method-not-found (the source comment states this is the spec's fallback for modes not offered).
    - **skills** — `skills/list` / `skills/get` are dispatched in `on_custom_request` over `src/skillserve.rs`, and the served skills' files appear in live `resources/list` as `skill://…` resources.
- **Cite:** [MCP — Extensions overview](https://modelcontextprotocol.io/extensions/overview)
- **What you enter:**

```json
"extensions": { "io.modelcontextprotocol/events": {}, "io.modelcontextprotocol/skills": {}, "io.modelcontextprotocol/ui": { "mimeTypes": ["text/html;profile=mcp-app"] } }
```

### logging

- **Current:** undeclared
- **Recommended:** stay undeclared
- **Why:**
  - The server emits no `notifications/message`; nothing in `src/server.rs` sends one.
  - Logging is also deprecated in the 2026-07-28 era.
  - Nothing to declare.
- **Cite:** [MCP — Logging](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/logging)
- **What you enter** (bespoke enters nothing):

```json
"logging": {}
```

### prompts

- **Current:** undeclared
- **Recommended:** stay undeclared
- **Why:**
  - The server defines no prompts; its guidance to callers belongs in `instructions` (§1), not in prompt templates it does not have.
  - Caveat: the live probe of `prompts/list` returns `-32601` method-not-found rather than an empty list — the declaration is honest, the probe answer is not (gap 4, §6).
- **Cite:** [MCP — Prompts](https://modelcontextprotocol.io/specification/2026-07-28/server/prompts)
- **What you enter** (bespoke enters nothing):

```json
"prompts": { "listChanged": false }
```

### resources

- **Current:** declared `{}`
- **Recommended:** keep `{}`
- **Why:**
  - Backed: `list_resources` (`src/server.rs`) returns the Apps dashboard plus every file of every served skill (`skill://…`), and `read_resource` renders the dashboard live and serves skill files, with unknown URIs refused `-32602` (per the source comment and handler).
  - No `subscribe` — no resource-update notifications exist.
  - No `listChanged` flag declared — the flag's absence is the one soft spot: the skill file set can change when the corpus changes, but the server emits no list-changed notification, so declaring the flag would over-promise; keep `{}` and note it here.
- **Cite:** [MCP — Resources](https://modelcontextprotocol.io/specification/2026-07-28/server/resources)
- **What you enter:**

```json
"resources": {}
```

### tools

- **Current:** declared `{}`
- **Recommended:** keep `{}`
- **Why:**
  - Backed: 11 tools served from compiled-in definitions (`tool_definitions()`, `src/server.rs`) — the census brief's 8 plus the three `catalogue_*` tools, all present in the live `tools/list`.
  - No `listChanged` — the tool list cannot change within a build, so the flag's absence is accurate.
- **Cite:** [MCP — Tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)
- **What you enter:**

```json
"tools": {}
```

## 3. Per-tool annotations

- **Source:** live `tools/list` against the installed server — **11 tools, and none carries an `annotations` object at all.**
  - In source, `tool_definitions()` (`src/server.rs`) builds each `Tool::default()` and sets only name, description, input schema, and (for `fleet_census`) the `_meta.ui` link. No annotation is set anywhere.
  - So every "current" value below is the spec default for an omitted hint.
- **Cite:** [MCP — Tools (annotations)](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)
- **What you enter — the read profile** (recommended for the six reads):

```json
"annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
```

- **What you enter — the additive-write profile** (recommended for `catalogue_queue`):

```json
"annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false }
```

- **What you enter — the destructive-write profile** (recommended for `card_regenerate`, `catalogue_enrol`, `skill_trim`, `tree_trim`):

```json
"annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
```

- **What each hint means** (spec wording, [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)):
  - **`readOnlyHint`** — if true, the tool does not modify its environment.
    - Default when omitted: **false**.
    - Cite: [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)
  - **`destructiveHint`** — if true, the tool may perform destructive updates to its environment; if false, the tool performs only additive updates.
    - Meaningful only when `readOnlyHint` is false.
    - Default when omitted: **true**.
    - Cite: [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)
  - **`idempotentHint`** — if true, calling the tool repeatedly with the same arguments will have no additional effect on its environment.
    - Meaningful only when `readOnlyHint` is false.
    - Default when omitted: **false**.
    - Cite: [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)
  - **`openWorldHint`** — if true, the tool may interact with an "open world" of external entities; if false, the tool's domain of interaction is closed.
    - The schema's own example: the world of a web search tool is open, whereas that of a memory tool is not.
    - Default when omitted: **true**.
    - Cite: [MCP schema — `ToolAnnotations`](https://modelcontextprotocol.io/specification/2026-07-28/schema)
  - **Standing caveat (the schema's own note):** all annotation properties are *hints* — they are not guaranteed to faithfully describe tool behaviour, and clients should never make tool-use decisions based on annotations received from untrusted servers.
    - Cite: [MCP — Tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)

### The full table

- **Reading the current columns:** every tool shows `unset → <spec default>`; the defaults (readOnly F, destructive T, idempotent F, openWorld T) describe all 11 tools as destructive open-world writes — wrong for six of them, and indistinguishable between a pure census read and the two commit/overwrite writes.

| Tool | readOnly (cur) | destructive (cur) | idempotent (cur) | openWorld (cur) | readOnly (rec) | destructive (rec) | idempotent (rec) | openWorld (rec) | Justification (from source / tool definitions) |
|---|---|---|---|---|---|---|---|---|---|
| fleet_census | unset → F | unset → T | unset → F | unset → T | **T** | **F** | **T** | **F** | Pure read: roster + `/opt` layout + file-level card state (`ops::fleet_census`). The `_meta.ui` dashboard link is not an annotation concern. |
| card_verify | unset → F | unset → T | unset → F | unset → T | **T** | **F** | **T** | **F** | Read: connects to one roster member's live surface and diffs it against its committed card; writes nothing. Its domain is the closed roster, not an open world. |
| skill_census | unset → F | unset → T | unset → F | unset → T | **T** | **F** | **T** | **F** | Pure read over the NTRanch mirrors' skill dirs + configured corpus roots. |
| skill_verify | unset → F | unset → T | unset → F | unset → T | **T** | **F** | **T** | **F** | Pure read: one skill's format facts and the references it names. |
| drift_report | unset → F | unset → T | unset → F | unset → T | **T** | **F** | **T** | **F** | Pure read: file-level disagreements, tier gaps, malformed skills, voided trim records; `live: true` folds in live `card_verify` reads, still no writes. |
| catalogue_status | unset → F | unset → T | unset → F | unset → T | **T** | **F** | **T** | **F** | Pure read: boudoir catalogue entries, queue, enrolment-ledger tail, writer-lock state. |
| card_regenerate | unset → F | unset → T | unset → F | unset → T | **F** | **T** | **F** | **F** | Overwrites `/opt/<name>/specs/agent-card.json` (previous kept as a dated `.bak`), re-stamps `server.json`, stages the repo copy (`ops::card_regenerate`, `src/ops.rs`). Overwriting stored data is the spec's destructive case; not idempotent — each run adds another dated `.bak` and a new stamp date. The current destructive T is right only by accident of the default. |
| catalogue_queue | unset → F | unset → T | unset → F | unset → T | **F** | **F** | **F** | **F** | Additive write: appends a queue entry; the tool definition states nothing in the catalogue tree changes. Not idempotent — a repeat queues a second supersession. |
| catalogue_enrol | unset → F | unset → T | unset → F | unset → T | **F** | **T** | **F** | **F** | Overwrites one catalogue entry's freeze-hash pin and commits the pin-move in the boudoir tree, with a ledger entry (`ops::catalogue_enrol`). Not idempotent — a repeat fails `BSP-CAT-STALE-BASE` once the base pin has moved, and that refusal is information the caller must see. |
| skill_trim | unset → F | unset → T | unset → F | unset → T | **F** | **T** | **F** | **F** | A write at every stage (`src/trim.rs`): census writes state and can draft a capabilities file, propose writes the freeze-proposal, freeze runs the knock-out (`disable` actions remove paths) and writes the freeze, verify writes its report. One annotation must cover the worst stage, so readOnly F / destructive T. Not idempotent — stages advance state and reports carry dates. |
| tree_trim | unset → F | unset → T | unset → F | unset → T | **F** | **T** | **F** | **F** | The same pipeline over an arbitrary NTRanch-side tree path (`trim::tree_trim`); same reasoning as `skill_trim`. |

- **openWorld F is correct for all 11:** bespoke interacts only with its own roster members, their cards and mirrors, the boudoir catalogue tree, and its configured skill corpus — a closed domain, never an external or open set of entities. `card_verify` speaking to member servers does not open the world; the members are the roster.

## 4. Completions candidates

- **Verdict: none — plainly, with the evidence.**
- **Why:**
  - Completions attach to prompt arguments and resource-template variables.
  - Live probes of the installed server return `-32601` method-not-found for both `prompts/list` and `resources/templates/list` — no prompts and no resource templates exist.
  - Every resource in `resources/list` is a concrete URI (`ui://bespoke/census-dashboard` and the enumerated `skill://…` file URIs) with no template variables.
  - There is no argument surface a `completion/complete` handler could serve, so the `completions` capability stays undeclared (§2).
- **The near-miss worth recording:**
  - The `member` argument of `card_verify` / `card_regenerate` and the `skill` argument of `skill_verify` / `skill_trim` are chosen from server-held sets (the roster; the skill census), which *look* like completions candidates.
  - But completions do not apply to tool arguments — only to prompt arguments and resource-template variables.
  - If bespoke ever grows prompts (e.g. a "verify-member" prompt taking a member argument), that argument becomes the first real candidate, completing from the roster.
  - Until then: nothing to build.
- **Cite:** [MCP — Completion](https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/completion)
- **What you enter** (the exchange shape, for when a surface exists — bespoke serves none today):

```json
→ { "method": "completion/complete",
    "params": {
      "ref": { "type": "ref/prompt", "name": "verify-member" },
      "argument": { "name": "member", "value": "tor" } } }

← { "result": { "completion": {
      "values": ["torogao", "torori"],
      "total": 2, "hasMore": false } } }
```

## 5. Structured-output candidates

- **The finding:**
  - No tool returns `structuredContent`, and none declares an `outputSchema` — the mirror image of servers that emit without declaring.
  - In source, `call_tool` (`src/server.rs`) wraps every success as a single text content block holding the pretty-printed JSON payload, and every domain failure as an `isError` text block holding compact JSON `{"error": {"code": BSP-*, "message": …}}`.
  - Params failures return as protocol errors (`-32602`) — the failure taxonomy is stated in the `src/server.rs` module doc.
  - So every payload already *is* JSON; it is simply not declared or exposed as `structuredContent`, and clients must parse it out of text.
- **Recommendation:** return `structuredContent` alongside the text and declare `outputSchema`, reads first — bespoke's callers are exactly the card/census consumers (including bespoke's own `card_verify` discipline on other servers) that diff payloads field by field.
- **Cite:** [MCP — Tools (`outputSchema` / `structuredContent`)](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)

- **Candidate 1 — fleet_census** (the roll every consumer starts from; field names from the tool definition)
  - **What you enter:**

```json
"outputSchema": { "type": "object", "properties": { "members": { "type": "array", "items": { "type": "object", "properties": { "name": { "type": "string" }, "install_state": { "enum": ["installed", "dir-empty", "no-dir"] }, "card_state": { "enum": ["present", "stale-suspect", "missing", "malformed", "disagreeing"] } } } } } }
```

- **Candidate 2 — card_verify / drift_report** (diffs are consumed mechanically, field by field)
  - **What you enter:**

```json
"outputSchema": { "type": "object", "properties": { "member": { "type": "string" }, "disagreements": { "type": "array", "items": { "type": "object", "properties": { "field": { "type": "string" }, "detail": { "type": "string" } } } } } }
```

- **Candidate 3 — catalogue_status** (the gate-handoff shape lanes already consume)
  - **What you enter:**

```json
"outputSchema": { "type": "object", "properties": { "entries": { "type": "array", "items": { "type": "object" } }, "queue": { "type": "array", "items": { "type": "object" } }, "writer_lock": { "type": "object" } } }
```

- **Candidate 4 — card_regenerate** (the receipt is the field-level diff it made, plus the staged copy's path)
  - Field names per `ops::card_regenerate`'s return value in `src/ops.rs`.
  - **What you enter:**

```json
"outputSchema": { "type": "object", "properties": { "member": { "type": "string" }, "source_commit": { "type": "string" }, "staged_repo_card": { "type": "string" } }, "required": ["member"] }
```

- **Candidate 5 — catalogue_enrol** (the receipt is the pin-move commit)
  - Declare once the return shape is pinned from the handler at implementation time; the queue_id / new_ref inputs are already the caller's handle.

- **The remaining tools** (skill_census, skill_verify, catalogue_queue, skill_trim, tree_trim):
  - Follow the same pattern at lower urgency — the trim tools' stage-shaped returns should be declared per-stage when the pipeline's shapes are pinned.
- **What stays text: error results, deliberately.**
  - A refusal is a named code plus a sentence (`BSP-CAT-INPLACE`, `BSP-CAT-STALE-BASE`, the freeze stage's verbatim nanolize refusal).
  - The error payload is already a stable two-field JSON object in text; forcing a schema over it buys no client anything the `isError` flag plus the `BSP-*` code do not already carry.

## 6. Gaps summary — the backlog this doc creates, ordered by value

- **1. No tool carries annotations.**
  - All 11 tools omit `annotations` entirely (`tool_definitions()`, `src/server.rs`), so the spec defaults (readOnly F, destructive T, idempotent F, openWorld T) present bespoke's six pure reads — `fleet_census`, `card_verify`, `skill_census`, `skill_verify`, `drift_report`, `catalogue_status` — as destructive open-world writes, indistinguishable from `card_regenerate` (card overwrite) and `catalogue_enrol` (a commit in the boudoir tree).
  - A client that auto-approves read-only tools can never auto-approve a census; a client that warns on destructive tools warns on everything and is ignored.
  - Fix: set the three §3 profiles in `tool_definitions()`. Pure declaration work against existing behaviour.
- **2. `instructions` is one 1,854-char line.**
  - The content is strong, but a first-250-chars client view cuts it mid-description, and it carries no explicit skip rule and no named failure behaviour.
  - Fix: replace the `INSTRUCTIONS` constant with the §1 draft (1,483 chars; first line 174). One string, no surface change.
- **3. No `structuredContent` and no `outputSchema` on any tool, though every success payload is already JSON.**
  - Clients — including fleet tooling diffing cards field by field — must parse payloads out of text blocks.
  - Fix: have the `call_tool` wrapper also set `structured_content`, and declare `outputSchema` per §5, census/verify/status reads first.
- **4. `prompts/list` and `resources/templates/list` answer `-32601` instead of empty lists.**
  - Both surfaces are honestly undeclared in `capabilities`, but a client probing them meets a method-not-found error rather than the era's empty-list answer — the same defect class recorded on sibling servers.
  - Fix: answer both with empty lists (or declare and serve them empty) so probes read as "none", not "broken".
- **5. Bespoke's own agent card repeats a skill id.**
  - The installed card (`/opt/bespoke/specs/agent-card.json`) carries two `skills` entries, both with id `bespoke-surface` (one describing the card surface, one bundling the `catalogue_*` tools) — a duplicate-id defect of exactly the class bespoke exists to catch on other members.
  - Fix: give the catalogue entry its own skill id at the next `card_regenerate` of bespoke itself, and consider folding duplicate skill ids into `card_verify`'s diff.
- **Everything else probed needs no work:**
  - The capability declarations, including all three extensions (each verified live and in code)
  - The absence of completions, prompts, logging, and experimental
  - The failure taxonomy (params → `-32602`; domain → `isError` with a named `BSP-*` code)
