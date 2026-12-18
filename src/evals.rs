//! The evals structural checker (NVIDIA standards adaptation
//! plan §1.5 and §5.1; ruling D4): a skill's `evals/` task set,
//! checked structurally — presence, the agentskills.io shape,
//! the estate minimum, and the structural half of the
//! dataset-sufficiency policy.
//!
//! What this checker is: a gate over the dataset's *shape*. It
//! never runs a case and never grades an output. The run-side
//! half of sufficiency (the Wilson pass-rate interval over
//! paired runs) belongs to the estate eval runner (plan §5.2),
//! which does not exist yet — so `sufficiency_structure_met`
//! in the report means exactly the structural prerequisites
//! (case count, a negative case), never a measured benchmark.
//!
//! Negative case (the format's own markers): a case whose
//! `expected_skill` is null, or whose `should_trigger` is
//! false — a case that exists to prove the skill does not
//! fire, or does not fire wrongly.
//!
//! Bounds: the dataset file is read only when its metadata
//! length is at most `EVALS_FILE_BYTES_MAX`; per-case issue
//! reports are capped at `ISSUES_MAX` so a hostile dataset
//! cannot make the report itself unbounded.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Value, json};

/// D4's estate minimum: cases per dataset.
pub const EVALS_CASES_MIN: usize = 5;
/// dataset-sufficiency-v1's structural case count (plan §1.5).
pub const EVALS_CASES_SUFFICIENCY: usize = 10;
/// Hard bound on cases examined per dataset.
pub const EVALS_CASES_MAX: usize = 10_000;
/// Hard bound on the dataset file's size, in bytes (4 MiB).
pub const EVALS_FILE_BYTES_MAX: u64 = 4 * 1024 * 1024;
/// Cap on issues carried in one report.
pub const ISSUES_MAX: usize = 64;

fn push_issue(issues: &mut Vec<String>, issue: String) {
    if issues.len() < ISSUES_MAX {
        issues.push(issue);
    } else if issues.len() == ISSUES_MAX {
        issues.push("further issues suppressed (report bound)".to_string());
    }
}

/// Check one skill directory's `evals/` set. `expected_name`
/// is the skill's census name; the dataset's `skill_name` must
/// match it. The report is data, not a verdict channel:
/// callers surface it whole beside the skill's census entry.
pub fn check_evals(skill_dir: &Path, expected_name: &str) -> Value {
    let mut issues: Vec<String> = Vec::new();
    let path = skill_dir.join("evals").join("evals.json");
    if !path.is_file() {
        push_issue(&mut issues, "evals/evals.json absent".to_string());
        return report(expected_name, false, &issues, 0, 0);
    }
    let Some(doc) = read_dataset(&path, &mut issues) else {
        return report(expected_name, true, &issues, 0, 0);
    };
    check_skill_name(&doc, expected_name, &mut issues);
    let (case_count, negative_count) = match doc.get("evals").and_then(Value::as_array) {
        Some(cases) => check_cases(cases, &mut issues),
        None => {
            push_issue(
                &mut issues,
                "top-level `evals` is missing or not an array".to_string(),
            );
            (0, 0)
        }
    };
    if case_count < EVALS_CASES_MIN {
        push_issue(
            &mut issues,
            format!("case_count {case_count} is below the estate minimum {EVALS_CASES_MIN} (D4)"),
        );
    }
    if case_count > 0 && negative_count == 0 {
        push_issue(
            &mut issues,
            "no negative case (a case with `expected_skill` null or `should_trigger` false)"
                .to_string(),
        );
    }
    report(expected_name, true, &issues, case_count, negative_count)
}

/// Read and parse the dataset file, bounded by metadata size.
/// Every failure is a named issue and a `None` return; this
/// function never panics on external data.
fn read_dataset(path: &Path, issues: &mut Vec<String>) -> Option<Value> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            push_issue(issues, format!("evals/evals.json unreadable: {e}"));
            return None;
        }
    };
    if meta.len() > EVALS_FILE_BYTES_MAX {
        push_issue(
            issues,
            format!(
                "evals/evals.json is {} bytes (bound {EVALS_FILE_BYTES_MAX})",
                meta.len()
            ),
        );
        return None;
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            push_issue(issues, format!("evals/evals.json unreadable: {e}"));
            return None;
        }
    };
    let text = match String::from_utf8(bytes) {
        Ok(t) => t,
        Err(e) => {
            push_issue(issues, format!("evals/evals.json is not UTF-8: {e}"));
            return None;
        }
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(doc) if doc.is_object() => Some(doc),
        Ok(_) => {
            push_issue(
                issues,
                "evals.json top level is not a JSON object".to_string(),
            );
            None
        }
        Err(e) => {
            push_issue(issues, format!("evals/evals.json does not parse: {e}"));
            None
        }
    }
}

