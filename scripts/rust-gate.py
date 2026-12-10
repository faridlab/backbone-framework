#!/usr/bin/env python3
"""Rust quality ratchet for a backbone crate, module or service (the NS12 gate, adopted gradually).

Measures, in the current directory:

  fmt_files            files `cargo fmt --check` would reformat
  clippy_errors        compile errors under `cargo clippy --all-targets` (tests, benches, examples)
  clippy_warnings      default rustc + clippy warnings, the set `-D warnings` would refuse
  clippy_pedantic      `clippy::pedantic` warnings
  unwrap_expect        `.unwrap()` / `.expect()` calls in non-test library code (clippy's
                       `unwrap_used` and `expect_used`), the panics NS02 forbids on input
  deny_errors          `cargo deny check` errors, measured only when the repository has a deny.toml
  schema_doctor        `metaphor-schema schema doctor` findings, only with a schema/ directory and
                       METAPHOR_SCHEMA_BIN set
  schema_undeclared    `metaphor-schema schema undeclared` files, same condition
  allow_without_reason `#[allow]` / `#[expect]` attributes that do not say why (option allow-reasons)
  inline_test_modules  inline `#[cfg(test)] mod x { ... }` bodies in hand-written src/ files
                       (option inline-tests)

and compares them with the committed baseline (default `.github/rust-gate.baseline`). A count
above its baseline fails; a count below it asks for the baseline to be lowered. Without a
baseline the run only reports and prints the baseline to commit, so adopting the gate never
turns an existing repository red: the repository opts in by committing the file, and from then
on every count may only go down.

  scripts/rust-gate.py                       measure and compare (CI, release-crate.sh)
  scripts/rust-gate.py --write               measure and write the baseline; refuses a rise
  scripts/rust-gate.py --report              measure and print (with per-folder, every row too),
                                             never fail
  scripts/rust-gate.py --skip-deny           leave cargo deny to the caller (a wrapper that runs it)
  scripts/rust-gate.py --list-files          print `<path>\\t<hand|generated>\\t<folder>` per .rs file
                                             and stop (for a wrapper's own file checks)
  scripts/rust-gate.py --changed             fail per-folder rows only in folders changed since
                                             RUST_GATE_BASE (default origin/main)
  scripts/rust-gate.py --folders src/domain,tests
  scripts/rust-gate.py --write --per-folder --allow-reasons --inline-tests --guard
                                             turn options on and record them in the baseline

Options. Each is off by default, so a baseline committed before the option existed keeps its
meaning. Turn one on with its flag; `--write` records it in the baseline as
`options=per-folder,allow-reasons,...`, and from then on every run uses it without the flag.
An option can only be removed from the baseline by a change the guard reports as a loosening.

  per-folder      Per-folder rows beside the totals, one `<folder>\\t<lint>\\t<count>` line per
                  folder and lint (clippy codes, plus gate::allow_without_reason and
                  gate::rustfmt). A folder is a package's `src/<dir>`, `src` for files directly
                  in it, `tests`, `benches`, `examples` or `build.rs`, prefixed with the
                  package's directory inside a workspace (crates/foo/src/domain). Rows for
                  generated files are named `generated:<folder>`, so generated debt (fixed in
                  the generator and regenerated) never hides or excuses hand-written debt.
                  Rows cover every target (binaries and examples too, not only the library).
                  The lints in TEST_CODE_ALLOWED (unwrap_used, expect_used, panic, dbg_macro,
                  let_underscore_must_use, indexing_slicing, arithmetic_side_effects) are not
                  counted in test code (`tests/` folders, `*_tests.rs`, `tests.rs` and
                  `*test_support.rs` files), which clippy cannot tell from production code.
                  The rows are the ratchet: fmt_files, clippy_warnings, clippy_pedantic,
                  unwrap_expect and allow_without_reason become the sums of their rows, so a
                  total moves only when a row does.
  allow-reasons   Count every `#[allow(..)]` / `#[expect(..)]` that gives no reason: a
                  `reason = "..."` inside it, a `//` comment on the same line, or a plain `//`
                  comment on the line above (a doc comment says what the item does, not why
                  the lint is silenced, so it does not count).
  inline-tests    Count inline test modules in hand-written files under src/: unit tests live
                  in a sibling `<stem>_tests.rs` declared with `#[cfg(test)] #[path] mod tests;`.
  guard           Before comparing, check that no ratchet file holds a higher count than on
                  origin/main (see "The guard" below).

Generated files. A file counts as generated the way `metaphor-schema schema undeclared`
decides it: a `Generated by metaphor-schema` banner (or the legacy `Auto-generated by` /
`backbone-schema` spellings) in its first 15 lines, or, with a metaphor.codegen.yaml at the root,
any file under src/ that its `user_owned` globs do not declare. A file `user_owned` declares is
hand-written even if it still carries the banner: generation skips it. A hand-written file nobody
declared counts as generated; schema_undeclared already counts those as debt.

The guard (option guard). A ratchet file is a plain file the same change can edit, so the gate
alone cannot stop a change from raising a count and passing. The guard compares each guarded
file with its copy on origin/main and fails on a rise:

  the baseline        a higher total or row (a new total or row counts from 0); an option
                      removed. Rows are compared once origin/main holds rows: the first
                      `--write --per-folder` only splits totals that are still compared.
  schema/rules.baseline.yaml
                      a higher top-level count, or a new entry in a top-level list
  deny.toml           a new entry in advisories.ignore, licenses.allow, licenses.exceptions,
                      bans.skip, bans.skip-tree, sources.allow-git, sources.allow-registry; a
                      looser policy level; a lower licenses.confidence-threshold
  Cargo.toml          a lint in [lints.*] / [workspace.lints.*] set to a looser level, or a
                      forbid / deny entry removed

A branch that is only behind main is not blamed: a value is a rise only when it is higher than
on origin/main AND than at the merge base. Deleting a guarded file main holds is a rise. The one
escape is a trailer on a commit of the branch, one per raised file, which the guard then prints
loudly on every run:

  Baseline-Raise: .github/rust-gate.baseline: <why this debt is accepted, 15+ characters>

The guard also names every gate file the branch changes (workflows, hooks, gate scripts,
clippy.toml, rustfmt.toml), which can weaken the gate without moving a count. `--write` with
the guard on refuses a baseline above origin/main's unless BASELINE_RAISE_REASON is set (the
gate then still fails until the trailer is committed).

A directory below the root whose Cargo.toml declares its own [workspace] is another project and
is skipped: its files are neither counted nor compiled by this run.

Environment: CARGO names the cargo command (default `cargo`; a wrapper with arguments, such as a
build-slot script, is split on spaces); LOCKED (e.g. `--locked`) is passed to cargo; METAPHOR_SCHEMA_BIN names the
metaphor-schema binary; RUST_GATE_BASELINE overrides the baseline path; RUST_GATE_BASE the ref
--changed and the guard compare against (default origin/main); BASELINE_RAISE_REASON lets
--write record a rise; GITHUB_STEP_SUMMARY, when set, receives a markdown table. Standard
library only; the guard needs Python 3.11 or later (tomllib).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
from dataclasses import dataclass, field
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
    "allow_without_reason",
    "inline_test_modules",
)
OPTIONS = ("per-folder", "allow-reasons", "inline-tests", "guard")
# Totals that per-folder rows break down. With a folder filter (--changed, --folders) a rise in
# one of these is judged by its rows, so a total that rose outside the filter is only shown.
FOLDER_SCOPED = {"fmt_files", "clippy_warnings", "clippy_pedantic", "unwrap_expect", "allow_without_reason"}

PEDANTIC_NOTE = "implied by `-W clippy::pedantic`"
RESTRICTION = {"clippy::unwrap_used", "clippy::expect_used"}
# Lints that test code may break: clippy cannot tell an integration-test helper or a sibling
# unit-test file from production code, so the per-folder rows apply the allowance by path.
TEST_CODE_ALLOWED = {
    "clippy::unwrap_used",
    "clippy::expect_used",
    "clippy::panic",
    "clippy::dbg_macro",
    "clippy::let_underscore_must_use",
    # A test indexes a fixture it just built and adds small known numbers; an out-of-range index
    # or an overflow there fails the test loudly, which is what a test should do.
    "clippy::indexing_slicing",
    "clippy::arithmetic_side_effects",
}
ALLOW_LINT = "gate::allow_without_reason"
FMT_LINT = "gate::rustfmt"
GENERATED = "generated:"
BANNER = re.compile(r"(?i)(generated|auto-generated)\s+by\s+(metaphor|backbone)-schema")
BANNER_LINES = 15
SKIP_DIRS = {"target", "node_modules"}

TRAILER = "Baseline-Raise"
MIN_REASON = 15
# Files that make up the gate. Changing one is allowed (that is how the gate improves), but it
# can weaken the gate without moving a count, so the guard always names it.
GATE_FILES = re.compile(
    r"^(scripts/(rust-gate\.(sh|py|pin)|lint-ratchet\.sh|baseline-guard\.py|schema-guard\.sh|inline-test-guard\.py"
    r"|gen-migration-manifest\.sh|install-hooks\.sh)|\.githooks/.*|\.github/CODEOWNERS"
    r"|\.github/workflows/.*|\.?clippy\.toml|\.?rustfmt\.toml)$"
)


class GateError(Exception):
    """A check that could not run (no origin/main, an unreadable file)."""


def run(cmd: list[str]) -> subprocess.CompletedProcess[str]:
    print("+ " + " ".join(cmd), file=sys.stderr, flush=True)
    return subprocess.run(cmd, capture_output=True, text=True, check=False)


def cargo() -> list[str]:
    return shlex.split(os.environ.get("CARGO", "").strip() or "cargo")


def locked() -> list[str]:
    value = os.environ.get("LOCKED", "").strip()
    return [value] if value else []


def is_workspace_root() -> bool:
    try:
        text = Path("Cargo.toml").read_text(encoding="utf-8")
    except OSError:
        return False
    return re.search(r"^\[workspace\]", text, re.MULTILINE) is not None


# --- the baseline file -------------------------------------------------------------------------


@dataclass
class Baseline:
    """The committed counts: totals (`name=count`), per-folder rows and the options in force."""

    totals: dict[str, int] = field(default_factory=dict)
    rows: dict[tuple[str, str], int] = field(default_factory=dict)
    options: set[str] = field(default_factory=set)


def parse_baseline(text: str) -> Baseline:
    """Read both formats: the totals-only file every module committed, and the one with rows."""
    out = Baseline()
    for number, raw in enumerate(text.splitlines(), 1):
        if "\t" in raw and not raw.lstrip().startswith("#"):
            parts = raw.split("\t")
            if len(parts) != 3 or not parts[2].strip().isdigit():
                raise ValueError(f"line {number}: unreadable row {raw!r}")
            out.rows[(parts[0].strip(), parts[1].strip())] = int(parts[2])
            continue
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        name, sep, value = line.partition("=")
        name, value = name.strip(), value.strip()
        if not sep:
            raise ValueError(f"line {number}: expected name=count, got {raw!r}")
        if name == "options":
            unknown = {o.strip() for o in value.split(",") if o.strip()} - set(OPTIONS)
            if unknown:
                raise ValueError(f"line {number}: unknown option {', '.join(sorted(unknown))}")
            out.options |= {o.strip() for o in value.split(",") if o.strip()}
            continue
        if not re.fullmatch(r"\d+", value):
            raise ValueError(f"line {number}: {name} needs a whole number, got {value!r}")
        out.totals[name] = int(value)
    return out


def read_baseline(path: Path) -> Baseline | None:
    if not path.is_file():
        return None
    return parse_baseline(path.read_text(encoding="utf-8"))


def render_baseline(base: Baseline) -> str:
    # A baseline without options renders exactly as before options existed, so `--write` on a
    # module that turned none on leaves its committed file byte for byte as it was.
    lines = [
        "# Rust quality ratchet (backbone-framework scripts/rust-gate.py).",
        "# Each count may only go down; lower it in the change that removes the findings.",
    ]
    if base.options:
        lines.append("options=" + ",".join(o for o in OPTIONS if o in base.options))
    lines += [f"{name}={base.totals[name]}" for name in METRICS if name in base.totals]
    if "per-folder" in base.options:
        lines += [
            "# Per folder and lint: <folder>\\t<lint>\\t<count>. Rows named generated:<folder> count",
            "# generated files; fix those in the generator and regenerate, never by hand.",
        ]
        lines += [f"{b}\t{lint}\t{n}" for (b, lint), n in sorted(base.rows.items()) if n > 0]
    return "\n".join(lines) + "\n"


# --- the files: package, folder, hand-written or generated ---------------------------------------


def own_dirs(root: Path, d: str, dirs: list[str]) -> list[str]:
    """The subdirectories of `d` the walk enters: not target/, hidden or another workspace's root."""
    out = []
    for x in sorted(dirs):
        if x in SKIP_DIRS or x.startswith("."):
            continue
        manifest = Path(d) / x / "Cargo.toml"
        try:
            if manifest.is_file() and re.search(r"^\[workspace\]", manifest.read_text(encoding="utf-8"), re.MULTILINE):
                continue
        except OSError:
            pass
        out.append(x)
    return out


