//! bespoke — the NTRanch fleet skill/agent-card manager.
//!
//! Three surfaces over one library (dual-usability):
//! - bare `bespoke` (or `bespoke serve`): the rmcp MCP
//!   server on stdio, modern era only (2026-07-28); sessions
//!   open with `server/discover`, legacy `initialize` contact
//!   is refused at the era guard with `-32022`.
//! - `bespoke census | verify <member> | regenerate <member>
//!   | skills | skill-verify <skill> | adapt-verify <skill>
//!   [--record FILE --source-key KEY] | skills-list
//!   [--cursor C] | skills-get <uri> | drift [--live]
//!   | events | events-poll <event-name> [--member M]
//!   [--cursor C] [--max-events N] [--max-age-ms N]
//!   | skill-trim <skill> [--stage S] [--caps F]
//!   [--candidate D] | tree-trim <path> [--stage S] ...
//!   | catalogue | catalogue-queue <entry> <kind> <evidence>
//!   [--summary TEXT] [--proposed-ref SHA]
//!   [--proposed-path PATH] | catalogue-enrol <queue-id>
//!   <new-ref> --gate <gate>=<evidence>... | registry-verify
//!   <root> [--format F] [--skill-files DIR]`:
//!   the CLI, printing the same JSON the tools return.
//! - `bespoke tui`: the ratatui roll-call.
//!
//! Fleet roots resolve from the environment (see
//! `bespoke::Config`) or flags: `--opt-root`, `--roster`,
//! `--skills-root` (repeatable), `--mirror-root`,
//! `--state-dir`, `--catalogue-root`.

#![forbid(unsafe_code)]

use std::process::ExitCode;
use std::sync::Arc;

use rmcp::ServiceExt;
use rmcp::transport::async_rw::AsyncRwTransport;
use tokio::sync::Mutex;

use bespoke::Config;
use bespoke::events;
use bespoke::guard;
use bespoke::ops;
use bespoke::regverify;
use bespoke::server;
use bespoke::skillserve;
use bespoke::trim;

const DUPLEX_BUFFER_BYTES: usize = 1024 * 1024;

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut cfg = Config::from_env();
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--opt-root" => {
                i += 1;
                let Some(v) = argv.get(i) else {
                    return usage_fail("--opt-root needs a value");
                };
                cfg.opt_root = v.into();
            }
            "--roster" => {
                i += 1;
                let Some(v) = argv.get(i) else {
                    return usage_fail("--roster needs a value");
                };
                cfg.roster_path = v.into();
            }
            "--skills-root" => {
                i += 1;
                let Some(v) = argv.get(i) else {
                    return usage_fail("--skills-root needs a value");
                };
                cfg.skills_roots.push(v.into());
            }
            "--trim-root" => {
                i += 1;
                let Some(v) = argv.get(i) else {
                    return usage_fail("--trim-root needs a value");
                };
                cfg.trim_roots.push(v.into());
            }
            "--mirror-root" => {
                i += 1;
                let Some(v) = argv.get(i) else {
                    return usage_fail("--mirror-root needs a value");
                };
                cfg.mirror_root = v.into();
            }
            "--state-dir" => {
                i += 1;
                let Some(v) = argv.get(i) else {
                    return usage_fail("--state-dir needs a value");
                };
                cfg.state_dir = v.into();
            }
            "--catalogue-root" => {
                i += 1;
                let Some(v) = argv.get(i) else {
                    return usage_fail("--catalogue-root needs a value");
                };
                cfg.catalogue_root = v.into();
            }
            other => rest.push(other.to_string()),
        }
        i += 1;
    }

    match rest.first().map(String::as_str) {
        None | Some("serve") => serve(cfg),
        Some("tui") => match bespoke::tui::run(cfg) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("bespoke tui: {e}");
                ExitCode::FAILURE
            }
        },
        Some(cmd) => cli(cfg, cmd, &rest[1..]),
    }
}

