//! The rmcp server: bespoke's twelve tools over [`crate::ops`],
//! plus the Events extension's two poll-mode methods
//! (`events/list`, `events/poll`) over [`crate::events`] and
//! the Skills extension's delivery surface (`skills/list`,
//! `skills/get`, and the skill namespace's `resources/list` /
//! `resources/read`) over [`crate::skillserve`].
//!
//! Born on the fleet's standardized pattern (D-113): rmcp owns
//! the envelope, the era guard (see `guard.rs`) owns the stdio
//! front door, and this type owns the tools. The handler pins
//! `supported_protocol_versions` to 2026-07-28, so
//! `server/discover` advertises exactly one version and the SDK
//! validates every request's `_meta` against it.
//!
//! The MCP Apps surface (SEP-1865) rides this handler: the
//! capabilities advertise `io.modelcontextprotocol/ui`, and
//! `fleet_census` links the census-dashboard App resource
//! (see `app.rs`). Its text result is unchanged — the App is
//! an enhancement, never the only path to the census.
//!
//! Failure taxonomy (fleet-wide): params failures return as
//! protocol errors (`-32602`); domain failures return as
//! `isError` content carrying the stable `BSP-*` code as
//! compact JSON. Success payloads are pretty JSON text content.

use std::borrow::Cow;
use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, CustomRequest,
    CustomResult, ErrorCode, ExtensionCapabilities, Implementation, InitializeResult,
    ListResourcesResult, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
    ReadResourceRequestParams, ReadResourceResult, ResourceContents, ServerCapabilities, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};

use crate::Config;
use crate::app;
use crate::events;
use crate::ops;
use crate::skillserve;
use crate::trim;

const INSTRUCTIONS: &str = "Bespoke — the NTRanch fleet skill/agent-card manager, gunsmith's \
    NSFW twin. It keeps the NTRanch-side /opt fleet's agent cards true against the live \
    servers they describe: fleet_census calls the roll (every NTRanch member, install \
    state, card state), card_verify diffs one member's committed card against its live \
    tools/list field by field, card_regenerate rebuilds a card from the live surface (the \
    one consequential write; the repo copy is staged, never committed), skill_census and \
    skill_verify cover the NSFW-side skills, adapt_verify runs the ADAPT-CHECK \
    spec (adapt-check/2) over one skill — provenance, licence against the record \
    of record, adaptation basis, study markers, attribution, validation note, \
    Bloch label, resolvable references, record reference — with named ADAPT-* \
    failures (its verdicts ride skill_census for skills in bespoke's Bloch scope), \
    The artifact_* tools carry the typed artefact registry \
    (artifact-registry/1, V1): artifact_register files a typed artefact \
    card (closed-world class table; unknown class or unlabelled card is \
    quarantined, never validated), artifact_card_verify recomputes a \
    card against current bytes, artifact_gate_status reads — and with \
    `submit`, records — the gate receipts the card's class requires \
    (a receipt counts only while its sealed, digest-bound evidence \
    record still verifies against current bytes), and \
    artifact_reconcile scans roots for unregistered output, which \
    blocks acceptance. Admission is derived, never stored. \
    The task_* tools are the V3 task/run gate over the same store: \
    task_contract_check validates a task-contract/1 declaration \
    (inputs registered at their declared digests, produced classes, \
    producer, output paths, gate IDs, resource bounds, review holds) \
    and stores it on a pass; task_run_check joins the finished \
    outputs to the stored contract — class, root, producer, bounds, \
    no unregistered emitted child (a sibling that appeared after \
    the contract was stored and is claimed by no card in either \
    registry), and admission under the receipt \
    machinery — and derives accepted | partial | blocked. A task is \
    never accepted on a lifecycle 'done'. \
    drift_report lists every disagreement as one \
    roll of failures, and skill_trim / tree_trim run the nanolize freeze-trim pipeline \
    (census, freeze-proposal, freeze, verify) over the NSFW side's own skills and trees, \
    and the catalogue_* tools carry the template-manager write path for the boudoir \
    catalogue: catalogue_status reads entries, queue, and enrolment ledger; \
    catalogue_queue queues a supersession with the gates it requires (payload-change \
    and source-update also require the adapt-check gate); catalogue_enrol \
    lands it as a pin-move commit in the boudoir tree. \
    Bespoke holds no member state; its sources of record are its own roster, the \
    members' cards, and the members themselves. The fleet_census tool also carries an \
    MCP Apps dashboard (the census rendered as a ui:// App resource) for hosts that \
    support io.modelcontextprotocol/ui; the text census is complete without it. \
    It also serves the Events extension (io.modelcontextprotocol/events, SEP-3415) \
    in poll mode: events/list names fleet.census.changed and fleet.drift.transition, \
    and events/poll delivers them from a durable, cursor-resumable log. \
    It also serves the Skills extension (io.modelcontextprotocol/skills, SEP-2640): \
    skills/list and skills/get deliver the census's well-formed skills with their \
    complete frontmatter and a SHA-256 file manifest, and the files themselves \
    are readable as skill:// resources via resources/read.";