def package_dirs(root: Path) -> set[str]:
    """Directories (relative, "" for the root) whose Cargo.toml declares a [package]."""
    out = set()
    for d, dirs, files in os.walk(root):
        dirs[:] = own_dirs(root, d, dirs)
        if "Cargo.toml" in files:
            try:
                text = (Path(d) / "Cargo.toml").read_text(encoding="utf-8")
            except OSError:
                continue
            if re.search(r"^\[package\]", text, re.MULTILINE):
                rel = os.path.relpath(d, root)
                out.add("" if rel == "." else rel.replace(os.sep, "/"))
    return out


def folder_of(path: str, packages: set[str]) -> str:
    """The ratchet folder of a repository-relative path: see `per-folder` in the module doc."""
    pkg = max((p for p in packages if p == "" or path.startswith(p + "/")), key=len, default="")
    rel = path[len(pkg) + 1 :] if pkg else path
    parts = rel.split("/")
    if len(parts) == 1:
        local = rel
    elif parts[0] == "src":
        local = "src" if len(parts) == 2 else "src/" + parts[1]
    else:
        local = parts[0]
    return f"{pkg}/{local}" if pkg else local


def is_test_code(path: str) -> bool:
    """A `tests/` folder, a sibling unit-test file (`*_tests.rs`), or a `#[cfg(test)]`-only module
    file named `tests.rs` or `*test_support.rs` that a folder keeps its fixtures in."""
    name = path.rsplit("/", 1)[-1]
    return (name.endswith(("_tests.rs", "_test_support.rs")) or name in ("tests.rs", "test_support.rs")
            or "tests" in path.split("/")[:-1])


