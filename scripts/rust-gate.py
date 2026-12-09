#!/usr/bin/env python3
"""Rust quality ratchet for a backbone crate or module (the NS12 gate, adopted gradually).

Measures, in the current directory:

  fmt_files          files `cargo fmt --check` would reformat
  clippy_errors      compile errors under `cargo clippy --all-targets` (tests, benches, examples)
  clippy_warnings    default rustc + clippy warnings, the set `-D warnings` would refuse
  clippy_pedantic    `clippy::pedantic` warnings
  unwrap_expect      `.unwrap()` / `.expect()` calls in non-test library code (clippy's
                     `unwrap_used` and `expect_used`), the panics NS02 forbids on input
  deny_errors        `cargo deny check` errors, measured only when the repository has a deny.toml
  schema_doctor      `metaphor-schema schema doctor` findings, only with a schema/ directory and
                     METAPHOR_SCHEMA_BIN set
  schema_undeclared  `metaphor-schema schema undeclared` files, same condition

and compares them with the committed baseline (default `.github/rust-gate.baseline`, one
`name=count` per line). A count above its baseline fails; a count below it asks for the
baseline to be lowered. Without a baseline the run only reports and prints the baseline to
commit, so adopting the gate never turns an existing repository red: the repository opts in
by committing the file, and from then on every count may only go down.

  scripts/rust-gate.py                 # measure and compare (CI)
  scripts/rust-gate.py --write         # measure and write the baseline file
  scripts/rust-gate.py --report        # measure and print, never fail

Environment: LOCKED (e.g. `--locked`) is passed to cargo; METAPHOR_SCHEMA_BIN names the
metaphor-schema binary; RUST_GATE_BASELINE overrides the baseline path; GITHUB_STEP_SUMMARY,
when set, receives a markdown table.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

METRICS = (
    "fmt_files",
    "clippy_errors",
    "clippy_warnings",
    "clippy_pedantic",
    "unwrap_expect",
    "deny_errors",
    "schema_doctor",
    "schema_undeclared",
)

PEDANTIC_NOTE = "implied by `-W clippy::pedantic`"
RESTRICTION = {"clippy::unwrap_used", "clippy::expect_used"}


def run(cmd: list[str]) -> subprocess.CompletedProcess[str]:
    print("+ " + " ".join(cmd), file=sys.stderr, flush=True)
    return subprocess.run(cmd, capture_output=True, text=True, check=False)


def locked() -> list[str]:
    value = os.environ.get("LOCKED", "").strip()
    return [value] if value else []


def is_workspace_root() -> bool:
    try:
        text = Path("Cargo.toml").read_text(encoding="utf-8")
    except OSError:
        return False
    return re.search(r"^\[workspace\]", text, re.MULTILINE) is not None


def measure_fmt() -> int:
    cmd = ["cargo", "fmt"]
    if is_workspace_root():
        cmd.append("--all")
    proc = run(cmd + ["--", "--check", "-l"])
    if proc.returncode not in (0, 1):
        raise RuntimeError(f"cargo fmt failed: {proc.stderr.strip()}")
    return len({line for line in proc.stdout.splitlines() if line.strip()})


CLIPPY_FLAGS = ["--", "-W", "clippy::pedantic", "-W", "clippy::unwrap_used", "-W", "clippy::expect_used"]


def clippy_messages(scope: list[str]) -> tuple[int, str, list[tuple[dict, str | None]], set[str]]:
    """Run clippy over `scope` and return its exit code, stderr, messages and pedantic codes."""
    # --keep-going: without it cargo stops at the first crate that fails to compile, and which
    # crate fails first depends on scheduling, so the counts would change from run to run.
    cmd = ["cargo", "clippy", *scope, *locked(), "--keep-going", "--message-format=json"]
    if is_workspace_root():
        cmd.append("--workspace")
    proc = run(cmd + CLIPPY_FLAGS)
    messages = []
    pedantic_codes: set[str] = set()
    for line in proc.stdout.splitlines():
        try:
            item = json.loads(line)
        except json.JSONDecodeError:
            continue
        if item.get("reason") != "compiler-message":
            continue
        msg = item["message"]
        code = (msg.get("code") or {}).get("code")
        for child in msg.get("children", []):
            if PEDANTIC_NOTE in child.get("message", "") and code:
                pedantic_codes.add(code)
        messages.append((msg, code))
    return proc.returncode, proc.stderr, messages, pedantic_codes


def finding_key(msg: dict, code: str | None) -> tuple | None:
    """A stable identity for one finding, or None for summary lines that are not findings."""
    text = msg.get("message", "")
    level = msg.get("level")
    if level == "error":
        if text.startswith(("aborting due to", "could not compile")):
            return None
    elif level != "warning" or code is None:
        return None  # "N warnings emitted" and similar
    span = next((s for s in msg.get("spans", []) if s.get("is_primary")), {})
    return (level, code, text, span.get("file_name"), span.get("line_start"), span.get("column_start"))


def measure_clippy() -> dict[str, int]:
    # The library alone first: its non-test code is where NS02's unwrap/expect count lives.
    # The all-targets run that follows replays that library check from cargo's cache, so the
    # two runs cost about one.
    _, _, lib_messages, _ = clippy_messages(["--lib"])
    unwraps = {finding_key(m, c) for m, c in lib_messages if c in RESTRICTION} - {None}

    returncode, stderr, messages, pedantic_codes = clippy_messages(["--all-targets"])
    seen: set[tuple] = set()
    counts = {"clippy_errors": 0, "clippy_warnings": 0, "clippy_pedantic": 0, "unwrap_expect": len(unwraps)}
    for msg, code in messages:
        key = finding_key(msg, code)
        if key is None or key in seen or code in RESTRICTION:
            continue
        seen.add(key)
        if msg.get("level") == "error":
            counts["clippy_errors"] += 1
        elif code in pedantic_codes:
            counts["clippy_pedantic"] += 1
        else:
            counts["clippy_warnings"] += 1
    if returncode != 0 and counts["clippy_errors"] == 0:
        raise RuntimeError(f"cargo clippy failed without a compiler error: {stderr.strip()[-2000:]}")
    return counts


def measure_deny() -> int | None:
    if not Path("deny.toml").is_file():
        return None
    if shutil.which("cargo-deny") is None:
        print("cargo-deny is not installed; deny_errors not measured", file=sys.stderr)
        return None
    proc = run(["cargo", "deny", "--format", "json", "check"])
    errors = 0
    for line in proc.stderr.splitlines():
        try:
            item = json.loads(line)
        except json.JSONDecodeError:
            continue
        if item.get("type") == "diagnostic" and item.get("fields", {}).get("severity") == "error":
            errors += 1
    if proc.returncode != 0 and errors == 0:
        raise RuntimeError(f"cargo deny failed without a diagnostic: {proc.stderr.strip()[-2000:]}")
    return errors


def measure_schema() -> dict[str, int]:
    binary = os.environ.get("METAPHOR_SCHEMA_BIN")
    if not binary or not Path("schema").is_dir():
        return {}
    doctor = run([binary, "schema", "doctor", "."])
    findings = sum(1 for line in (doctor.stdout + doctor.stderr).splitlines() if line.lstrip().startswith("✗"))
    if doctor.returncode != 0 and findings == 0:
        findings = 1  # a failure the report does not itemise still counts
    undeclared = run([binary, "schema", "undeclared", "."])
    match = re.search(r"found (\d+) undeclared", undeclared.stdout + undeclared.stderr)
    files = int(match.group(1)) if match else (0 if undeclared.returncode == 0 else 1)
    return {"schema_doctor": findings, "schema_undeclared": files}


def read_baseline(path: Path) -> dict[str, int] | None:
    if not path.is_file():
        return None
    baseline = {}
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        name, _, value = line.partition("=")
        baseline[name.strip()] = int(value.strip())
    return baseline


def render_baseline(counts: dict[str, int]) -> str:
    lines = [
        "# Rust quality ratchet (backbone-framework scripts/rust-gate.py).",
        "# Each count may only go down; lower it in the change that removes the findings.",
    ]
    lines += [f"{name}={counts[name]}" for name in METRICS if name in counts]
    return "\n".join(lines) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true", help="write the measured counts as the baseline")
    mode.add_argument("--report", action="store_true", help="print the counts and never fail")
    parser.add_argument("--skip-clippy", action="store_true", help="measure without compiling (fmt, deny, schema only)")
    args = parser.parse_args()

    baseline_path = Path(os.environ.get("RUST_GATE_BASELINE", ".github/rust-gate.baseline"))
    baseline = read_baseline(baseline_path)
    # A tool that cannot measure fails the run only where the repository has opted in;
    # elsewhere it is reported, so the gate never turns a repository red on its own.
    strict = baseline is not None and not args.report
    counts: dict[str, int] = {}
    broken: list[str] = []

    def take(name: str, measure) -> None:
        try:
            value = measure()
        except (RuntimeError, OSError) as err:
            broken.append(f"{name} could not be measured: {err}")
            return
        if isinstance(value, dict):
            counts.update(value)
        elif value is not None:
            counts[name] = value

    take("fmt_files", measure_fmt)
    if not args.skip_clippy:
        take("clippy", measure_clippy)
    take("deny_errors", measure_deny)
    take("schema", measure_schema)
    for item in broken:
        print(f"::{'error' if strict else 'warning'}::{item}")

    if args.write:
        baseline_path.parent.mkdir(parents=True, exist_ok=True)
        baseline_path.write_text(render_baseline(counts), encoding="utf-8")
        print(f"wrote {baseline_path}")
        print(render_baseline(counts), end="")
        return 0

    failed = list(broken) if strict else []
    rows = []
    for name in METRICS:
        if name not in counts:
            continue
        now = counts[name]
        base = None if baseline is None else baseline.get(name)
        if base is None:
            verdict = "recorded" if baseline is not None else "report only"
        elif now > base:
            verdict = f"ABOVE baseline {base}"
            failed.append(f"{name} rose from {base} to {now}")
        elif now < base:
            verdict = f"below baseline {base}: lower it"
            print(f"::notice::{name} fell from {base} to {now}; lower it in {baseline_path}")
        else:
            verdict = "at baseline"
        rows.append((name, now, verdict))

    width = max((len(r[0]) for r in rows), default=0)
    for name, now, verdict in rows:
        print(f"{name:<{width}}  {now:>6}  {verdict}")

    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as out:
            out.write("### Rust quality ratchet\n\n| metric | count | verdict |\n|---|---:|---|\n")
            out.writelines(f"| {n} | {c} | {v} |\n" for n, c, v in rows)
            if baseline is None:
                out.write(f"\nNo `{baseline_path}` yet. Commit this to start the ratchet:\n\n```\n")
                out.write(render_baseline(counts))
                out.write("```\n")

    if baseline is None:
        print(f"::notice::no {baseline_path}; this run only reports. Run scripts/rust-gate.py --write and commit the file to start the ratchet.")
        print(render_baseline(counts), end="")
        return 0
    if failed and not args.report:
        for item in failed:
            if item not in broken:
                print(f"::error::{item}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