fn s() -> Value {
    json!({"type": "string"})
}

fn b() -> Value {
    json!({"type": "boolean"})
}

fn schema(props: &[(&str, Value)], required: &[&str]) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    map.insert("type".to_string(), json!("object"));
    let mut properties = serde_json::Map::new();
    for (name, prop) in props {
        properties.insert((*name).to_string(), prop.clone());
    }
    map.insert("properties".to_string(), Value::Object(properties));
    if !required.is_empty() {
        map.insert(
            "required".to_string(),
            Value::Array(required.iter().map(|r| json!(r)).collect()),
        );
    }
    map.insert("additionalProperties".to_string(), json!(false));
    map
}

fn trim_schema(target_prop: &str) -> serde_json::Map<String, Value> {
    schema(
        &[
            (target_prop, s()),
            ("stage", s()),
            ("capabilities", s()),
            ("candidate", s()),
            ("freeze_dir", s()),
            ("checks_dir", s()),
        ],
        &[target_prop],
    )
}

/// Annotation hints in fleet order: (read_only, destructive, idempotent, open_world).
type AnnotationHints = (bool, bool, bool, bool);

/// One tool spec: (name, title, description, hints, input_schema).
type ToolSpec = (
    &'static str,
    &'static str,
    &'static str,
    AnnotationHints,
    serde_json::Map<String, Value>,
);

const READ_HINTS: AnnotationHints = (true, false, true, false);