def user_owned_globs(text: str) -> list[str]:
    """metaphor.codegen.yaml's user_owned list, read without a YAML library."""
    globs, inside = [], False
    for line in text.splitlines():
        if re.match(r"^[A-Za-z_]+:", line):
            inside = line.startswith("user_owned:")
            continue
        m = re.match(r"""^\s*-\s*["']?([^"'#]+?)["']?\s*(#.*)?$""", line)
        if inside and m:
            globs.append(m.group(1))
    return globs


def glob_re(glob: str) -> re.Pattern[str]:
    """globset with its default literal_separator(false): `*` and `**` both cross `/`."""
    out, i = "", 0
    while i < len(glob):
        c = glob[i]
        if glob.startswith("**/", i):
            out += "(?:.*/)?"
            i += 3
            continue
        if glob.startswith("**", i):
            out += ".*"
            i += 2
            continue
        if c == "*":
            out += ".*"
        elif c == "?":
            out += "."
        elif c == "[":
            j = glob.find("]", i)
            out += glob[i : j + 1] if j > 0 else re.escape(c)
            i = (j if j > 0 else i) + 1
            continue
        else:
            out += re.escape(c)
        i += 1
    return re.compile("^" + out + "$")


def is_generated(path: str, head: list[str], owned: list[re.Pattern[str]] | None) -> bool:
    """`owned` is None when the repository has no metaphor.codegen.yaml: the banner decides alone.
    A `user_owned` file is hand-owned even when it still carries the banner it was generated
    with: generation skips it, so only a hand edit can fix a finding in it."""
    if owned is not None and any(r.match(path) for r in owned):
        return False
    if any(BANNER.search(line) for line in head[:BANNER_LINES]):
        return True
    return owned is not None and path.startswith("src/")


@dataclass
class SourceFile:
    path: str
    folder: str
    generated: bool

    @property
    def bucket(self) -> str:
        return GENERATED + self.folder if self.generated else self.folder


def inventory(root: Path) -> tuple[dict[str, SourceFile], set[str]]:
    packages = package_dirs(root)
    manifest = root / "metaphor.codegen.yaml"
    owned = [glob_re(g) for g in user_owned_globs(manifest.read_text(encoding="utf-8"))] if manifest.is_file() else None
    files = {}
    for d, dirs, names in os.walk(root):
        dirs[:] = own_dirs(root, d, dirs)
        for name in names:
            if not name.endswith(".rs"):
                continue
            path = os.path.relpath(os.path.join(d, name), root).replace(os.sep, "/")
            with open(os.path.join(d, name), encoding="utf-8", errors="replace") as fh:
                head = [next(fh, "") for _ in range(BANNER_LINES)]
            files[path] = SourceFile(path, folder_of(path, packages), is_generated(path, head, owned))
    return files, packages


def bucket_of(path: str, files: dict[str, SourceFile], packages: set[str]) -> str:
    known = files.get(path)
    return known.bucket if known else folder_of(path, packages)


# --- measures ----------------------------------------------------------------------------------


def measure_fmt(root: Path) -> set[str]:
    cmd = [*cargo(), "fmt"]
    if is_workspace_root():
        cmd.append("--all")
    proc = run(cmd + ["--", "--check", "-l"])
    if proc.returncode not in (0, 1):
        raise RuntimeError(f"cargo fmt failed: {proc.stderr.strip()}")
    out = set()
    for line in proc.stdout.splitlines():
        if line.strip():
            p = Path(line.strip())
            out.add(os.path.relpath(p, root).replace(os.sep, "/") if p.is_absolute() else line.strip())
    return out


CLIPPY_FLAGS = ["--", "-W", "clippy::pedantic", "-W", "clippy::unwrap_used", "-W", "clippy::expect_used"]