fn usage_fail(message: &str) -> ExitCode {
    eprintln!("bespoke: {message}");
    if message.contains("artifact-gates") || message.contains("receipt") {
        // The receipt envelope, stated at the point of
        // failure (sub-defect 5 of record): a gates or
        // receipt usage error prints the shape it failed
        // to use, so the correction needs no folklore.
        eprintln!(
            "receipt envelope: {}",
            bespoke::registry::receipt_envelope_help()
        );
    }
    eprintln!(
        "usage: bespoke [--opt-root D] [--roster F] [--skills-root D] [--trim-root D] [--mirror-root D] \
         [--state-dir D] [--catalogue-root D] [serve | tui | census | verify <member> | \
         regenerate <member> | skills | skill-verify <skill> | \
         adapt-verify <skill> [--record FILE --source-key KEY] | artifact-register <card.json> | artifact-verify <id> | artifact-gates <id> [--receipt FILE] | artifact-reconcile [ROOT ...] | \
         task-contract <contract.json> | task-run <task-id> [--peer-store-dir D] | skills-list [--cursor C] | \
         skills-get <uri> | drift [--live] | \
         events | events-poll <event-name> [--member M] [--cursor C] [--max-events N] \
         [--max-age-ms N] | \
         skill-trim <skill> [--stage S] [--caps F] [--candidate D] [--freeze-dir D] | \
         tree-trim <path> [--stage S] ... | catalogue | catalogue-queue <entry> <kind> \
         <evidence> [--summary TEXT] [--proposed-ref SHA] [--proposed-path PATH] | \
         catalogue-enrol <queue-id> <new-ref> --gate <gate>=<evidence>... | \
         registry-verify <root> [--format F] [--skill-files DIR]]"
    );
    ExitCode::from(2)
}

/// Parse the trim subcommand's `--flag value` tail into the
/// tool-argument object the library call takes.
fn trim_args(
    target_key: &str,
    target: &str,
    tail: &[String],
) -> Result<serde_json::Value, ExitCode> {
    let mut args = serde_json::json!({target_key: target});
    let mut i = 0;
    while i < tail.len() {
        let (key, flag) = match tail[i].as_str() {
            "--stage" => ("stage", "--stage"),
            "--caps" => ("capabilities", "--caps"),
            "--candidate" => ("candidate", "--candidate"),
            "--freeze-dir" => ("freeze_dir", "--freeze-dir"),
            "--checks-dir" => ("checks_dir", "--checks-dir"),
            other => return Err(usage_fail(&format!("unknown trim flag: {other}"))),
        };
        i += 1;
        let Some(v) = tail.get(i) else {
            return Err(usage_fail(&format!("{flag} needs a value")));
        };
        args[key] = serde_json::json!(v);
        i += 1;
    }
    Ok(args)
}

/// `registry-verify`: the verdict goes to stdout either way,
/// and a failing set exits 1 so a script can gate on it.
fn registry_verify(args: &[String]) -> ExitCode {
    let Some(root) = args.first().filter(|a| !a.starts_with("--")) else {
        return usage_fail("registry-verify needs a registry root");
    };
    let (mut format, mut skill_files) = (None, None);
    for flag in args[1..].chunks(2) {
        let [name, value] = flag else {
            return usage_fail(&format!("{} needs a value", flag[0]));
        };
        match name.as_str() {
            "--format" => format = Some(value.as_str()),
            "--skill-files" => skill_files = Some(std::path::Path::new(value)),
            other => return usage_fail(&format!("unknown registry-verify flag: {other}")),
        }
    }
    match regverify::registry_verify(std::path::Path::new(root), format, skill_files) {
        Ok(verdict) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&verdict).unwrap_or_default()
            );
            if verdict["verdict"] == "pass" {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(failure) => usage_fail(&failure.message),
    }
}