fn tool_definitions() -> Vec<Tool> {
    let specs: Vec<ToolSpec> = vec![
        (
            "fleet_census",
            "Fleet census",
            "Call the NTRanch fleet roll: every member from bespoke's roster + the /opt layout (Bloch-filtered to the NTRanch side), with install state (installed | dir-empty | no-dir), binary list, server.json facts, and file-level card state (present | stale-suspect | missing | malformed | disagreeing) with reasons.",
            READ_HINTS,
            schema(&[], &[]),
        ),
        (
            "card_verify",
            "Card verify",
            "Verify one member's committed agent card against its live surface: connect with the fleet session discipline (discover-first where required, era-guard -32022 read correctly, _meta inside params), take the live tools/list, and diff field by field (identity, versions, invocation, tool set both directions). CLI members are reported by their CLI surface, never spoken to as servers.",
            READ_HINTS,
            schema(&[("member", s())], &["member"]),
        ),
        (
            "card_regenerate",
            "Card regenerate",
            "Rebuild one member's agent card from its LIVE surface (derivation clause): writes the /opt/<name>/specs/agent-card.json (previous kept as a dated .bak), re-stamps server.json where the member ships one, and stages the repo copy in the member's NTRanch mirror WITHOUT committing. Returns the field-level diff it made.",
            (false, false, true, false),
            schema(&[("member", s())], &["member"]),
        ),
        (
            "skill_census",
            "Skill census",
            "Census every skill in scope (the NTRanch mirrors' skills/ dirs + configured corpus roots): name, home, path, Agent Skills format verdict with issues, trim state per skill, and the ADAPT-CHECK verdict for skills in bespoke's Bloch scope (nsfw + unlabelled; `adapt_scope` names the scope).",
            READ_HINTS,
            schema(&[], &[]),
        ),
        (
            "skill_verify",
            "Skill verify",
            "Verify one skill by name: Agent Skills format facts plus the surfaces it names — fleet tools it references (resolved to their owning members) and backticked tool-like tokens that resolve to nothing (candidate dead references).",
            READ_HINTS,
            schema(&[("skill", s())], &["skill"]),
        ),
        (
            "adapt_verify",
            "Adapt verify",
            "Run the ADAPT-CHECK spec (adapt-check/2) over one skill: the artefact-facing checks (AC-01 source-named … AC-10 record-reference, AC-11 dependency-manifest) with named ADAPT-* failures and an ADAPTED / NOT-YET / PARTIAL verdict. AC-09 resolves home- and root-absolute references against the seat (a dead absolute path fails); AC-10 requires the referenced record to verify under record-seal/1 and bind the artefact's current digest — a bare RECORD.md token is not evidence. `record` + `source_key` (given together) supply the evaluation record of record for the licence checks (AC-03/AC-05); a record in play that carries no licence line fails AC-03 rather than skipping it. `providers` ([{provider, profile?, tools}]) supplies live-list receipts: tool references in the artefact are bound against the named provider's list, and a reference into the wrong provider fails. Verdicts also ride skill_census for skills in bespoke's Bloch scope (nsfw + unlabelled).",
            READ_HINTS,
            schema(
                &[
                    ("skill", s()),
                    ("record", s()),
                    ("source_key", s()),
                    (
                        "providers",
                        json!({"type": "array", "items": {"type": "object"}}),
                    ),
                ],
                &["skill"],
            ),
        ),
        (
            "artifact_register",
            "Artifact register",
            "File one typed artefact card in the V1 registry (artifact-registry/1): id (lane-qualified), class (closed-world table — an unknown class registers QUARANTINED, never validated), version, root (content manifest computed over it), owner, origin, producer identity/revision, optional content_label (omitted = unclassified = quarantined; the other lane's label is refused), toolchain_path/toolchain binding, dependencies [{id, digest}], stage, review_holds, supersedes. Re-registering an id supersedes its card; receipts earned against old bytes go stale on their own.",
            (false, false, true, false),
            schema(
                &[
                    ("id", s()),
                    ("class", s()),
                    ("version", s()),
                    ("root", s()),
                    ("owner", s()),
                    ("origin", s()),
                    ("producer_identity", s()),
                    ("producer_revision", s()),
                    ("content_label", s()),
                    ("toolchain_path", s()),
                    ("stage", s()),
                    (
                        "dependencies",
                        json!({"type": "array", "items": {"type": "object"}}),
                    ),
                    (
                        "review_holds",
                        json!({"type": "array", "items": {"type": "string"}}),
                    ),
                    (
                        "supersedes",
                        json!({"type": "array", "items": {"type": "string"}}),
                    ),
                ],
                &["id", "class", "root"],
            ),
        ),
        (
            "artifact_card_verify",
            "Artifact card verify",
            "Recompute one registered artefact card against current bytes: class-known, lane-label, manifest-current and toolchain checks, each named, plus the derived admission status with its reasons.",
            READ_HINTS,
            schema(&[("id", s())], &["id"]),
        ),
        (
            "artifact_gate_status",
            "Artifact gate status",
            "One artefact's required gates (from its class) with each gate's live receipt state: valid | missing | failed | stale | invalid — a receipt is valid only while the artefact bytes, the toolchain, and its sealed digest-bound evidence record all still match. With `submit`, record a receipt first: the submit value is ONE receipt object (not wrapped in a further \"submit\" key) with fields \"gate\" (string, one of the class's required gates), \"result\" (string, \"pass\" to count; any other value records a fail), \"manifest_digest\" (string, from the register response — for a record inside the artefact root, the record carries the response's \"binding_manifest_digest\"), \"toolchain_digest\" (string, the card's toolchain digest from the register response; a receipt under another toolchain does not count), \"record_path\" (string, a record-seal/1 record naming the artefact and carrying the digest), and for census-class gates \"examined\" (integer) / \"target_nonempty\" (boolean). Any other fields are stored and not read. A malformed submission is refused with the full envelope restated in the error, and nothing is stored.",
            (false, false, true, false),
            schema(
                &[
                    ("id", s()),
                    ("submit", json!({"type": "object"})),
                ],
                &["id"],
            ),
        ),
        (
            "artifact_reconcile",
            "Artifact reconcile",
            "Discovery against the registry: scan `roots` (default: the parents of registered roots) for child directories no card claims — unregistered output blocks acceptance — and name registered roots that have gone missing. Returns per-artefact admission states and `blocked`.",
            READ_HINTS,
            schema(
                &[(
                    "roots",
                    json!({"type": "array", "items": {"type": "string"}}),
                )],
                &[],
            ),
        ),
        (
            "task_contract_check",
            "Task contract check",
            "Validate one task contract (task-contract/1) against the V1 registry: spec and lane-qualified task_id; producer identity/revision declared; every declared input already registered at its declared digest; outputs declared with lane-qualified ids, roots, and closed-world classes; the contract's gate_ids covering every output class's required gates; positive resource_bounds (max_output_files / max_output_bytes per output); review_holds a list of names. A passing contract is stored in the registry store under its task id and returned with its contract_digest; a failing contract is stored nowhere. Receipts for the gates a contract names are still earned through artifact_gate_status — this check validates and files the declaration, it forges no evidence.",
            (false, false, true, false),
            schema(
                &[("contract", json!({"type": "object"}))],
                &["contract"],
            ),
        ),
        (
            "task_run_check",
            "Task run check",
            "Join the finished state to the stored contract for `task_id`, live from current bytes: declared inputs still registered at their contract digests; every declared output registered with the contract's class, root and producer, inside the contract's resource bounds, with no unregistered emitted child beside its root (a sibling that appeared after the contract was stored and is claimed by no card in either registry), and ADMITTED under the V1 receipt machinery (receipts re-validated against current bytes, toolchain, and their sealed digest-bound evidence records). Verdict: accepted | partial (only review holds outstanding) | blocked (every deficit named per output). A lifecycle 'done' is not acceptance; a task whose outputs were never registered is blocked — the C2 uncited-done shape.",
            READ_HINTS,
            schema(&[("task_id", s())], &["task_id"]),
        ),
        (
            "extension_conformance_check",
            "Extension conformance check",
            "V5 protocol and installed-surface conformance: spawn one target — a fleet member by card invocation, or an explicit command — and run the extension-conformance/1 checks (protocol kind, discover identity, protocol version, paginated tools/list against the card, tool schemas, launch profiles, config invocation, executable digest, card agreement, known-extension gate), plus the advertised extensions' lifecycles: SEP-2663 tasks in full (declared creation, unguessable ids, terminal poll with inline result/error, cancel behaviour, unknown ids, undeclared synchronous shape, session binding, resume where claimed), events poll, skills list/get, UI declaration, and a fixture-gated read-only no-write witness with a write positive control. An unknown advertised extension BLOCKS conformance. Verdict: conformant | non-conformant | partial | not-mcp. The check owns and kills only the processes it spawns; socket-invoked members are read through the live surface with process-owning legs skipped by name.",
            READ_HINTS,
            schema(
                &[
                    ("member", s()),
                    ("command", s()),
                    ("args", json!({"type": "array", "items": {"type": "string"}})),
                    ("env", json!({"type": "object"})),
                    ("cwd", s()),
                    ("card", json!({"type": "object"})),
                    ("server_json", json!({"type": "object"})),
                    ("fixture", json!({"type": "object"})),
                    ("timeout_ms", json!({"type": "integer"})),
                    ("poll_budget_ms", json!({"type": "integer"})),
                ],
                &[],
            ),
        ),
        (
            "xdg_conformance_check",
            "XDG conformance check",
            "Run the XDG sandbox probe (xdg-standard/1 S5) against one member's installed binary: fresh HOME, scratch XDG bases, a trap CWD; enumerate every write and compare against the card's `paths` block. Receipt spec xdg-conformance/1; verdicts conformant / drifted / quarantined (CWD writer) / undeclared (no paths block — UNKNOWN, not a failure).",
            READ_HINTS,
            schema(&[("member", s())], &["member"]),
        ),
        (
            "drift_report",
            "Drift report",
            "Every disagreement as one list: card file-level disagreements and staleness, repo-standard tier gaps in member mirrors, malformed skills, and pass-voided trim records; with `live: true`, a live card_verify per installed MCP member is folded in.",
            READ_HINTS,
            schema(&[("live", b())], &[]),
        ),
        (
            "skill_trim",
            "Skill trim",
            "The nanolize freeze-trim pipeline over one NSFW-side skill (by name or path), in stages: census (token census per capability leaf, drafting a capabilities file from the skill's structure when none is supplied), propose (freeze-proposal with per-leaf eval coverage), freeze (knock-out census + freeze; a leaf no eval detects REFUSES the freeze, fail-closed, refusal surfaced verbatim), verify (a candidate tree against the freeze, with the delivery size report; verdicts in eval-grade confidence vocabulary). Trimming is never automatic: each stage is its own call.",
            (false, false, false, false),
            trim_schema("skill"),
        ),
        (
            "tree_trim",
            "Tree trim",
            "The same freeze-trim pipeline over an arbitrary NTRanch-side tree path: census, propose, freeze, verify, over caller-supplied or drafted capabilities. Trees carrying their own checks/ suite earn code-grade verdict vocabulary; the rest are eval-grade.",
            (false, false, false, false),
            trim_schema("path"),
        ),
        (
            "catalogue_status",
            "Catalogue status",
            "The boudoir catalogue's read side: every catalogue entry with its freeze-hash pin, the update queue (each entry carrying the gates a landing must evidence — the gate-handoff shape lanes consume), the enrolment ledger's count and tail, and the writer-lock state.",
            READ_HINTS,
            schema(&[], &[]),
        ),
        (
            "catalogue_queue",
            "Catalogue queue",
            "Queue a supersession for one boudoir catalogue entry (evaluate → queue; nothing in the catalogue tree changes). Kinds: pin-bump, payload-change, source-update, docs-pack, header-licence — each carries its required gates; payload-change and source-update also carry the adapt-check gate. `evidence` names the census finding behind the update. A pending entry needs `proposed_path`. A proposal whose content hashes to the current pin is refused as an in-place edit (BSP-CAT-INPLACE).",
            (false, false, false, false),
            schema(
                &[
                    ("entry", s()),
                    ("kind", s()),
                    ("evidence", s()),
                    ("summary", s()),
                    ("proposed_ref", s()),
                    ("proposed_path", s()),
                    ("proposed_sha", s()),
                    ("in_place", b()),
                ],
                &["entry", "kind", "evidence"],
            ),
        ),
        (
            "catalogue_enrol",
            "Catalogue enrol",
            "Land a queued supersession: the catalogue entry's freeze-hash pin moves to the hash of its document at `new_ref`, as a pin-move commit in the boudoir tree, with an enrolment-ledger entry. Requires evidence for every gate the queue entry names (BSP-CAT-GATE-EVIDENCE), a catalogue still at the queued base pin (BSP-CAT-STALE-BASE), and a new_ref whose entry document exists and parses (BSP-CAT-REF-INVALID). Where the adapt-check gate is required, its evidence must be a sealed adapt-check run whose verdict is ADAPTED (BSP-CAT-ADAPT-FAILED). Bespoke never runs a gate itself.",
            (false, false, false, false),
            schema(
                &[
                    ("queue_id", s()),
                    ("new_ref", s()),
                    ("gate_evidence", json!({"type": "object"})),
                ],
                &["queue_id", "new_ref", "gate_evidence"],
            ),
        ),
    ];
    specs
        .into_iter()
        .map(
            |(
                name,
                title,
                description,
                (read_only, destructive, idempotent, open_world),
                input_schema,
            )| {
                let mut tool = Tool::default();
                tool.name = name.into();
                tool.description = Some(description.into());
                tool.input_schema = Arc::new(input_schema);
                tool.annotations = Some(ToolAnnotations::from_raw(
                    Some(title.to_owned()),
                    Some(read_only),
                    Some(destructive),
                    Some(idempotent),
                    Some(open_world),
                ));
                if name == "fleet_census" {
                    tool.meta = Some(app::tool_ui_meta());
                }
                tool
            },
        )
        .collect()
}