def clippy_messages(scope: list[str]) -> tuple[int, str, list[tuple[dict, str | None]], set[str]]:
    """Run clippy over `scope` and return its exit code, stderr, messages and pedantic codes."""
    # --keep-going: without it cargo stops at the first crate that fails to compile, and which
    # crate fails first depends on scheduling, so the counts would change from run to run.
    cmd = [*cargo(), "clippy", *scope, *locked(), "--keep-going", "--message-format=json"]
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


@dataclass
class Finding:
    """One clippy warning at a source position, for the per-folder rows."""

    lint: str
    path: str
    line: int
    column: int
    pedantic: bool = False


def measure_clippy(root: Path) -> tuple[dict[str, int], list[Finding]]:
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

    # The same findings by source position, for the per-folder rows: one per lint and position
    # (the lib and test builds of one file report it twice). Every target counts, binaries and
    # examples included; test code is told apart by path when the rows are built. Spans outside
    # the repository (a dependency's macro) are dropped.
    positions: set[tuple[str, str, int, int, bool]] = set()
    for msg, code in messages:
        if msg.get("level") != "warning" or not code:
            continue
        span = next((s for s in msg.get("spans", []) if s.get("is_primary")), None)
        if span is None:
            continue
        path = os.path.relpath(root / span["file_name"], root).replace(os.sep, "/")
        if path.startswith(".."):
            continue
        positions.add((code, path, span.get("line_start", 0), span.get("column_start", 0), code in pedantic_codes))
    return counts, [Finding(*p) for p in sorted(positions)]


def measure_deny() -> int | None:
    if not Path("deny.toml").is_file():
        return None
    if shutil.which("cargo-deny") is None:
        print("cargo-deny is not installed; deny_errors not measured", file=sys.stderr)
        return None
    proc = run([*cargo(), "deny", "--format", "json", "check"])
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


ALLOW_ATTR = re.compile(r"#!?\[\s*(allow|expect)\s*\(|cfg_attr\([^)]*,\s*(allow|expect)\s*\(")


def allows_without_reason(text: str) -> list[int]:
    """Line numbers (1-based) of `#[allow(..)]` / `#[expect(..)]` attributes that give no reason."""
    lines = text.split("\n")
    found = []
    for i, line in enumerate(lines):
        if not ALLOW_ATTR.search(line) or line.lstrip().startswith("//"):
            continue
        j, attr = i, line
        while ")]" not in attr and j + 1 < len(lines) and j - i < 10:
            j += 1
            attr += lines[j]
        prev = lines[i - 1].strip() if i > 0 else ""
        if "reason" in attr or "//" in line.split("]", 1)[-1]:
            continue
        if prev.startswith("//") and not prev.startswith(("///", "//!")):
            continue
        found.append(i + 1)
    return found


STRING = re.compile(r'(?:b|c)?r(#*)"|(?:b|c)?"')
CHAR = re.compile(r"b?'(\\(u\{[0-9a-fA-F_]*\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'")
IDENT = re.compile(r"[A-Za-z0-9_]")
TEST_CFG = re.compile(r"#\s*\[\s*cfg\s*\((?:[^()]|\([^()]*\))*\btest\b")
INLINE_MOD = re.compile(r"(?m)^[ \t]*(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{")


def blank_literals(src: str) -> str:
    """src with every comment, string and char literal replaced by spaces (newlines kept)."""
    out, i, n = list(src), 0, len(src)

    def blank(a: int, b: int) -> None:
        for k in range(a, min(b, n)):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            blank(i, j)
            i = j
        elif src.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif (m := STRING.match(src, i)) and (i == 0 or not IDENT.match(src[i - 1])):
            if m.group(1) is not None:  # raw string: ends at the quote plus its hashes
                end = src.find('"' + m.group(1), m.end())
                end = n if end < 0 else end + 1 + len(m.group(1))
            else:
                end = m.end()
                while end < n and src[end] != '"':
                    end += 2 if src[end] == "\\" else 1
                end += 1
            blank(i, end)
            i = end
        elif (m := CHAR.match(src, i)) and (i == 0 or not IDENT.match(src[i - 1])):
            blank(i, m.end())
            i = m.end()
        else:
            i += 1
    return "".join(out)


def attributes_above(text: str, pos: int) -> list[str]:
    """The `#[...]` attributes directly above `pos`, nearest first."""
    attrs = []
    while True:
        k = pos - 1
        while k >= 0 and text[k].isspace():
            k -= 1
        if k < 0 or text[k] != "]":
            return attrs
        depth, s = 0, k
        while s >= 0:
            depth += {"]": 1, "[": -1}.get(text[s], 0)
            if depth == 0:
                break
            s -= 1
        h = s - 1
        while h >= 0 and text[h] in " \t!":
            h -= 1
        if h < 0 or text[h] != "#":
            return attrs
        attrs.append(text[h : k + 1])
        pos = h


def inline_test_modules(source: str) -> list[tuple[int, str]]:
    """(line, name) of every inline `#[cfg(test)] mod name { ... }`; `mod name;` is accepted."""
    text = blank_literals(source)
    found = []
    for m in INLINE_MOD.finditer(text):
        start = m.start() + len(m.group(0)) - len(m.group(0).lstrip())
        if any(TEST_CFG.search(a) for a in attributes_above(text, start)):
            found.append((text.count("\n", 0, m.start()) + 1, m.group(1)))
    return found


def is_hand_src(f: SourceFile) -> bool:
    """A hand-written file in a package's src/ (the folder is `src`, `src/<dir>` or `<pkg>/src...`)."""
    return not f.generated and re.search(r"(^|/)src(/|$)", f.folder) is not None


# --- comparing ---------------------------------------------------------------------------------


@dataclass
class Measured:
    totals: dict[str, int] = field(default_factory=dict)
    rows: dict[tuple[str, str], int] = field(default_factory=dict)
    # Where each row's findings are, to name them when the row rises.
    where: dict[tuple[str, str], list[str]] = field(default_factory=dict)
    rows_measured: bool = False

    def add(self, bucket: str, lint: str, place: str) -> None:
        key = (bucket, lint)
        self.rows[key] = self.rows.get(key, 0) + 1
        self.where.setdefault(key, []).append(place)


def folder_of_bucket(bucket: str) -> str:
    return bucket[len(GENERATED) :] if bucket.startswith(GENERATED) else bucket


