#!/usr/bin/env python3
"""Refuse a new dependency between backbone modules.

A backbone module may depend on the framework crates freely, but a dependency on another
module couples two bounded contexts: it decides build order, release order and what a
consumer must compose. Every module-to-module edge therefore has to be listed in
`scripts/module-deps.allow`. The list holds the edges that exist today, so the check is
green now and fails only when an edge is added without being reviewed; removing an edge
asks for its line to go too, so the list never outlives the code.

  scripts/module-deps.py path/to/module            # check one module (CI runs this)
  scripts/module-deps.py --all path/to/modules     # check every Cargo.toml one level below
  scripts/module-deps.py --print --all path/to/modules   # print the edges found, for review
  scripts/module-deps.py --framework Cargo.toml    # the allowlist's framework set equals
                                                   # this workspace's members

The allowlist has two kinds of lines:

  framework <crate>                  any module may depend on it
  edge <from> <to> <kind>            kind: normal, dev or build

<from> and <to> are package names (not directory names). Optional dependencies and
target-specific tables count the same as plain ones.
"""

from __future__ import annotations

import argparse
import sys
import tomllib
from pathlib import Path

DEFAULT_ALLOW = Path(__file__).with_name("module-deps.allow")
KINDS = {"dependencies": "normal", "dev-dependencies": "dev", "build-dependencies": "build"}


def load_allow(path: Path) -> tuple[set[str], set[tuple[str, str, str]]]:
    framework: set[str] = set()
    edges: set[tuple[str, str, str]] = set()
    for number, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.split("#", 1)[0].split()
        if not line:
            continue
        if line[0] == "framework" and len(line) == 2:
            framework.add(line[1])
        elif line[0] == "edge" and len(line) == 4 and line[3] in KINDS.values():
            edges.add((line[1], line[2], line[3]))
        else:
            raise SystemExit(f"{path}:{number}: cannot read {raw.strip()!r}")
    return framework, edges


def module_edges(manifest: Path, framework: set[str]) -> tuple[str | None, set[tuple[str, str, str]]]:
    """The package name and its dependencies on backbone crates outside the framework."""
    data = tomllib.loads(manifest.read_text(encoding="utf-8"))
    name = data.get("package", {}).get("name")
    if name is None:
        return None, set()  # a virtual workspace manifest is not a module
    tables = [data]
    tables += [t for t in data.get("target", {}).values() if isinstance(t, dict)]
    edges = set()
    for table in tables:
        for section, kind in KINDS.items():
            for key, spec in table.get(section, {}).items():
                dep = spec.get("package", key) if isinstance(spec, dict) else key
                if dep.startswith("backbone-") and dep not in framework and dep != name:
                    edges.add((name, dep, kind))
    return name, edges


def manifests(paths: list[str], every: bool) -> list[Path]:
    found = []
    for raw in paths:
        root = Path(raw)
        if every:
            found += sorted(p for p in root.glob("*/Cargo.toml"))
        else:
            found.append(root / "Cargo.toml" if root.is_dir() else root)
    return found


def check_framework(workspace: Path, framework: set[str]) -> int:
    members = set(tomllib.loads(workspace.read_text(encoding="utf-8"))["workspace"]["members"])
    names = {
        tomllib.loads((workspace.parent / m / "Cargo.toml").read_text(encoding="utf-8"))["package"]["name"]
        for m in members
    }
    missing, extra = names - framework, framework - names
    for crate in sorted(missing):
        print(f"::error::framework crate {crate} is missing from the module-deps allowlist")
    for crate in sorted(extra):
        print(f"::error::{crate} is listed as a framework crate but is not a workspace member")
    print(f"{len(names)} framework crates; {len(missing) + len(extra)} mismatch(es)")
    return 1 if missing or extra else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("paths", nargs="*", default=["."])
    parser.add_argument("--all", action="store_true", help="treat each path as a directory of module repositories")
    parser.add_argument("--allow", type=Path, default=DEFAULT_ALLOW, help="allowlist file")
    parser.add_argument("--print", action="store_true", help="print the edges found as allowlist lines")
    parser.add_argument("--framework", type=Path, help="check the framework set against this workspace Cargo.toml")
    args = parser.parse_args()

    framework, allowed = load_allow(args.allow)
    if args.framework:
        return check_framework(args.framework, framework)

    found: set[tuple[str, str, str]] = set()
    checked: list[str] = []
    for manifest in manifests(args.paths, args.all):
        name, edges = module_edges(manifest, framework)
        if name is not None:
            checked.append(name)
            found |= edges
    if args.print:
        for edge in sorted(found):
            print("edge " + " ".join(edge))
        return 0

    new = sorted(found - allowed)
    for src, dst, kind in new:
        print(f"::error::{src} gained a {kind} dependency on the module {dst}; modules stay independent "
              f"unless the edge is reviewed and added to backbone-framework scripts/module-deps.allow")
    gone = sorted(e for e in allowed - found if e[0] in checked)
    for src, dst, kind in gone:
        print(f"::notice::{src} no longer depends on {dst} ({kind}); remove the edge from scripts/module-deps.allow")
    print(f"{len(checked)} module(s) checked; {len(found)} module edge(s); {len(new)} not allowed")
    return 1 if new else 0


if __name__ == "__main__":
    sys.exit(main())