/// Today's date (YYYY-MM-DD) from the system clock, or the
/// `BESPOKE_TODAY` override a fixture run pins.
fn today() -> String {
    if let Ok(pinned) = std::env::var("BESPOKE_TODAY")
        && !pinned.is_empty()
    {
        return pinned;
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn store_path(cfg: &Config) -> std::path::PathBuf {
    std::env::var("BESPOKE_SKILL_STORE")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| cfg.state_dir.join("skill-records.json"))
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

/// The skill-record workflow verbs (DESIGN §§3–6, §8):
/// skill-ingest / skill-reconcile / skill-eval / skill-validate
/// / skill-benchmark / skill-transition / skill-export /
/// skill-bundles / skill-sign / skill-verify-signature /
/// skill-show / skill-list / plugin-scaffold / plugin-card.
/// Each loads the store, acts, and saves it back.
fn skillstore_cli(cfg: &Config, cmd: &str, args: &[String]) -> ExitCode {
    use bespoke::skillstore;
    let path = store_path(cfg);
    let mut store = match skillstore::load_store(&path) {
        Ok(store) => store,
        Err(e) => return usage_fail(&e),
    };
    let today = today();
    let finish =
        |store: &serde_json::Value, result: Result<serde_json::Value, String>| -> ExitCode {
            match result {
                Ok(value) => {
                    if let Err(e) = skillstore::save_store(&path, store) {
                        return usage_fail(&e);
                    }
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&value).unwrap_or_default()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => usage_fail(&e),
            }
        };
    match cmd {
        "skill-ingest" => {
            let Some(target) = args.first() else {
                return usage_fail("skill-ingest needs a skill tree or source root");
            };
            let source = flag_value(args, "--source").unwrap_or_else(|| "hatch".to_string());
            let target_path = std::path::Path::new(target);
            let result = if target_path.join("SKILL.md").is_file() {
                skillstore::ingest_skill(&mut store, target_path, &source, "skill-ingest", &today)
            } else {
                Ok(skillstore::ingest_root(
                    &mut store,
                    target_path,
                    &source,
                    "skill-ingest",
                    &today,
                ))
            };
            finish(&store, result)
        }
        "skill-reconcile" => {
            let mut sources: Vec<(String, std::path::PathBuf)> = Vec::new();
            let mut i = 0;
            while i < args.len() {
                if args[i] == "--source" {
                    let Some(v) = args.get(i + 1) else {
                        return usage_fail("--source needs name=path");
                    };
                    let Some((name, root)) = v.split_once('=') else {
                        return usage_fail("--source needs name=path");
                    };
                    sources.push((name.to_string(), std::path::PathBuf::from(root)));
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if sources.is_empty() {
                return usage_fail("skill-reconcile needs at least one --source name=path");
            }
            let report = skillstore::reconcile(&mut store, &sources, &today);
            if let Some(report_path) = flag_value(args, "--report") {
                let text = serde_json::to_string_pretty(&report).unwrap_or_default();
                if let Err(e) = std::fs::write(&report_path, text) {
                    return usage_fail(&format!("reconcile report write: {e}"));
                }
            }
            finish(&store, Ok(report))
        }
        "skill-eval" => {
            let Some(name) = args.first() else {
                return usage_fail("skill-eval needs a skill name");
            };
            let result = skillstore::eval_skill(&mut store, name, &today);
            finish(&store, result)
        }
        "skill-validate" => {
            let Some(name) = args.first() else {
                return usage_fail("skill-validate needs a skill name");
            };
            let report = flag_value(args, "--skillspector").and_then(|file| {
                std::fs::read_to_string(&file)
                    .ok()
                    .and_then(|text| serde_json::from_str(&text).ok())
            });
            let result =
                skillstore::validate_skill(&mut store, name, &today, report.as_ref(), &today);
            finish(&store, result)
        }
        "skill-benchmark" => {
            if args.first().map(String::as_str) != Some("record") {
                return usage_fail("skill-benchmark needs the `record` sub-verb");
            }
            let Some(file) = args.get(1) else {
                return usage_fail("skill-benchmark record needs a report file");
            };
            let report: Result<serde_json::Value, String> = std::fs::read_to_string(file)
                .map_err(|e| format!("benchmark report read: {e}"))
                .and_then(|text| {
                    serde_json::from_str(&text).map_err(|e| format!("benchmark report parse: {e}"))
                });
            let result = report.and_then(|report| {
                let name = report["skill_name"].as_str().unwrap_or("").to_string();
                if name.is_empty() {
                    return Err(
                        "benchmark-report-refused: report carries no skill_name".to_string()
                    );
                }
                skillstore::record_benchmark(&mut store, &name, &report, &today)
            });
            finish(&store, result)
        }
        "skill-transition" => {
            let (Some(name), Some(to)) = (args.first(), args.get(1)) else {
                return usage_fail("skill-transition needs a name and a target state");
            };
            let reason = flag_value(args, "--reason").unwrap_or_default();
            let actor = flag_value(args, "--actor").unwrap_or_else(|| "operator".to_string());
            let result = skillstore::transition(&mut store, name, to, &actor, &reason, &today);
            finish(&store, result)
        }
        "skill-export" => {
            let out = flag_value(args, "--out")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| cfg.state_dir.join("export"));
            let result = skillstore::export_store(&mut store, &out, &today);
            finish(&store, result)
        }
        "skill-bundles" => {
            let out = flag_value(args, "--out")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| cfg.state_dir.join("bundles"));
            let result = skillstore::export_access_bundles(&store, &out);
            finish(&store, result)
        }
        "skill-sign" => {
            let Some(name) = args.first() else {
                return usage_fail("skill-sign needs a skill name");
            };
            let need = |flag: &str| -> Result<String, String> {
                flag_value(args, flag).ok_or_else(|| format!("skill-sign needs {flag}"))
            };
            let result = (|| -> Result<serde_json::Value, String> {
                let out = flag_value(args, "--out")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| cfg.state_dir.join("published"));
                skillstore::sign_record(
                    &mut store,
                    name,
                    std::path::Path::new(&need("--model-signing")?),
                    std::path::Path::new(&need("--key")?),
                    std::path::Path::new(&need("--cert")?),
                    std::path::Path::new(&need("--chain")?),
                    &need("--root-fingerprint")?,
                    &[],
                    &out,
                    &today,
                )
            })();
            finish(&store, result)
        }
        "skill-verify-signature" => {
            let Some(name) = args.first() else {
                return usage_fail("skill-verify-signature needs a skill name");
            };
            let result = (|| -> Result<serde_json::Value, String> {
                let binary = flag_value(args, "--model-signing")
                    .ok_or_else(|| "skill-verify-signature needs --model-signing".to_string())?;
                let chain = flag_value(args, "--chain")
                    .ok_or_else(|| "skill-verify-signature needs --chain".to_string())?;
                let record = &store["records"][name];
                let dir = record["signature"]["signed_snapshot"]
                    .as_str()
                    .ok_or_else(|| format!("verify-refused: {name} has no signed snapshot"))?
                    .to_string();
                let dir_path = std::path::PathBuf::from(&dir);
                let out = skillstore::verify_signature(
                    std::path::Path::new(&binary),
                    &dir_path,
                    &dir_path.join("skill.oms.sig"),
                    std::path::Path::new(&chain),
                )?;
                Ok(serde_json::json!({"verified": true, "output": out}))
            })();
            // Restamp verified_date ONLY from a verify run's
            // result (DESIGN §6).
            if result.is_ok()
                && let Some(record) = store["records"]
                    .as_object_mut()
                    .and_then(|o| o.get_mut(name))
            {
                record["signature"]["verified_date"] = serde_json::json!(today);
            }
            finish(&store, result)
        }
        "skill-show" => {
            let Some(name) = args.first() else {
                return usage_fail("skill-show needs a skill name");
            };
            let value = store["records"].get(name).cloned();
            match value {
                Some(record) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&record).unwrap_or_default()
                    );
                    ExitCode::SUCCESS
                }
                None => usage_fail(&format!("no-such-record: {name}")),
            }
        }
        "skill-list" => {
            let names: Vec<String> = store["records"]
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"count": names.len(), "names": names})
                )
                .unwrap_or_default()
            );
            ExitCode::SUCCESS
        }
        "plugin-scaffold" => {
            let Some(name) = args.first() else {
                return usage_fail("plugin-scaffold needs a plugin name");
            };
            let target = flag_value(args, "--target").unwrap_or_else(|| "claude-code".to_string());
            let out = flag_value(args, "--out")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| cfg.state_dir.join("plugins"));
            let label = flag_value(args, "--label").unwrap_or_else(|| "nsfw".to_string());
            let result = skillstore::scaffold_plugin(&out, name, &target).and_then(|report| {
                let targets: Vec<String> = skillstore::PLUGIN_TARGETS
                    .iter()
                    .map(|t| t.to_string())
                    .collect();
                skillstore::register_plugin(&mut store, name, &label, &targets, &today)?;
                Ok(report)
            });
            finish(&store, result)
        }
        "plugin-card" => {
            let Some(name) = args.first() else {
                return usage_fail("plugin-card needs a plugin name");
            };
            match store["records"].get(name) {
                Some(record) => {
                    let card = skillstore::build_plugin_card(record);
                    let issues = skillstore::validate_plugin_card(&card);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(
                            &serde_json::json!({"card": card, "issues": issues})
                        )
                        .unwrap_or_default()
                    );
                    ExitCode::SUCCESS
                }
                None => usage_fail(&format!("no-such-record: {name}")),
            }
        }
        other => usage_fail(&format!("unknown skillstore verb: {other}")),
    }
}