@dataclass
class Verdict:
    failed: list[str] = field(default_factory=list)
    notices: list[str] = field(default_factory=list)
    table: list[tuple[str, int, str]] = field(default_factory=list)
    lower: list[str] = field(default_factory=list)


def compare(baseline: Baseline | None, now: Measured, folders: set[str] | None) -> Verdict:
    """Totals and rows against the baseline. `folders` limits which rows (and folder-scoped
    totals) may fail; the rest are shown."""
    v = Verdict()
    for name in METRICS:
        if name not in now.totals:
            continue
        count = now.totals[name]
        base = None if baseline is None else baseline.totals.get(name)
        if base is None:
            verdict = "recorded" if baseline is not None else "report only"
        elif count > base:
            if folders is not None and name in FOLDER_SCOPED and "per-folder" in baseline.options:
                verdict = f"above baseline {base}, judged by the rows of the changed folders"
            else:
                verdict = f"ABOVE baseline {base}"
                v.failed.append(f"{name} rose from {base} to {count}")
        elif count < base:
            verdict = f"below baseline {base}: lower it"
            v.lower.append(f"{name}: {base} -> {count}")
        else:
            verdict = "at baseline"
        v.table.append((name, count, verdict))

    if baseline is None or "per-folder" not in baseline.options or not now.rows_measured:
        return v
    for key in sorted(set(baseline.rows) | set(now.rows)):
        count, base = now.rows.get(key, 0), baseline.rows.get(key, 0)
        bucket, lint = key
        if folders is not None and folder_of_bucket(bucket) not in folders:
            if count > base:
                v.notices.append(f"{bucket} {lint}: {count} (baseline {base}), outside the changed folders")
            continue
        if count > base:
            v.failed.append(f"{bucket} {lint} rose from {base} to {count}")
            v.failed += [f"    {p}" for p in now.where.get(key, [])[:20]]
        elif count < base:
            v.lower.append(f"{bucket} {lint}: {base} -> {count}")
    return v


# --- the guard ---------------------------------------------------------------------------------
# Every guarded file becomes a dict of measures, name -> (kind, value):
#   ("count", int)          higher is worse
#   ("set", frozenset)      an entry not seen before is worse
#   ("required", frozenset) an entry dropped is worse (options)
#   ("loose", (rank, label)) a higher rank is looser


def git(*args: str, check: bool = True) -> str | None:
    r = subprocess.run(["git", *args], capture_output=True, text=True, check=False)
    if r.returncode != 0:
        if check:
            raise GateError(f"git {' '.join(args)}: {r.stderr.strip()}")
        return None
    return r.stdout


def read_at(rev: str | None, path: str) -> str | None:
    """A file's text at a commit, or in the working tree when rev is None; None when absent."""
    if rev is None:
        return Path(path).read_text(encoding="utf-8") if Path(path).is_file() else None
    return git("show", f"{rev}:./{path}", check=False)


def gate_baseline_measures(text: str) -> dict:
    base = parse_baseline(text)
    out: dict = {name: ("count", n) for name, n in base.totals.items()}
    out["options"] = ("required", frozenset(base.options))
    out.update({f"row {b} {lint}": ("count", n) for (b, lint), n in base.rows.items()})
    return out


def rules_baseline_measures(text: str) -> dict:
    # The file is flat: `key: <int>`, `key: []`, or `key:` followed by `- item` lines.
    out: dict = {}
    current = None
    for raw in text.splitlines():
        line = raw.split(" #", 1)[0].rstrip() if not raw.lstrip().startswith("#") else ""
        if not line.strip():
            continue
        m = re.match(r"^([A-Za-z_][\w-]*):\s*(.*)$", line)
        if m:
            key, val = m.group(1), m.group(2).strip()
            current = None
            if re.fullmatch(r"-?\d+", val):
                out[key] = ("count", int(val))
            elif val in ("[]", ""):
                out[key] = ("set", frozenset())
                current = key if val == "" else None
            continue
        m = re.match(r"^\s*-\s*(.+)$", line)
        if m and current:
            out[current] = ("set", out[current][1] | {m.group(1).strip().strip("'\"")})
    return out


LEVEL = {"deny": 0, "warn": 1, "allow": 2}
UNMAINTAINED = {"all": 0, "workspace": 1, "transitive": 2, "none": 3}
# cargo-deny's defaults, so a removed key reads as the level cargo-deny would then use.
DENY_LEVELS = {
    ("advisories", "unmaintained"): ("all", UNMAINTAINED),
    ("advisories", "yanked"): ("warn", LEVEL),
    ("advisories", "unsound"): ("all", UNMAINTAINED),
    ("bans", "multiple-versions"): ("warn", LEVEL),
    ("bans", "wildcards"): ("allow", LEVEL),
    ("sources", "unknown-registry"): ("warn", LEVEL),
    ("sources", "unknown-git"): ("warn", LEVEL),
}


def toml_loads(text: str) -> dict:
    try:
        import tomllib
    except ModuleNotFoundError as err:  # Python < 3.11
        raise GateError("the guard needs Python 3.11 or later (tomllib)") from err
    try:
        return tomllib.loads(text)
    except tomllib.TOMLDecodeError as err:
        raise ValueError(str(err)) from err


def deny_measures(text: str) -> dict:
    d = toml_loads(text)
    out: dict = {}

    def entries(section: str, key: str, name_of=lambda e: e if isinstance(e, str) else str(e)) -> None:
        items = d.get(section, {}).get(key, [])
        out[f"{section}.{key}"] = ("set", frozenset(name_of(e) for e in items))

    def crate(e):
        return e if isinstance(e, str) else e.get("crate", e.get("name", str(e)))

    entries("advisories", "ignore", lambda e: e if isinstance(e, str) else e.get("id", str(e)))
    entries("licenses", "allow")
    entries("bans", "skip", crate)
    entries("bans", "skip-tree", crate)
    entries("sources", "allow-git")
    entries("sources", "allow-registry")
    exc = set()
    for e in d.get("licenses", {}).get("exceptions", []):
        for lic in e.get("allow", []):
            exc.add(f"{e.get('crate', e.get('name'))}: {lic}")
    out["licenses.exceptions"] = ("set", frozenset(exc))
    for (section, key), (default, scale) in DENY_LEVELS.items():
        level = d.get(section, {}).get(key, default)
        out[f"{section}.{key}"] = ("loose", (scale.get(level, max(scale.values())), level))
    threshold = d.get("licenses", {}).get("confidence-threshold", 0.8)
    out["licenses.confidence-threshold"] = ("loose", (-float(threshold), threshold))
    return out