pub struct BespokeServer {
    cfg: Config,
}

impl BespokeServer {
    pub fn new(cfg: Config) -> Self {
        BespokeServer { cfg }
    }
}

fn dispatch(cfg: &Config, name: &str, args: &Value) -> ops::OpResult {
    match name {
        "fleet_census" => ops::fleet_census(cfg),
        "card_verify" => ops::card_verify(cfg, args),
        "card_regenerate" => ops::card_regenerate(cfg, args),
        "skill_census" => ops::skill_census(cfg),
        "skill_verify" => ops::skill_verify(cfg, args),
        "adapt_verify" => ops::adapt_verify(cfg, args),
        "artifact_register" => ops::artifact_register(cfg, args),
        "artifact_card_verify" => ops::artifact_card_verify(cfg, args),
        "artifact_gate_status" => ops::artifact_gate_status(cfg, args),
        "artifact_reconcile" => ops::artifact_reconcile(cfg, args),
        "task_contract_check" => ops::task_contract_check(cfg, args),
        "task_run_check" => ops::task_run_check(cfg, args),
        "extension_conformance_check" => ops::extension_conformance_check(cfg, args),
        "xdg_conformance_check" => ops::xdg_conformance_check(cfg, args),
        "drift_report" => ops::drift_report(cfg, args),
        "skill_trim" => trim::skill_trim(cfg, args),
        "tree_trim" => trim::tree_trim(cfg, args),
        "catalogue_status" => ops::catalogue_status(cfg),
        "catalogue_queue" => ops::catalogue_queue(cfg, args),
        "catalogue_enrol" => ops::catalogue_enrol(cfg, args),
        _ => Err(ops::Failure {
            code: "BSP-PARAMS",
            message: format!("unknown tool: {name}"),
            is_params: true,
        }),
    }
}