fn cli(cfg: Config, cmd: &str, args: &[String]) -> ExitCode {
    if cmd.starts_with("skill-") || cmd.starts_with("plugin-") {
        return skillstore_cli(&cfg, cmd, args);
    }
    let result = match cmd {
        "census" => ops::fleet_census(&cfg),
        "verify" => match args.first() {
            Some(member) => ops::card_verify(&cfg, &serde_json::json!({"member": member})),
            None => return usage_fail("verify needs a member name"),
        },
        "regenerate" => match args.first() {
            Some(member) => ops::card_regenerate(&cfg, &serde_json::json!({"member": member})),
            None => return usage_fail("regenerate needs a member name"),
        },
        "skills" => ops::skill_census(&cfg),
        "skill-verify" => match args.first() {
            Some(skill) => ops::skill_verify(&cfg, &serde_json::json!({"skill": skill})),
            None => return usage_fail("skill-verify needs a skill name"),
        },
        "adapt-verify" => match args.first() {
            Some(skill) => {
                let mut payload = serde_json::json!({"skill": skill});
                let mut j = 1;
                while j < args.len() {
                    let Some(v) = args.get(j + 1) else {
                        return usage_fail(&format!("{} needs a value", args[j]));
                    };
                    match args[j].as_str() {
                        "--record" => payload["record"] = serde_json::json!(v),
                        "--source-key" => payload["source_key"] = serde_json::json!(v),
                        other => {
                            return usage_fail(&format!("unknown adapt-verify flag: {other}"));
                        }
                    }
                    j += 2;
                }
                ops::adapt_verify(&cfg, &payload)
            }
            None => return usage_fail("adapt-verify needs a skill name"),
        },
        "artifact-register" => match args.first() {
            Some(file) => match std::fs::read_to_string(file) {
                Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                    Ok(payload) => ops::artifact_register(&cfg, &payload),
                    Err(e) => {
                        return usage_fail(&format!(
                            "artifact-register: {file} is not valid JSON: {e}"
                        ));
                    }
                },
                Err(e) => {
                    return usage_fail(&format!("artifact-register: cannot read {file}: {e}"));
                }
            },
            None => return usage_fail("artifact-register needs a card JSON file"),
        },
        "artifact-verify" => match args.first() {
            Some(id) => ops::artifact_card_verify(&cfg, &serde_json::json!({"id": id})),
            None => return usage_fail("artifact-verify needs an artefact id"),
        },
        "artifact-gates" => match args.first() {
            Some(id) => {
                let mut payload = serde_json::json!({"id": id});
                let mut j = 1;
                while j < args.len() {
                    let Some(v) = args.get(j + 1) else {
                        return usage_fail(&format!("{} needs a value", args[j]));
                    };
                    match args[j].as_str() {
                        "--receipt" => match std::fs::read_to_string(v) {
                            Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                                Ok(receipt) => payload["submit"] = receipt,
                                Err(e) => {
                                    return usage_fail(&format!(
                                        "artifact-gates: {v} is not valid JSON: {e}"
                                    ));
                                }
                            },
                            Err(e) => {
                                return usage_fail(&format!(
                                    "artifact-gates: cannot read {v}: {e}"
                                ));
                            }
                        },
                        other => {
                            return usage_fail(&format!("unknown artifact-gates flag: {other}"));
                        }
                    }
                    j += 2;
                }
                ops::artifact_gate_status(&cfg, &payload)
            }
            None => return usage_fail("artifact-gates needs an artefact id"),
        },
        "artifact-reconcile" => {
            let roots: Vec<serde_json::Value> = args.iter().map(|a| serde_json::json!(a)).collect();
            ops::artifact_reconcile(&cfg, &serde_json::json!({"roots": roots}))
        }
        "task-contract" => match args.first() {
            Some(file) => match std::fs::read_to_string(file) {
                Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
                    Ok(contract) => {
                        ops::task_contract_check(&cfg, &serde_json::json!({"contract": contract}))
                    }
                    Err(e) => {
                        return usage_fail(&format!(
                            "task-contract: {file} is not valid JSON: {e}"
                        ));
                    }
                },
                Err(e) => {
                    return usage_fail(&format!("task-contract: cannot read {file}: {e}"));
                }
            },
            None => return usage_fail("task-contract needs a contract JSON file"),
        },
        "task-run" => match args.first() {
            Some(id) => {
                let mut payload = serde_json::json!({"task_id": id});
                let mut j = 1;
                while j < args.len() {
                    let Some(v) = args.get(j + 1) else {
                        return usage_fail(&format!("{} needs a value", args[j]));
                    };
                    match args[j].as_str() {
                        "--peer-store-dir" => payload["peer_store_dir"] = serde_json::json!(v),
                        other => {
                            return usage_fail(&format!("unknown task-run flag: {other}"));
                        }
                    }
                    j += 2;
                }
                ops::task_run_check(&cfg, &payload)
            }
            None => return usage_fail("task-run needs a task id"),
        },
        "skills-list" => {
            let mut params = serde_json::json!({});
            match args {
                [] => {}
                [flag, value] if flag == "--cursor" => {
                    params["cursor"] = serde_json::json!(value);
                }
                _ => return usage_fail("skills-list takes [--cursor C]"),
            }
            skillserve::list_cli(&cfg, &params)
        }
        "skills-get" => match args.first() {
            Some(uri) => skillserve::get_cli(&cfg, &serde_json::json!({"uri": uri})),
            None => return usage_fail("skills-get needs a skill URI"),
        },
        "drift" => {
            let live = args.iter().any(|a| a == "--live");
            ops::drift_report(&cfg, &serde_json::json!({"live": live}))
        }
        "events" => events::list_cli(&cfg, &serde_json::json!({})),
        "events-poll" => {
            let Some(name) = args.first() else {
                return usage_fail("events-poll needs an event name (see: bespoke events)");
            };
            let mut payload = serde_json::json!({"name": name});
            let mut j = 1;
            while j < args.len() {
                let Some(v) = args.get(j + 1) else {
                    return usage_fail(&format!("{} needs a value", args[j]));
                };
                match args[j].as_str() {
                    "--member" => {
                        payload["arguments"] = serde_json::json!({"member": v});
                    }
                    "--cursor" => payload["cursor"] = serde_json::json!(v),
                    "--max-events" => {
                        let Ok(n) = v.parse::<u64>() else {
                            return usage_fail("--max-events must be a positive integer");
                        };
                        payload["maxEvents"] = serde_json::json!(n);
                    }
                    "--max-age-ms" => {
                        let Ok(n) = v.parse::<u64>() else {
                            return usage_fail("--max-age-ms must be a non-negative integer");
                        };
                        payload["maxAgeMs"] = serde_json::json!(n);
                    }
                    other => return usage_fail(&format!("unknown events-poll flag: {other}")),
                }
                j += 2;
            }
            events::poll_cli(&cfg, &payload)
        }
        "skill-trim" => match args.first() {
            Some(skill) => match trim_args("skill", skill, &args[1..]) {
                Ok(a) => trim::skill_trim(&cfg, &a),
                Err(code) => return code,
            },
            None => return usage_fail("skill-trim needs a skill name or path"),
        },
        "tree-trim" => match args.first() {
            Some(path) => match trim_args("path", path, &args[1..]) {
                Ok(a) => trim::tree_trim(&cfg, &a),
                Err(code) => return code,
            },
            None => return usage_fail("tree-trim needs a path"),
        },
        "registry-verify" => return registry_verify(args),
        "catalogue" => ops::catalogue_status(&cfg),
        "catalogue-queue" => {
            let (Some(entry), Some(kind), Some(evidence)) =
                (args.first(), args.get(1), args.get(2))
            else {
                return usage_fail("catalogue-queue needs an entry, a change kind, and evidence");
            };
            let mut payload = serde_json::json!({
                "entry": entry, "kind": kind, "evidence": evidence,
            });
            let mut j = 3;
            while j < args.len() {
                match args[j].as_str() {
                    "--summary" => {
                        let Some(v) = args.get(j + 1) else {
                            return usage_fail("--summary needs a value");
                        };
                        payload["summary"] = serde_json::json!(v);
                        j += 2;
                    }
                    "--proposed-ref" => {
                        let Some(v) = args.get(j + 1) else {
                            return usage_fail("--proposed-ref needs a value");
                        };
                        payload["proposed_ref"] = serde_json::json!(v);
                        j += 2;
                    }
                    "--proposed-path" => {
                        let Some(v) = args.get(j + 1) else {
                            return usage_fail("--proposed-path needs a value");
                        };
                        payload["proposed_path"] = serde_json::json!(v);
                        j += 2;
                    }
                    other => return usage_fail(&format!("unknown catalogue-queue flag: {other}")),
                }
            }
            ops::catalogue_queue(&cfg, &payload)
        }
        "catalogue-enrol" => {
            let (Some(queue_id), Some(new_ref)) = (args.first(), args.get(1)) else {
                return usage_fail("catalogue-enrol needs a queue id and a new ref");
            };
            let mut evidence = serde_json::Map::new();
            let mut j = 2;
            while j < args.len() {
                if args[j] != "--gate" {
                    return usage_fail("catalogue-enrol accepts only --gate <gate>=<evidence>");
                }
                let Some(pair) = args.get(j + 1) else {
                    return usage_fail("--gate needs a <gate>=<evidence> value");
                };
                let Some((gate, text)) = pair.split_once('=') else {
                    return usage_fail("--gate value must be <gate>=<evidence>");
                };
                evidence.insert(gate.to_string(), serde_json::json!(text));
                j += 2;
            }
            ops::catalogue_enrol(
                &cfg,
                &serde_json::json!({
                    "queue_id": queue_id, "new_ref": new_ref,
                    "gate_evidence": evidence,
                }),
            )
        }
        other => return usage_fail(&format!("unknown command: {other}")),
    };
    match result {
        Ok(payload) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_default()
            );
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!(
                "{}",
                serde_json::json!({"error": {"code": failure.code, "message": failure.message}})
            );
            ExitCode::FAILURE
        }
    }
}