fn check_skill_name(doc: &Value, expected_name: &str, issues: &mut Vec<String>) {
    match doc.get("skill_name") {
        None => push_issue(issues, "top-level `skill_name` missing".to_string()),
        Some(Value::String(name)) if name == expected_name => {}
        Some(Value::String(name)) => push_issue(
            issues,
            format!("`skill_name` {name} != skill directory {expected_name}"),
        ),
        Some(_) => push_issue(issues, "`skill_name` is not a string".to_string()),
    }
}

/// Per-case shape checks. Returns (case_count, negative_count).
fn check_cases(cases: &[Value], issues: &mut Vec<String>) -> (usize, usize) {
    if cases.len() > EVALS_CASES_MAX {
        push_issue(
            issues,
            format!(
                "case count {} exceeds the bound {EVALS_CASES_MAX}",
                cases.len()
            ),
        );
    }
    let mut ids: BTreeSet<String> = BTreeSet::new();
    let mut negatives = 0usize;
    for (index, case) in cases.iter().enumerate() {
        check_case(index, case, &mut ids, issues);
        if is_negative(case) {
            negatives += 1;
        }
    }
    (cases.len(), negatives)
}

fn check_case(index: usize, case: &Value, ids: &mut BTreeSet<String>, issues: &mut Vec<String>) {
    let Some(obj) = case.as_object() else {
        push_issue(issues, format!("case at index {index} is not an object"));
        return;
    };
    match obj.get("id") {
        None => push_issue(issues, format!("case at index {index} has no `id`")),
        Some(id) => {
            let key = match id {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => {
                    push_issue(
                        issues,
                        format!("case at index {index} has a non-string/non-integer `id`"),
                    );
                    return;
                }
            };
            if !ids.insert(key.clone()) {
                push_issue(issues, format!("duplicate case `id` {key}"));
            }
        }
    }
    for field in ["prompt", "expected_output"] {
        let ok = obj
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !ok {
            push_issue(
                issues,
                format!("case at index {index} has no non-empty `{field}`"),
            );
        }
    }
    if let Some(assertions) = obj.get("assertions")
        && (!assertions.is_array()
            || assertions
                .as_array()
                .is_some_and(|a| a.iter().any(|x| !x.is_string())))
    {
        push_issue(
            issues,
            format!("case at index {index} has `assertions` that are not an array of strings"),
        );
    }
}

/// A case is negative when the format says the skill must not
/// be the one that fires: `expected_skill` explicitly null, or
/// `should_trigger` explicitly false.
fn is_negative(case: &Value) -> bool {
    matches!(case.get("expected_skill"), Some(Value::Null))
        || matches!(case.get("should_trigger"), Some(Value::Bool(false)))
}