impl ServerHandler for BespokeServer {
    fn get_info(&self) -> InitializeResult {
        let mut server_info = Implementation::default();
        server_info.name = "bespoke".to_string();
        server_info.version = env!("CARGO_PKG_VERSION").to_string();
        let mut info = InitializeResult::default();
        info.protocol_version = ProtocolVersion::V_2026_07_28;
        let mut capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .build();
        let mut extensions = ExtensionCapabilities::new();
        extensions.insert(app::UI_EXTENSION_ID.to_string(), app::extension_settings());
        // The Events extension (SEP-3415), poll mode: advertised
        // with an empty settings object — support declared, no
        // list-change notifications (the event type set is static).
        extensions.insert(events::EXTENSION_ID.to_string(), serde_json::Map::new());
        // The Skills extension (SEP-2640): advertised with an
        // empty settings object — support declared, no optional
        // features (directoryRead stays off). The resources
        // capability the extension depends on is enabled above.
        extensions.insert(skillserve::EXTENSION_ID.to_string(), serde_json::Map::new());
        capabilities.extensions = Some(extensions);
        info.capabilities = capabilities;
        info.server_info = server_info;
        info.instructions = Some(INSTRUCTIONS.to_string());
        info
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[ProtocolVersion::V_2026_07_28])
    }

    /// The composed resource listing: the skill namespace's
    /// files (SEP-2640 Resource Mapping — every file of every
    /// served skill), with the Apps dashboard riding the first
    /// page. Pagination rides the same cursor the skills
    /// methods use; a cursor belongs to the skills pagination,
    /// so cursored pages carry skill files only.
    async fn list_resources(
        &self,
        request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let first_page = request.as_ref().and_then(|p| p.cursor.as_ref()).is_none();
        let params = match request.and_then(|p| p.cursor) {
            Some(cursor) => json!({"cursor": cursor}),
            None => json!({}),
        };
        let cfg = self.cfg.clone();
        let outcome =
            tokio::task::spawn_blocking(move || skillserve::list_resources(&cfg, &params)).await;
        match outcome {
            Ok(Ok((mut resources, next_cursor))) => {
                if first_page {
                    resources.insert(0, app::dashboard_resource());
                }
                Ok(ListResourcesResult {
                    resources,
                    next_cursor,
                    ..Default::default()
                })
            }
            Ok(Err(e)) => Err(ErrorData::new(ErrorCode(e.code), e.message, e.data)),
            Err(join) => Err(ErrorData::internal_error(
                format!("resources task failed: {join}"),
                None,
            )),
        }
    }

    /// One resource's contents: the Apps dashboard is rendered
    /// live; skill files move via this method too (SEP-2640:
    /// file bytes move via `resources/read`; unknown URIs are
    /// `-32602`).
    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, ErrorData> {
        if request.uri == app::DASHBOARD_URI {
            let cfg = self.cfg.clone();
            let outcome = tokio::task::spawn_blocking(move || app::render_dashboard(&cfg)).await;
            return match outcome {
                Ok(Ok(html)) => {
                    Ok(
                        ReadResourceResult::new(vec![ResourceContents::TextResourceContents {
                            uri: app::DASHBOARD_URI.to_string(),
                            mime_type: Some(app::APP_MIME_TYPE.to_string()),
                            text: html,
                            meta: Some(app::resource_ui_meta()),
                        }])
                        .into(),
                    )
                }
                Ok(Err(failure)) => Err(ErrorData::internal_error(failure.message, None)),
                Err(join) => Err(ErrorData::internal_error(
                    format!("render task failed: {join}"),
                    None,
                )),
            };
        }
        let cfg = self.cfg.clone();
        let uri = request.uri.clone();
        let outcome = tokio::task::spawn_blocking(move || skillserve::read(&cfg, &uri)).await;
        match outcome {
            Ok(Ok(contents)) => Ok(ReadResourceResult::new(vec![contents]).into()),
            Ok(Err(e)) => Err(ErrorData::new(ErrorCode(e.code), e.message, e.data)),
            Err(join) => Err(ErrorData::internal_error(
                format!("read task failed: {join}"),
                None,
            )),
        }
    }

    /// The extensions' methods arrive as custom requests (rmcp
    /// has no typed shape for extension methods). The Events
    /// extension is poll mode only: `events/stream` and
    /// `events/subscribe` are refused with the same
    /// method-not-found the SDK's default returns, which is the
    /// spec's fallback for modes a server does not offer. A
    /// method this server does not implement gets the same
    /// method-not-found.
    async fn on_custom_request(
        &self,
        request: CustomRequest,
        _context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, ErrorData> {
        let method = request.method.clone();
        match method.as_str() {
            "events/list" | "events/poll" => {
                let cfg = self.cfg.clone();
                let params = request.params.unwrap_or(Value::Null);
                let is_list = method == "events/list";
                let outcome = tokio::task::spawn_blocking(move || {
                    if is_list {
                        events::list(&cfg, &params)
                    } else {
                        events::poll(&cfg, &params)
                    }
                })
                .await;
                match outcome {
                    Ok(Ok(payload)) => Ok(CustomResult::new(payload)),
                    Ok(Err(e)) => Err(ErrorData::new(ErrorCode(e.code), e.message, e.data)),
                    Err(join) => Err(ErrorData::internal_error(
                        format!("events task failed: {join}"),
                        None,
                    )),
                }
            }
            "skills/list" | "skills/get" => {
                let cfg = self.cfg.clone();
                let params = request.params.unwrap_or(Value::Null);
                let is_list = method == "skills/list";
                let outcome = tokio::task::spawn_blocking(move || {
                    if is_list {
                        skillserve::list(&cfg, &params)
                    } else {
                        skillserve::get(&cfg, &params)
                    }
                })
                .await;
                match outcome {
                    Ok(Ok(payload)) => Ok(CustomResult::new(payload)),
                    Ok(Err(e)) => Err(ErrorData::new(ErrorCode(e.code), e.message, e.data)),
                    Err(join) => Err(ErrorData::internal_error(
                        format!("skills task failed: {join}"),
                        None,
                    )),
                }
            }
            _ => Err(ErrorData::new(ErrorCode::METHOD_NOT_FOUND, method, None)),
        }
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: tool_definitions(),
            ..Default::default()
        })
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        let arguments = Value::Object(request.arguments.unwrap_or_default());
        let cfg = self.cfg.clone();
        let outcome = tokio::task::spawn_blocking(move || dispatch(&cfg, &name, &arguments)).await;
        match outcome {
            Ok(Ok(payload)) => Ok(CallToolResult::success(vec![ContentBlock::text(
                serde_json::to_string_pretty(&payload).unwrap_or_default(),
            )])
            .into()),
            Ok(Err(failure)) if failure.is_params => {
                Err(ErrorData::invalid_params(failure.message, None))
            }
            Ok(Err(failure)) => Ok(CallToolResult::error(vec![ContentBlock::text(
                serde_json::to_string(&json!({
                    "error": {"code": failure.code, "message": failure.message}
                }))
                .unwrap_or_default(),
            )])
            .into()),
            Err(join) => Err(ErrorData::internal_error(
                format!("tool task failed: {join}"),
                None,
            )),
        }
    }
}
