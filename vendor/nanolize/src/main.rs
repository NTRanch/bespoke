//! nanolize — the estate's nano-freeze/1 verifier toolset (Rust CLI).
//!
//! Clean-room build from the protocol as the estate has practised it
//! (skill `local-nanolize-run`, protocol nano-freeze/1). This binary
//! is a thin shell over the `nanolize` library crate (src/ops.rs):
//! argument parsing, summary printing, and exit-code mapping live
//! here; every operation lives in the library, where fleet consumers
//! (gunsmith/bespoke trim tools, bloch memory-trim) call the same
//! functions. Subcommands:
//!
//!   sizecensus  source-token census per capability and per tree
//!   knockout    per-capability fault-disable census on the original
//!   freeze      snapshot a check suite under verifier control
//!   verify      run frozen checks against a candidate (sentinel pair)
//!   report      delivery report: verdict + size comparison
//!
//! All output artefacts are deterministic JSON (sorted keys); the
//! human-readable lines on stdout are a summary of the same numbers.
//! Exit codes: 0 success; freeze refusals 1; verify verdicts map to
//! 0 (Succeeded) / 3 (Completed with gaps) / 4 (Delivered with
//! failures) / 5 (INVALID), as in the practised protocol.

use nanolize::ops::{
    self, FreezeRequest, KnockoutRequest, OpError, OpOutcome, ReportRequest, SizeCensusRequest,
    VerifyRequest,
};
use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

struct Args {
    positional: Vec<String>,
    opts: BTreeMap<String, Vec<String>>,
}

impl Args {
    fn parse(rest: &[String]) -> Result<Args, String> {
        let mut positional = Vec::new();
        let mut opts: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut i = 0;
        while i < rest.len() {
            let a = &rest[i];
            if let Some(name) = a.strip_prefix("--") {
                if i + 1 >= rest.len() {
                    return Err(format!("--{name} needs a value"));
                }
                opts.entry(name.to_string())
                    .or_default()
                    .push(rest[i + 1].clone());
                i += 2;
            } else {
                positional.push(a.clone());
                i += 1;
            }
        }
        Ok(Args { positional, opts })
    }
    fn req(&self, name: &str) -> Result<String, String> {
        self.opts
            .get(name)
            .and_then(|v| v.last())
            .cloned()
            .ok_or_else(|| format!("--{name} is required"))
    }
    fn opt(&self, name: &str) -> Option<String> {
        self.opts.get(name).and_then(|v| v.last()).cloned()
    }
}

fn python_arg(args: &Args) -> String {
    args.opt("python").unwrap_or_else(|| "python3".to_string())
}

fn timeout_arg(args: &Args) -> u64 {
    args.opt("timeout")
        .and_then(|v| v.parse().ok())
        .unwrap_or(600)
}

fn cmd_sizecensus(args: &Args) -> Result<OpOutcome, OpError> {
    ops::size_census(&SizeCensusRequest {
        repo: PathBuf::from(args.req("repo")?),
        capabilities: PathBuf::from(args.req("capabilities")?),
        out: PathBuf::from(args.req("out")?),
        checks_dir: args.opt("checks-dir"),
    })
}

fn cmd_knockout(args: &Args) -> Result<OpOutcome, OpError> {
    ops::knockout(&KnockoutRequest {
        repo: PathBuf::from(args.req("repo")?),
        capabilities: PathBuf::from(args.req("capabilities")?),
        out: PathBuf::from(args.req("out")?),
        checks_dir: args.opt("checks-dir"),
        python: python_arg(args),
        timeout_secs: timeout_arg(args),
    })
}

fn cmd_freeze(args: &Args) -> Result<OpOutcome, OpError> {
    ops::freeze(&FreezeRequest {
        repo: PathBuf::from(args.req("repo")?),
        capabilities: PathBuf::from(args.req("capabilities")?),
        knockout_report: PathBuf::from(args.req("knockout-report")?),
        out_dir: PathBuf::from(args.req("out")?),
        checks_dir: args.opt("checks-dir"),
        python: python_arg(args),
        timeout_secs: timeout_arg(args),
        runs: args.opt("runs").and_then(|v| v.parse().ok()).unwrap_or(2),
    })
}

fn cmd_verify(args: &Args) -> Result<OpOutcome, OpError> {
    if let Some(report_path) = args.opt("validate-pass") {
        let candidate = PathBuf::from(args.req("candidate")?);
        return ops::verify_validate_pass(&candidate, &PathBuf::from(report_path));
    }
    ops::verify(&VerifyRequest {
        freeze_dir: PathBuf::from(args.req("freeze")?),
        candidate: PathBuf::from(args.req("candidate")?),
        out: PathBuf::from(args.req("out")?),
        python: python_arg(args),
        timeout_secs: timeout_arg(args),
        runner_cmd: args.opt("runner-cmd").map(|s| ops::split_cmd(&s)),
    })
}

fn cmd_report(args: &Args) -> Result<OpOutcome, OpError> {
    ops::report(&ReportRequest {
        original: PathBuf::from(args.req("original")?),
        candidate: PathBuf::from(args.req("candidate")?),
        capabilities: PathBuf::from(args.req("capabilities")?),
        verify_report: PathBuf::from(args.req("verify-report")?),
        out: PathBuf::from(args.req("out")?),
        checks_dir: args.opt("checks-dir"),
    })
}

const USAGE: &str = "\
nanolize — nano-freeze/1 verifier toolset

USAGE:
  nanolize sizecensus --repo DIR --capabilities FILE --out REPORT.json [--checks-dir checks]
  nanolize knockout   --repo DIR --capabilities FILE --out REPORT.json [--checks-dir checks]
  nanolize freeze     --repo DIR --capabilities FILE --knockout-report FILE --out FREEZE_DIR [--runs 2]
  nanolize verify     --freeze FREEZE_DIR --candidate DIR --out REPORT.json [--runner-cmd CMD]
  nanolize verify     --validate-pass REPORT.json --candidate DIR
  nanolize report     --original DIR --candidate DIR --capabilities FILE --verify-report FILE --out REPORT.json

Common options: --python PATH (default python3), --timeout SECONDS (default 600).
Verdicts: Succeeded / Completed with gaps / Delivered with failures / INVALID.
";

fn main() -> ExitCode {
    let argv: Vec<String> = env::args().collect();
    if argv.len() < 2 {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    }
    let cmd = argv[1].as_str();
    if cmd == "--help" || cmd == "-h" || cmd == "help" {
        print!("{USAGE}");
        return ExitCode::from(0);
    }
    let args = match Args::parse(&argv[2..]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("nanolize: {e}");
            return ExitCode::from(2);
        }
    };
    if !args.positional.is_empty() {
        eprintln!(
            "nanolize: unexpected positional arguments: {:?}",
            args.positional
        );
        return ExitCode::from(2);
    }
    let result = match cmd {
        "sizecensus" => cmd_sizecensus(&args),
        "knockout" => cmd_knockout(&args),
        "freeze" => cmd_freeze(&args),
        "verify" => cmd_verify(&args),
        "report" => cmd_report(&args),
        other => {
            eprintln!("nanolize: unknown subcommand {other}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(outcome) => {
            println!("{}", outcome.summary);
            ExitCode::from(outcome.code as u8)
        }
        Err(OpError::Refused(msg)) => {
            eprintln!("freeze: REFUSED — {msg}");
            ExitCode::from(1)
        }
        Err(OpError::Failed(msg)) => {
            eprintln!("nanolize: {msg}");
            ExitCode::from(1)
        }
    }
}