fn report(
    skill: &str,
    present: bool,
    issues: &[String],
    case_count: usize,
    negative_count: usize,
) -> Value {
    let estate_minimum_met = present && case_count >= EVALS_CASES_MIN && negative_count >= 1;
    let sufficiency_structure_met = case_count >= EVALS_CASES_SUFFICIENCY && negative_count >= 1;
    json!({
        "skill": skill,
        "present": present,
        "valid": present && estate_minimum_met && issues.is_empty(),
        "issues": issues,
        "case_count": case_count,
        "negative_count": negative_count,
        "estate_minimum_met": estate_minimum_met,
        "sufficiency_structure_met": sufficiency_structure_met,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Build a fixture skill dir under the OS temp dir; the
    /// caller removes it. Unique per test + pid so parallel
    /// tests never share a fixture.
    fn fixture(test: &str, dataset: Option<Value>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("evals-check-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("evals")).unwrap();
        if let Some(doc) = dataset {
            std::fs::write(
                dir.join("evals").join("evals.json"),
                serde_json::to_string(&doc).unwrap(),
            )
            .unwrap();
        }
        dir
    }

    fn case(id: i64, negative: &str) -> Value {
        let mut case = json!({
            "id": id,
            "prompt": format!("prompt {id}"),
            "expected_output": format!("expected {id}"),
        });
        match negative {
            "null-skill" => case["expected_skill"] = Value::Null,
            "no-trigger" => case["should_trigger"] = json!(false),
            _ => case["expected_skill"] = json!("fixture-skill"),
        }
        case
    }

    fn dataset(cases: Vec<Value>) -> Value {
        json!({"skill_name": "fixture-skill", "evals": cases})
    }

    #[test]
    fn conforming_five_cases_pass() {
        let cases: Vec<Value> = (1..=5)
            .map(|i| case(i, if i == 5 { "null-skill" } else { "positive" }))
            .collect();
        let dir = fixture("conforming", Some(dataset(cases)));
        let report = check_evals(&dir, "fixture-skill");
        assert_eq!(report["valid"], json!(true), "{report}");
        assert_eq!(report["case_count"], json!(5));
        assert_eq!(report["negative_count"], json!(1));
        assert_eq!(report["estate_minimum_met"], json!(true));
        assert_eq!(report["sufficiency_structure_met"], json!(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ten_cases_meet_sufficiency_structure() {
        let cases: Vec<Value> = (1..=10)
            .map(|i| case(i, if i == 10 { "no-trigger" } else { "positive" }))
            .collect();
        let dir = fixture("sufficiency", Some(dataset(cases)));
        let report = check_evals(&dir, "fixture-skill");
        assert_eq!(report["valid"], json!(true), "{report}");
        assert_eq!(report["sufficiency_structure_met"], json!(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn four_cases_fail_named() {
        let cases: Vec<Value> = (1..=4)
            .map(|i| case(i, if i == 4 { "null-skill" } else { "positive" }))
            .collect();
        let dir = fixture("four-cases", Some(dataset(cases)));
        let report = check_evals(&dir, "fixture-skill");
        assert_eq!(report["valid"], json!(false));
        let issues = report["issues"].as_array().unwrap();
        assert!(
            issues
                .iter()
                .any(|i| i.as_str().unwrap().contains("below the estate minimum")),
            "{report}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_negative_case_fails_named() {
        let cases: Vec<Value> = (1..=5).map(|i| case(i, "positive")).collect();
        let dir = fixture("no-negative", Some(dataset(cases)));
        let report = check_evals(&dir, "fixture-skill");
        assert_eq!(report["valid"], json!(false));
        let issues = report["issues"].as_array().unwrap();
        assert!(
            issues
                .iter()
                .any(|i| i.as_str().unwrap().contains("no negative case")),
            "{report}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn absent_dataset_reports_absent() {
        let dir = fixture("absent", None);
        let report = check_evals(&dir, "fixture-skill");
        assert_eq!(report["present"], json!(false));
        assert_eq!(report["valid"], json!(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_ids_fail() {
        let mut cases: Vec<Value> = (1..=5)
            .map(|i| case(i, if i == 5 { "null-skill" } else { "positive" }))
            .collect();
        cases[4]["id"] = json!(1);
        let dir = fixture("dup-ids", Some(dataset(cases)));
        let report = check_evals(&dir, "fixture-skill");
        assert_eq!(report["valid"], json!(false));
        let issues = report["issues"].as_array().unwrap();
        assert!(
            issues
                .iter()
                .any(|i| i.as_str().unwrap().contains("duplicate case")),
            "{report}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skill_name_mismatch_fails() {
        let cases: Vec<Value> = (1..=5)
            .map(|i| case(i, if i == 5 { "null-skill" } else { "positive" }))
            .collect();
        let dir = fixture("name-mismatch", Some(dataset(cases)));
        let report = check_evals(&dir, "other-skill");
        assert_eq!(report["valid"], json!(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn case_missing_prompt_fails() {
        let mut cases: Vec<Value> = (1..=5)
            .map(|i| case(i, if i == 5 { "null-skill" } else { "positive" }))
            .collect();
        cases[0]["prompt"] = json!("");
        let dir = fixture("missing-prompt", Some(dataset(cases)));
        let report = check_evals(&dir, "fixture-skill");
        assert_eq!(report["valid"], json!(false));
        let issues = report["issues"].as_array().unwrap();
        assert!(
            issues
                .iter()
                .any(|i| i.as_str().unwrap().contains("`prompt`")),
            "{report}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