LINT_LEVEL = {"forbid": 0, "deny": 1, "warn": 2, "allow": 3}


def cargo_lint_measures(text: str) -> dict:
    d = toml_loads(text)
    out: dict = {}
    tables = [("lints", d.get("lints", {})), ("workspace.lints", d.get("workspace", {}).get("lints", {}))]
    for prefix, lints in tables:
        if not isinstance(lints, dict):
            continue
        for tool, table in lints.items():
            if not isinstance(table, dict):
                continue
            for name, spec in table.items():
                level = spec if isinstance(spec, str) else spec.get("level", "warn")
                out[f"[{prefix}.{tool}] {name}"] = ("loose", (LINT_LEVEL.get(level, 3), level))
    return out


def guarded_files(baseline_path: str) -> dict:
    return {
        baseline_path: gate_baseline_measures,
        "schema/rules.baseline.yaml": rules_baseline_measures,
        "deny.toml": deny_measures,
        "Cargo.toml": cargo_lint_measures,
    }


# A lint removed from Cargo.toml falls back to the compiler's default, read here as warn:
# removing `forbid` or `deny` loosens it, removing `allow` does not.
MISSING_LOOSE = {"Cargo.toml": (LINT_LEVEL["warn"], "unset")}


def rises(path: str, head: dict, main: dict, mb: dict | None, base_ref: str = "origin/main") -> list[str]:
    """Readable rises of head over main that main moving on since the merge base does not explain."""
    found = []
    mb = mb if mb is not None else main
    for name in sorted(set(head) | set(main)):
        kind = (head.get(name) or main.get(name))[0]
        if kind == "count":
            h, m, b = (x.get(name, ("count", 0))[1] for x in (head, main, mb))
            if h > m and h > b:
                found.append(f"{path} {name}: {h} ({base_ref} {m})")
        elif kind == "set":
            h, m, b = (x.get(name, ("set", frozenset()))[1] for x in (head, main, mb))
            new = sorted(h - m - b)
            if new:
                shown = ", ".join(new[:8]) + (" ..." if len(new) > 8 else "")
                found.append(f"{path} {name}: {len(h)} entries ({base_ref} {len(m)}), new: {shown}")
        elif kind == "required":
            h, m, b = (x.get(name, ("required", frozenset()))[1] for x in (head, main, mb))
            dropped = sorted((m & b) - h)
            if dropped:
                found.append(f"{path} {name}: {', '.join(dropped)} removed, a looser gate")
        else:
            missing = MISSING_LOOSE.get(path, (-1e9, "unset"))
            h, m, b = (x.get(name, ("loose", missing))[1] for x in (head, main, mb))
            if h[0] > m[0] and h[0] > b[0]:
                found.append(f"{path} {name}: {h[1]} ({base_ref} {m[1]}), a looser setting")
    return found


def without_new_rows(head: dict, main: dict) -> dict:
    """Before the first per-folder baseline reaches main, its rows only split totals that the
    guard still compares, so they are not new debt."""
    if any(k.startswith("row ") for k in main):
        return head
    return {k: v for k, v in head.items() if not k.startswith("row ")}


def trailers(rev: str, merge_base: str) -> list[tuple[str, str, str]]:
    """(commit, path, reason) for every Baseline-Raise trailer on the branch."""
    log = git("log", f"--format=%h%x1f%(trailers:key={TRAILER},valueonly,separator=%x1e)%x1d", f"{merge_base}..{rev}")
    out = []
    for rec in (log or "").split("\x1d"):
        if "\x1f" not in rec:
            continue
        sha, vals = rec.strip("\n").split("\x1f", 1)
        for v in vals.split("\x1e"):
            v = " ".join(v.split())
            if not v:
                continue
            path, _, reason = v.partition(":")
            out.append((sha, path.strip(), reason.strip()))
    return out


def guard(baseline_path: str, candidate: str | None = None, base_ref: str | None = None) -> int:
    """0 nothing rose (or every raise carries a trailer), 1 a count rose. `candidate` checks
    a proposed baseline text in place of the committed one, and only that file (--write)."""
    base_ref = base_ref or os.environ.get("RUST_GATE_BASE", "origin/main")
    if git("rev-parse", "--verify", "--quiet", f"{base_ref}^{{commit}}", check=False) is None:
        raise GateError(f"{base_ref} is not known here; run `git fetch origin` first")
    merge_base = (git("merge-base", base_ref, "HEAD", check=False) or "").strip()
    parsers = guarded_files(baseline_path)
    paths = [baseline_path] if candidate is not None else list(parsers)

    def measure(path: str, text: str | None) -> dict | None:
        if text is None:
            return None
        try:
            return parsers[path](text)
        except (ValueError, AttributeError) as err:
            raise GateError(f"cannot read {path}: {err}") from err

    raised: dict[str, list[str]] = {}
    for path in paths:
        head_text = candidate if candidate is not None else read_at(None, path)
        main_text = read_at(base_ref, path)
        if main_text is None:
            print(f"note guard: {path} is not on {base_ref}; nothing to compare, not a rise")
            continue
        if head_text is None:
            raised[path] = [f"{path}: deleted, while {base_ref} holds it"]
            continue
        head, main = measure(path, head_text), measure(path, main_text)
        mb = measure(path, read_at(merge_base, path)) if merge_base else None
        if path == baseline_path:
            head = without_new_rows(head, main)
        found = rises(path, head, main, mb, base_ref)
        if found:
            raised[path] = found

    excused: dict[str, list[tuple[str, str]]] = {}
    bad = []
    for sha, path, reason in trailers("HEAD", merge_base) if merge_base else []:
        if path not in parsers:
            bad.append(f"{sha}: `{TRAILER}: {path}: ...` names no guarded file ({', '.join(parsers)})")
        elif len(reason) < MIN_REASON:
            bad.append(f"{sha}: `{TRAILER}: {path}:` needs a reason of at least {MIN_REASON} characters")
        elif path in raised:
            excused.setdefault(path, []).append((sha, reason))
        elif path in paths:
            print(f"note guard: unused {TRAILER} trailer {sha}: {path} (no count in it rose)")
    for b in bad:
        print(f"::error::guard: bad trailer {b}")

    status = 1 if bad else 0
    for path, found in raised.items():
        if path in excused:
            bar = "!" * 96
            print(bar, file=sys.stderr)
            print(f"!!! BASELINE RAISED with an explicit {TRAILER} trailer: {path}", file=sys.stderr)
            for f in found:
                print(f"!!!   {f}", file=sys.stderr)
            for sha, reason in excused[path]:
                print(f"!!!   commit {sha}: {reason}", file=sys.stderr)
            print("!!! State this raise in the PR; every raise is reported to the owner.", file=sys.stderr)
            print(bar, file=sys.stderr)
        elif candidate is None:
            status = 1
            for f in found:
                print(f"::error::guard: {f}")
            print(f"     counts in {path} may only go down. Fix the new findings; if the raise is truly")
            print("     intended, add a trailer to a commit on this branch, stated in the PR:")
            print(f"       {TRAILER}: {path}: <why this debt is accepted>")
        else:
            status = 1
            for f in found:
                print(f"::error::guard: {f}")

    if candidate is None:
        changed = set((git("diff", "--relative", "--name-only", merge_base, "HEAD") or "").split()) if merge_base else set()
        changed |= set((git("diff", "--relative", "--name-only", "HEAD", check=False) or "").split())
        gate = sorted(p for p in changed if GATE_FILES.match(p))
        if gate:
            print(f"note guard: this branch changes the gate itself ({', '.join(gate)}); say so in the PR")
    if status == 0:
        extra = f", RAISED with a trailer: {', '.join(sorted(excused))}" if excused else ""
        print(f"ok   guard: no ratchet rose against {base_ref} ({', '.join(paths)}){extra}")
    return status


