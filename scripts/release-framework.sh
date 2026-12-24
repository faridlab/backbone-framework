#!/usr/bin/env bash
# Gate and release the backbone-framework workspace to crates.io from this machine.
#
#   scripts/release-framework.sh [--dry-run] [<framework-dir>]
#
# <framework-dir> defaults to the repository this script lives in. Runs what
# .github/workflows/release.yml and test.yml ran, in order:
#   1. refuse a dirty tree, or a HEAD that is not exactly origin/main (on main or detached);
#   2. scripts/check-release-version.sh: every crate carries [workspace.metadata.release].version
#      and that version is not behind the latest v* tag;
#   3. scripts/module-deps.py --framework: the allowlist names exactly the workspace members;
#   4. plan: which publishable members are not yet on crates.io at that version; a v<version>
#      tag that exists while any is missing is refused;
#   5. cargo deny check licenses;
#   6. scripts/rust-gate.py --guard: fmt, clippy, unwrap/expect and deny counts at or below
#      .github/rust-gate.baseline, and no ratchet file above origin/main's (a failing gate stops
#      the release; the pre-push hook and the test workflow run the same command);
#   7. cargo build and cargo test, --workspace --all-features, against a live Postgres: the
#      DATABASE_URL and BACKBONE_* DSNs from the environment when DATABASE_URL is set, otherwise
#      a throwaway postgres:16 container this script starts on a free local port and removes;
#   8. the build left no change in the tree; cargo publish --workspace --dry-run over the
#      members still missing (the whole workspace when none is missing).
# Without --dry-run, and only when some member is missing, it then runs
# `cargo publish --workspace` excluding the members already published (cargo orders the
# rest by dependency), creates and pushes the annotated v<version> tag, creates the GitHub
# Release with the CHANGELOG.md section as notes (needs `gh`), and prints the crates.io URLs.
#
# The token is the one `cargo login` stored, or CARGO_REGISTRY_TOKEN; it is never printed.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=release-common.sh
. "$here/release-common.sh"

usage() { sed -n '2,4p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }

dir="" dry_run=false
while [ "$#" -gt 0 ]; do
  case "$1" in
    --dry-run) dry_run=true ;;
    -h|--help|-*) usage ;;
    *) [ -z "$dir" ] || usage; dir=$1 ;;
  esac
  shift
done
[ -n "$dir" ] || dir="$here/.."
dir=$(cd "$dir" && pwd)

