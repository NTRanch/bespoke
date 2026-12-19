#!/usr/bin/env python3
"""Bounded pilot benchmark runner (twin-registry DESIGN §5.2).

Executes a skill's `evals/evals.json` cases that carry
deterministic `checks[]` (command checks) in two paired arms —
without the skill and with the skill (the skill directory is
copied into the arm's working directory and `SKILL_DIR` points
at it) — scores pass/fail per case per arm, and emits the
report `skill-benchmark record` consumes.

Honesty rules (DESIGN §5.2): cases without deterministic
checks are reported as unmeasured, never scored by assertion;
the dimensions the deterministic arms can honestly score are
correctness + efficiency (check outcomes, wall time); security
/ discoverability / effectiveness are recorded UNMEASURED.

Usage: skill-benchmark-pilot.py <skill-dir> [--out report.json]
Stdlib only. Bounded: at most 256 cases, 60 s per check.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time

CASES_MAX = 256
CHECK_TIMEOUT_S = 60


def is_negative(case):
    return ("expected_skill" in case and case["expected_skill"] is None) or case.get("should_trigger") is False


def run_checks(case, workdir, env_extra):
    """A case passes iff every deterministic check exits 0."""
    env = dict(os.environ)
    env.update(env_extra)
    started = time.monotonic()
    for check in case.get("checks", []):
        command = check.get("command")
        if not command:
            return False, time.monotonic() - started
        try:
            proc = subprocess.run(
                command, shell=True, cwd=workdir, env=env,
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                timeout=CHECK_TIMEOUT_S,
            )
        except subprocess.TimeoutExpired:
            return False, time.monotonic() - started
        if proc.returncode != int(check.get("expect_exit", 0)):
            return False, time.monotonic() - started
    return True, time.monotonic() - started


def main(argv):
    if len(argv) < 2:
        print("usage: skill-benchmark-pilot.py <skill-dir> [--out report.json]",
              file=sys.stderr)
        return 2
    skill_dir = os.path.abspath(argv[1])
    out_path = None
    if "--out" in argv:
        out_path = argv[argv.index("--out") + 1]
    dataset_path = os.path.join(skill_dir, "evals", "evals.json")
    with open(dataset_path, encoding="utf-8") as handle:
        dataset = json.load(handle)
    cases = dataset.get("evals", dataset.get("cases", []))[:CASES_MAX]
    measured = [c for c in cases if c.get("checks")]
    unmeasured = [c.get("id") for c in cases if not c.get("checks")]

    arms = {"with_skill": {"passed": 0, "total": 0, "seconds": 0.0},
            "without_skill": {"passed": 0, "total": 0, "seconds": 0.0}}
    per_case = []
    for case in measured:
        results = {}
        for arm_name, with_skill in (("without_skill", False), ("with_skill", True)):
            with tempfile.TemporaryDirectory(prefix="pilot-arm-") as workdir:
                env_extra = {}
                if with_skill:
                    dest = os.path.join(workdir, os.path.basename(skill_dir))
                    shutil.copytree(skill_dir, dest)
                    env_extra["SKILL_DIR"] = dest
                passed, seconds = run_checks(case, workdir, env_extra)
            arms[arm_name]["total"] += 1
            arms[arm_name]["seconds"] += seconds
            if passed:
                arms[arm_name]["passed"] += 1
            results[arm_name] = passed
        per_case.append({"id": case.get("id"), **results})

    report = {
        "skill_name": dataset.get("skill_name") or os.path.basename(skill_dir),
        "runner": "skill-benchmark-pilot (bounded, deterministic checks only)",
        "cases": len(measured),
        "negatives": sum(1 for c in measured if is_negative(c)),
        "paired_cases": len(measured),
        "arms": {
            name: {"passed": arm["passed"], "total": arm["total"],
                   "seconds": round(arm["seconds"], 3)}
            for name, arm in arms.items()
        },
        "per_case": per_case,
        "unmeasured_cases": unmeasured,
        "dimensions": {
            "correctness": "measured (deterministic check outcomes)",
            "efficiency": "measured (wall time per arm)",
            "security": "UNMEASURED",
            "discoverability": "UNMEASURED",
            "effectiveness": "UNMEASURED",
        },
        "verdict": "pilot-run",
        "report_ref": out_path or "stdout",
    }
    text = json.dumps(report, indent=2)
    if out_path:
        with open(out_path, "w", encoding="utf-8") as handle:
            handle.write(text + "\n")
    print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