def guard_on(options: set[str], baseline_path: str) -> bool:
    """On when the baseline or origin/main's copy of it names the option: a change cannot turn
    the guard off by deleting the option in the same change."""
    if "guard" in options:
        return True
    base_ref = os.environ.get("RUST_GATE_BASE", "origin/main")
    text = read_at(base_ref, baseline_path) if git("rev-parse", "--git-dir", check=False) else None
    try:
        return text is not None and "guard" in parse_baseline(text).options
    except ValueError:
        return False


def changed_folders(files: dict[str, SourceFile], packages: set[str]) -> set[str]:
    base_ref = os.environ.get("RUST_GATE_BASE", "origin/main")
    merge_base = (git("merge-base", base_ref, "HEAD") or "").strip()
    paths = set((git("diff", "--relative", "--name-only", merge_base, "HEAD") or "").split())
    paths |= set((git("diff", "--relative", "--name-only", "HEAD") or "").split())
    paths |= set((git("ls-files", "--others", "--exclude-standard") or "").split())
    return {folder_of(p, packages) for p in paths if p.endswith(".rs")}


# --- the run -----------------------------------------------------------------------------------


def measure_all(args: argparse.Namespace, options: set[str], root: Path) -> tuple[Measured, list[str]]:
    now = Measured()
    broken: list[str] = []
    files, packages = inventory(root)
    per_folder = "per-folder" in options

    try:
        unformatted = measure_fmt(root)
        now.totals["fmt_files"] = len(unformatted)
        if per_folder:
            for p in sorted(unformatted):
                now.add(bucket_of(p, files, packages), FMT_LINT, p)
    except (RuntimeError, OSError) as err:
        broken.append(f"fmt_files could not be measured: {err}")

    if not args.skip_clippy:
        try:
            counts, findings = measure_clippy(root)
            now.totals.update(counts)
            if per_folder:
                # The rows are the ratchet, so the totals they break down become their sums: a
                # finding the rows leave out (test code) then moves no total either.
                sums = {"clippy_warnings": 0, "clippy_pedantic": 0, "unwrap_expect": 0}
                for f in findings:
                    if f.lint in TEST_CODE_ALLOWED and is_test_code(f.path):
                        continue
                    now.add(bucket_of(f.path, files, packages), f.lint, f"{f.path}:{f.line}:{f.column}")
                    kind = "unwrap_expect" if f.lint in RESTRICTION else "clippy_pedantic" if f.pedantic else "clippy_warnings"
                    sums[kind] += 1
                now.totals.update(sums)
                now.rows_measured = True
        except (RuntimeError, OSError) as err:
            broken.append(f"clippy could not be measured: {err}")

    if "allow-reasons" in options:
        total = 0
        for f in files.values():
            for line in allows_without_reason((root / f.path).read_text(encoding="utf-8", errors="replace")):
                total += 1
                if per_folder:
                    now.add(f.bucket, ALLOW_LINT, f"{f.path}:{line}")
        now.totals["allow_without_reason"] = total

    if "inline-tests" in options:
        found = []
        for f in files.values():
            if is_hand_src(f):
                text = (root / f.path).read_text(encoding="utf-8", errors="replace")
                found += [f"{f.path}:{line}: mod {name} {{ ... }}" for line, name in inline_test_modules(text)]
        now.totals["inline_test_modules"] = len(found)
        for item in found[:20]:
            print(f"inline test module: {item}", file=sys.stderr)

    measures = (("deny_errors", measure_deny), ("schema", measure_schema))
    for name, measure in measures[1:] if args.skip_deny else measures:
        try:
            value = measure()
        except (RuntimeError, OSError) as err:
            broken.append(f"{name} could not be measured: {err}")
            continue
        if isinstance(value, dict):
            now.totals.update(value)
        elif value is not None:
            now.totals[name] = value

    if per_folder and now.rows_measured:
        hand = sum(n for (b, _), n in now.rows.items() if not b.startswith(GENERATED))
        gen = sum(n for (b, _), n in now.rows.items() if b.startswith(GENERATED))
        n_gen = sum(1 for f in files.values() if f.generated)
        print(f"per-folder: {hand} findings in hand-written and {gen} in generated files "
              f"({len(files) - n_gen} hand-written, {n_gen} generated .rs files)")
    return now, broken