/// Wire the serve loop: the era guard owns stdio, the SDK
/// service sits behind an in-process duplex, and a pump copies
/// its responses back to stdout (the fleet pattern).
fn serve(cfg: Config) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("bespoke: cannot start runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(cfg)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("bespoke: serve loop ended: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cfg: Config) -> std::io::Result<()> {
    let (client_side, server_side) = tokio::io::duplex(DUPLEX_BUFFER_BYTES);
    let (server_read, server_write) = tokio::io::split(server_side);
    let (client_read, client_write) = tokio::io::split(client_side);
    let stdout: guard::SharedStdout = Arc::new(Mutex::new(tokio::io::stdout()));

    let ordering = guard::Ordering::new();
    let handler = server::BespokeServer::new(cfg);
    let serve = tokio::spawn(async move {
        let transport = AsyncRwTransport::new_server(server_read, server_write);
        match handler.serve(transport).await {
            Ok(running) => running
                .waiting()
                .await
                .map(|_| ())
                .map_err(|e| std::io::Error::other(e.to_string())),
            Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => Ok(()),
            Err(e) => Err(std::io::Error::other(e.to_string())),
        }
    });
    let mut pump = tokio::spawn(guard::pump(
        client_read,
        Arc::clone(&stdout),
        Arc::clone(&ordering),
    ));

    let guard_result = guard::run(tokio::io::stdin(), client_write, stdout, ordering).await;
    let serve_result = match serve.await {
        Ok(result) => result,
        Err(e) => Err(std::io::Error::other(e.to_string())),
    };
    if tokio::time::timeout(std::time::Duration::from_secs(2), &mut pump)
        .await
        .is_err()
    {
        pump.abort();
    }
    guard_result.and(serve_result)
}
