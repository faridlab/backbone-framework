#!/usr/bin/env bash
# Gate and release one backbone crate (a module repository) to crates.io from this machine.
#
#   scripts/release-crate.sh <crate-repo-dir> [--dry-run] [--rust-gate ratchet|report|off]
#                            [--framework-ref <ref>]
#
# Runs the gate .github/workflows/crate-release.yml ran, in the same order:
#   1. refuse a dirty tree, or a HEAD that is not exactly origin/main (on main or detached);
#   2. plan: is `version` already on crates.io? refuse a v<version> tag on origin while the version
#      is unpublished, and a version behind origin's latest v* tag;
#   3. cargo build --lib, cargo test --lib (--locked when Cargo.lock is committed);
#   4. with a schema/ directory: the rule ratchet, `metaphor-schema schema rules . --check-baseline`,
#      with metaphor-schema pinned to SCHEMA_PLUGIN_VERSION (default 0.41.0, as the workflow);
#   5. scripts/module-deps.py against scripts/module-deps.allow, both read from
#      backbone-framework's origin/<framework-ref> (default main), as the workflow did;
#   6. the package contents audit (migrations/ and schema/ shipped, no hidden or secret files);
#   7. scripts/rust-gate.py: holds every count to a committed .github/rust-gate.baseline and
#      fails above it (ratchet); without a baseline, or with --rust-gate report, it only reports;
#   8. the build left no change in the tree; cargo publish --dry-run.
# Without --dry-run, and only when the version is not yet on crates.io, it then runs
# `cargo publish`, creates and pushes the annotated v<version> tag (only after the publish
# succeeded, so a tag always names a published release) and prints the crates.io URL.
#
# The token is the one `cargo login` stored, or CARGO_REGISTRY_TOKEN; it is never printed.
# Honours CARGO_TARGET_DIR; METAPHOR_SCHEMA_BIN skips the metaphor-schema download.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
framework_dir=$(cd "$here/.." && pwd)
# shellcheck source=release-common.sh
. "$here/release-common.sh"

usage() { sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }

crate_dir="" dry_run=false rust_gate=ratchet framework_ref=main
while [ "$#" -gt 0 ]; do
  case "$1" in
    --dry-run) dry_run=true ;;
    --rust-gate) [ "$#" -ge 2 ] || usage; rust_gate=$2; shift ;;
    --framework-ref) [ "$#" -ge 2 ] || usage; framework_ref=$2; shift ;;
    -h|--help) usage ;;
    -*) usage ;;
    *) [ -z "$crate_dir" ] || usage; crate_dir=$1 ;;
  esac
  shift
done
[ -n "$crate_dir" ] || usage
case "$rust_gate" in ratchet|report|off) ;; *) usage ;; esac
[ -d "$crate_dir" ] || die "$crate_dir is not a directory"
crate_dir=$(cd "$crate_dir" && pwd)
schema_version=${SCHEMA_PLUGIN_VERSION:-0.41.0}

need_tools cargo git python3 curl tar
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$crate_dir"

say "Repository $crate_dir"
require_clean_main "$crate_dir"

say "Read the package"
cargo metadata --format-version 1 --no-deps > "$work/meta.json"
read -r name version <<EOF
$(python3 -c '
import json, sys
meta = json.load(open(sys.argv[1]))
root = (meta.get("resolve") or {}).get("root")
pkgs = [p for p in meta["packages"] if p["id"] == root] if root else meta["packages"]
if len(pkgs) != 1:
    sys.exit("expected one package in this repository")
print(pkgs[0]["name"], pkgs[0]["version"])
' "$work/meta.json")
EOF
[ -n "${version:-}" ] || die "could not read the package name and version"
LOCKED=""
git ls-files --error-unmatch Cargo.lock >/dev/null 2>&1 && LOCKED=--locked
export LOCKED
note "package $name $version ${LOCKED:-(no committed Cargo.lock)}"

say "Decide whether this run releases"
published=$(published_count "$name" "$version")
tag="v$version"
remote_release_tags "$crate_dir" > "$work/tags"
tagged=false
grep -qx "$tag" "$work/tags" && tagged=true
latest=$(head -n 1 "$work/tags")
if [ -n "$latest" ]; then
  lowest=$(printf '%s\n%s\n' "$version" "${latest#v}" | sort -V | head -n 1)
  [ "$lowest" = "${latest#v}" ] \
    || die "version $version is behind the latest release tag $latest; bump it"
  note "version $version is not behind the latest tag $latest"
fi
release=false
if [ "$published" != 0 ]; then
  note "$name $version is already on crates.io; this run only gates"
elif [ "$tagged" = true ]; then
  die "tag $tag exists but $name $version is not on crates.io; bump the version rather than reuse a tag"
else
  release=true
  note "$name $version is new; $([ "$dry_run" = true ] && echo "a run without --dry-run publishes it" || echo "this run publishes it")"
fi

say "Build"
cargo build --lib $LOCKED

say "Library tests"
cargo test --lib $LOCKED

if [ -d schema ] && [ -n "$(find schema -type f -print -quit)" ]; then
  if [ -z "${METAPHOR_SCHEMA_BIN:-}" ]; then
    case "$(uname -s)-$(uname -m)" in
      Darwin-arm64) target=aarch64-apple-darwin ;;
      Darwin-x86_64) target=x86_64-apple-darwin ;;
      Linux-aarch64|Linux-arm64) target=aarch64-unknown-linux-gnu ;;
      Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
      *) die "no metaphor-schema build for $(uname -s)-$(uname -m); set METAPHOR_SCHEMA_BIN" ;;
    esac
    cache="${XDG_CACHE_HOME:-$HOME/.cache}/backbone-release/metaphor-schema-$schema_version"
    if [ ! -x "$cache/metaphor-schema" ]; then
      say "Fetch metaphor-schema $schema_version ($target)"
      mkdir -p "$cache"
      curl -sSfL "https://github.com/faridlab/metaphor-plugin-schema/releases/download/v${schema_version}/metaphor-schema-${target}.tar.gz" \
        | tar -xz -C "$cache"
    fi
    METAPHOR_SCHEMA_BIN="$cache/metaphor-schema"
  fi
  export METAPHOR_SCHEMA_BIN
  say "Rule ratchet ($("$METAPHOR_SCHEMA_BIN" --version))"
  "$METAPHOR_SCHEMA_BIN" schema rules . --check-baseline