def write_baseline(path: Path, old: Baseline | None, now: Measured, options: set[str], guarded: bool) -> int:
    new = Baseline(totals=dict(now.totals), options=set(options))
    if "per-folder" in options:
        new.rows = dict(now.rows) if now.rows_measured else dict(old.rows if old else {})
    # A total this run could not measure (clippy skipped, no METAPHOR_SCHEMA_BIN, no cargo-deny)
    # keeps its committed value: a rewrite never drops a ratchet.
    for name, value in (old.totals if old else {}).items():
        if name in METRICS and name not in new.totals:
            new.totals[name] = value
            print(f"note: {name} was not measured; keeping its baseline {value}")
    # --write only lowers what the file already holds; new totals and rows start at today's count.
    rose = [f"{n}: {old.totals[n]} -> {v}" for n, v in new.totals.items() if old and n in old.totals and v > old.totals[n]]
    if old and old.rows and "per-folder" in old.options:
        rose += [f"{b} {lint}: {old.rows.get((b, lint), 0)} -> {v}" for (b, lint), v in new.rows.items()
                 if v > old.rows.get((b, lint), 0)]
    text = render_baseline(new)
    refused = bool(rose)
    if guarded and not refused:
        refused = guard(str(path), candidate=text) != 0
    if refused:
        for item in rose:
            print(f"::error::--write: {item} would rise")
        reason = os.environ.get("BASELINE_RAISE_REASON", "").strip()
        if not reason:
            print(f"rust-gate: --write REFUSED: a count would rise; {path} is unchanged. Fix the findings instead.")
            return 1
        print(f"!!! rust-gate: --write records a RAISED baseline because BASELINE_RAISE_REASON is set: {reason}", file=sys.stderr)
        print("!!! The guard still fails until a commit on this branch carries the trailer:", file=sys.stderr)
        print(f"!!!   {TRAILER}: {path}: {reason}", file=sys.stderr)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    print(f"wrote {path}")
    print(text, end="")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true", help="write the measured counts as the baseline (refuses a rise)")
    mode.add_argument("--report", action="store_true", help="print the counts and never fail")
    parser.add_argument("--skip-clippy", action="store_true", help="measure without compiling (fmt, deny, schema only)")
    parser.add_argument("--list-files", action="store_true", help="print each .rs file as path, hand|generated, folder; then stop")
    parser.add_argument("--skip-deny", action="store_true", help="do not run cargo deny (a caller that runs it itself)")
    parser.add_argument("--per-folder", action="store_true", help="count clippy, fmt and allow findings per folder and lint")
    parser.add_argument("--allow-reasons", action="store_true", help="count #[allow]/#[expect] attributes without a reason")
    parser.add_argument("--inline-tests", action="store_true", help="count inline #[cfg(test)] modules in hand-written src/")
    parser.add_argument("--guard", action="store_true", help="check no ratchet file rose against origin/main")
    scope = parser.add_mutually_exclusive_group()
    scope.add_argument("--changed", action="store_true", help="fail rows only in folders changed since RUST_GATE_BASE")
    scope.add_argument("--folders", help="fail rows only in these folders (comma list)")
    args = parser.parse_args(argv)

    root = Path.cwd()
    if args.list_files:
        files, _ = inventory(root)
        for f in sorted(files.values(), key=lambda f: f.path):
            print(f"{f.path}\t{'generated' if f.generated else 'hand'}\t{f.folder}")
        return 0
    baseline_path = Path(os.environ.get("RUST_GATE_BASELINE", ".github/rust-gate.baseline"))
    try:
        baseline = read_baseline(baseline_path)
    except ValueError as err:
        print(f"::error::cannot read {baseline_path}: {err}")
        return 2
    flags = {o for o in OPTIONS if getattr(args, o.replace("-", "_"))}
    options = (baseline.options if baseline else set()) | flags
    if flags - (baseline.options if baseline else set()):
        print(f"note: options turned on by flag: {', '.join(sorted(flags))}; --write records them")
    # A tool that cannot measure fails the run only where the repository has opted in;
    # elsewhere it is reported, so the gate never turns a repository red on its own.
    strict = baseline is not None and not args.report

    try:
        guarded = not args.report and guard_on(options, str(baseline_path))
        now, broken = measure_all(args, options, root)
        for item in broken:
            print(f"::{'error' if strict else 'warning'}::{item}")
        if args.write:
            return write_baseline(baseline_path, baseline, now, options, guarded)

        folders = None
        if args.folders:
            folders = {f.strip().rstrip("/") for f in args.folders.split(",") if f.strip()}
        elif args.changed:
            files, packages = inventory(root)
            folders = changed_folders(files, packages)
            print(f"changed folders: {', '.join(sorted(folders)) or 'none'}")
        guard_status = guard(str(baseline_path)) if guarded and baseline is not None else 0
    except GateError as err:
        print(f"::error::{err}")
        return 2

    v = compare(baseline, now, folders)
    width = max((len(r[0]) for r in v.table), default=0)
    for name, count, verdict in v.table:
        print(f"{name:<{width}}  {count:>6}  {verdict}")
    for note in v.notices:
        print(f"note: {note}")
    if v.lower:
        print(f"::notice::the baseline can go down; run scripts/rust-gate.py --write and commit {baseline_path}:")
        for item in v.lower:
            print(f"    {item}")

    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as out:
            out.write("### Rust quality ratchet\n\n| metric | count | verdict |\n|---|---:|---|\n")
            out.writelines(f"| {n} | {c} | {d} |\n" for n, c, d in v.table)
            if baseline is None:
                out.write(f"\nNo `{baseline_path}` yet. Commit this to start the ratchet:\n\n```\n")
                out.write(render_baseline(Baseline(totals=now.totals, rows=now.rows, options=options)))
                out.write("```\n")

    if baseline is None:
        print(f"::notice::no {baseline_path}; this run only reports. Run scripts/rust-gate.py --write and commit the file to start the ratchet.")
        print(render_baseline(Baseline(totals=now.totals, rows=now.rows, options=options)), end="")
        return 0
    if args.report:
        if now.rows_measured or now.rows:
            for (bucket, lint), n in sorted(now.rows.items()):
                print(f"{bucket}\t{lint}\t{n}")
        return 0
    failed = (list(broken) if strict else []) + v.failed
    for item in v.failed:
        print(item if item.startswith("    ") else f"::error::{item}")
    return 1 if failed or guard_status else 0


if __name__ == "__main__":
    sys.exit(main())