need_tools cargo cargo-deny git python3 curl
work=$(mktemp -d)
pg_container=""
cleanup() {
  [ -z "$pg_container" ] || docker rm -f "$pg_container" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
cd "$dir"

say "Repository $dir"
require_clean_main "$dir"

say "Every crate carries the release version"
"$dir/scripts/check-release-version.sh"

say "Module dependency allowlist names every framework crate"
python3 "$dir/scripts/module-deps.py" --framework Cargo.toml

say "Decide whether this run releases"
cargo metadata --format-version 1 --no-deps > "$work/meta.json"
version=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["metadata"]["release"]["version"])' "$work/meta.json")
names=$(python3 -c '
import json, sys
meta = json.load(open(sys.argv[1]))
print(" ".join(sorted(p["name"] for p in meta["packages"] if p.get("publish") != [])))
' "$work/meta.json")
published="" missing="" count=0
for name in $names; do
  count=$((count + 1))
  if [ "$(published_count "$name" "$version")" != 0 ]; then
    published="$published $name"
  else
    missing="$missing $name"
  fi
done
tag="v$version"
tagged=false
remote_release_tags "$dir" | grep -qx "$tag" && tagged=true
release=false
if [ -z "$missing" ]; then
  note "all $count crates are on crates.io at $version; this run only gates"
elif [ "$tagged" = true ]; then
  die "tag $tag exists but these crates are not on crates.io at $version:$missing; bump the release version rather than reuse a tag"
else
  release=true
  note "to publish at $version:$missing"
fi

say "Every dependency carries an allowed license"
cargo deny check licenses

say "The Rust quality gate holds"
python3 "$dir/scripts/rust-gate.py" --guard || die "the Rust gate failed; fix the findings (counts may only go down) before releasing"

if [ -z "${DATABASE_URL:-}" ]; then
  need_tools docker
  say "Start a throwaway Postgres for the live suites"
  pg_container="backbone-release-pg-$$"
  docker run -d --rm --name "$pg_container" \
    -e POSTGRES_USER=postgres -e POSTGRES_PASSWORD=postgres -e POSTGRES_DB=backbone_outbox \
    -p 127.0.0.1::5432 postgres:16 >/dev/null
  port=$(docker port "$pg_container" 5432/tcp | head -n 1 | sed 's/.*://')
  ready=false
  for _ in $(seq 1 60); do
    if docker exec "$pg_container" psql -U postgres -h 127.0.0.1 -d backbone_outbox -c 'select 1' >/dev/null 2>&1; then
      ready=true; break
    fi
    sleep 1
  done
  [ "$ready" = true ] || die "the throwaway Postgres did not become ready"
  admin="postgresql://postgres:postgres@127.0.0.1:$port/postgres"
  export DATABASE_URL="postgresql://postgres:postgres@127.0.0.1:$port/backbone_outbox"
  export BACKBONE_ORM_RLS_DSN="$admin" BACKBONE_TENANT_ADMIN_DSN="$admin"
  export BACKBONE_TENANT_ROUTER_DSN="$admin" BACKBONE_AUTH_ORG_DSN="$admin"
  export BACKBONE_AUTH_IDEMPOTENCY_DSN="$admin"
  note "postgres:16 on 127.0.0.1:$port (container $pg_container, removed on exit)"
fi

say "Build the entire workspace"
cargo build --workspace --all-features

say "Test the entire workspace"
cargo test --workspace --all-features

say "Dry-run the workspace publish"
dirty=$(git status --porcelain)
if [ -n "$dirty" ]; then
  printf '%s\n' "$dirty" >&2
  die "the gate left the working tree changed; a release is cut from the committed tree only"
fi
# `--exclude` names the members already published (cargo only warns about an uploaded
# version on a dry run, so with nothing missing the whole workspace is dry-run, as the
# test workflow did). An empty list must not expand under `set -u` in bash 3.2, so the
# flags are built as words.
exclude=""
if [ "$release" = true ]; then
  for name in $published; do exclude="$exclude --exclude $name"; done
fi
# shellcheck disable=SC2086
cargo publish --workspace --dry-run $exclude

if [ "$release" != true ]; then
  say "Gate passed; every crate is already on crates.io at $version, nothing to publish"
  exit 0
fi
if [ "$dry_run" = true ]; then
  say "Gate passed (dry run); would publish at $version:$missing, then tag $tag"
  exit 0
fi

say "Publish the crates still missing, in dependency order"
require_token
require_clean_main "$dir"
require_tag_free "$dir" "$tag"
# shellcheck disable=SC2086
cargo publish --workspace $exclude
tag_and_push "$dir" "$tag"

say "Create the GitHub Release"
notes="$work/release_notes.md"
extract() {
  awk -v hdr="## [$1]" '
    index($0, hdr) == 1 { found=1; next }
    found && /^## \[/  { exit }
    found              { print }
  ' CHANGELOG.md
}
: > "$notes"
if [ -f CHANGELOG.md ]; then
  extract "$version" > "$notes"
  [ -s "$notes" ] || extract "Unreleased" > "$notes"
fi
[ -s "$notes" ] || echo "Release $tag" > "$notes"
prerelease=""
case "$version" in *-*) prerelease=--prerelease ;; esac
if command -v gh >/dev/null 2>&1; then
  # shellcheck disable=SC2086
  gh release create "$tag" --title "$tag" --notes-file "$notes" $prerelease
else
  note "gh is not installed: create the GitHub Release for $tag by hand"
fi

say "Released $version"
for name in $missing; do note "https://crates.io/crates/$name/$version"; done