fi

# Kept outside the working tree: the publish refuses a tree the run changed.
say "Fetch the gate scripts from backbone-framework origin/$framework_ref"
git -C "$framework_dir" fetch --quiet origin "$framework_ref" \
  || die "could not fetch $framework_ref of backbone-framework in $framework_dir"
for f in module-deps.py module-deps.allow rust-gate.py; do
  git -C "$framework_dir" show "FETCH_HEAD:scripts/$f" > "$work/$f"
done
note "backbone-framework $(git -C "$framework_dir" rev-parse --short FETCH_HEAD)"

say "Module dependency allowlist"
python3 "$work/module-deps.py" --allow "$work/module-deps.allow" .

say "Audit the package contents"
cargo package --list $LOCKED --allow-dirty > "$work/package.list"
PACKAGE_LIST="$work/package.list" python3 - <<'PY'
import os, re, sys
files = [l.strip() for l in open(os.environ["PACKAGE_LIST"]) if l.strip()]
problems = []
for d in ("migrations", "schema"):
    if os.path.isdir(d) and not any(f.startswith(d + "/") for f in files):
        problems.append(f"{d}/ exists in the repository but is missing from the package")
hidden = [f for f in files if re.search(r"(^|/)\.(claude|github|env)", f) or re.search(r"\.(pem|key|p12)$", f)]
if hidden:
    problems.append("unwanted files in the package: " + ", ".join(hidden[:10]))
secret = re.compile(r"(AKIA[0-9A-Z]{16}|-----BEGIN [A-Z ]*PRIVATE KEY-----|ghp_[A-Za-z0-9]{30,}|sk_live_[A-Za-z0-9]{10,}|postgres(ql)?://[^:@/ ]+:[^@/ ]{6,}@[a-z0-9.-]+\.[a-z]{2,})")
generated = ("Cargo.toml.orig", ".cargo_vcs_info.json", "Cargo.lock")
leaks = []
for f in files:
    if f in generated or not os.path.isfile(f):
        continue
    text = open(f, errors="ignore").read()
    if secret.search(text) and "cfg(test)" not in text:
        leaks.append(f)
if leaks:
    problems.append("secret-like content in: " + ", ".join(leaks[:10]))
for p in problems:
    print(f"error: {p}", file=sys.stderr)
print(f"    {len(files)} files packaged; {len(problems)} problem(s)")
sys.exit(1 if problems else 0)
PY

if [ "$rust_gate" != off ]; then
  baseline=${RUST_GATE_BASELINE:-.github/rust-gate.baseline}
  if [ "$rust_gate" = ratchet ] && [ -f "$baseline" ]; then
    say "Rust quality ratchet (against $baseline)"
    python3 "$work/rust-gate.py"
  else
    say "Rust quality ratchet (report only: $([ -f "$baseline" ] && echo "--rust-gate report" || echo "no $baseline committed"))"
    python3 "$work/rust-gate.py" --report || note "rust gate reported a failure; report mode does not stop the release"
  fi
fi

say "Dry-run the publish"
# A lock the build generated in a repository that does not commit one is not part
# of the release.
[ -n "$LOCKED" ] || rm -f Cargo.lock
dirty=$(git status --porcelain)
if [ -n "$dirty" ]; then
  printf '%s\n' "$dirty" >&2
  die "the gate left the working tree changed; a release is cut from the committed tree only"
fi
cargo publish --dry-run $LOCKED

if [ "$release" != true ]; then
  say "Gate passed; $name $version is already on crates.io, nothing to publish"
  exit 0
fi
if [ "$dry_run" = true ]; then
  say "Gate passed (dry run); $name $version would be published and tagged $tag"
  exit 0
fi

say "Publish $name $version"
require_token
require_clean_main "$crate_dir"
require_tag_free "$crate_dir" "$tag"
cargo publish $LOCKED
tag_and_push "$crate_dir" "$tag"
say "Released https://crates.io/crates/$name/$version"
