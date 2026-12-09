//! Pilot re-proof through the library API: verify the bunker
//! pilot candidate against its freeze, validate the pass binding,
//! and produce the delivery report — the same artefacts the CLI
//! gate produced, driven at function grain. Used by the absorption
//! gate (ABSORPTION.md); not part of the shipped surface.
//!
//! USAGE: pilot_reproof --freeze DIR --candidate DIR --original DIR
//!        --capabilities FILE --work DIR

use nanolize::ops::{self, ReportRequest, VerifyRequest};
use std::path::PathBuf;

fn arg(args: &[String], name: &str) -> PathBuf {
    let pos = args
        .iter()
        .position(|a| a == name)
        .unwrap_or_else(|| panic!("{name} is required"));
    PathBuf::from(
        args.get(pos + 1)
            .unwrap_or_else(|| panic!("{name} needs a value")),
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let freeze_dir = arg(&args, "--freeze");
    let candidate = arg(&args, "--candidate");
    let original = arg(&args, "--original");
    let capabilities = arg(&args, "--capabilities");
    let work = arg(&args, "--work");
    std::fs::create_dir_all(&work).unwrap();

    let verify = ops::verify(&VerifyRequest {
        freeze_dir,
        candidate: candidate.clone(),
        out: work.join("verify.json"),
        ..Default::default()
    })
    .expect("verify operation");
    println!("{}", verify.summary);
    println!(
        "candidate_hash: {}",
        verify
            .report
            .get("candidate_hash")
            .and_then(|h| h.as_str())
            .unwrap_or("?")
    );
    println!(
        "manifest_hash: {}",
        verify
            .report
            .get("manifest_hash")
            .and_then(|h| h.as_str())
            .unwrap_or("?")
    );

    let bind = ops::verify_validate_pass(&candidate, &work.join("verify.json"))
        .expect("validate-pass operation");
    println!("{} (code {})", bind.summary, bind.code);

    let delivery = ops::report(&ReportRequest {
        original,
        candidate,
        capabilities,
        verify_report: work.join("verify.json"),
        out: work.join("delivery.json"),
        checks_dir: None,
    })
    .expect("report operation");
    println!("{}", delivery.summary);
    std::process::exit(verify.code);
}
