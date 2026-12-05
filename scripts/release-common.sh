# Shared helpers for scripts/release-crate.sh and scripts/release-framework.sh.
# Sourced, never run. Written for the stock macOS bash 3.2: no associative arrays,
# no `${var,,}`, no `mapfile`, and no expansion of a possibly empty array under `set -u`.

say()  { printf '\n==> %s\n' "$*"; }
note() { printf '    %s\n' "$*"; }
die()  { printf 'release: %s\n' "$*" >&2; exit 1; }

need_tools() {
  for tool in "$@"; do
    command -v "$tool" >/dev/null 2>&1 || die "'$tool' is not on PATH"
  done
}

# Refuse anything but the committed tip of origin/main: no uncommitted or untracked
# file, and HEAD on `main` (or detached) at exactly the commit origin/main names after
# a fresh fetch. A release is cut from what everyone else can see, nothing else.
require_clean_main() {
  local dir=$1 branch head remote dirty
  git -C "$dir" rev-parse --git-dir >/dev/null 2>&1 || die "$dir is not a git repository"
  dirty=$(git -C "$dir" status --porcelain)
  if [ -n "$dirty" ]; then
    printf '%s\n' "$dirty" >&2
    die "$dir has uncommitted or untracked changes; a release is cut from the committed tree only"
  fi
  branch=$(git -C "$dir" symbolic-ref -q --short HEAD || true)
  if [ -n "$branch" ] && [ "$branch" != main ]; then
    die "$dir is on branch '$branch'; release from main"
  fi
  git -C "$dir" fetch --quiet origin main || die "could not fetch origin main in $dir"
  git -C "$dir" fetch --quiet --tags origin 2>/dev/null \
    || note "warning: some local tags differ from origin's; the tag checks read origin's tags"
  head=$(git -C "$dir" rev-parse HEAD)
  remote=$(git -C "$dir" rev-parse origin/main)
  [ "$head" = "$remote" ] || die "$dir HEAD ${head:0:12} is not origin/main ${remote:0:12}; pull or push first"
  note "tree clean, HEAD ${head:0:12} = origin/main (${branch:-detached})"
}

# Print origin's release tags (v*), one per line, highest version first. Read from the
# remote, not the local clone, whose tags can be stale or differ.
remote_release_tags() {
  git -C "$1" ls-remote --tags --refs origin 'v[0-9]*' \
    | sed 's#.*refs/tags/##' | sort -rV
}

# Print how many versions equal to $2 the crates.io sparse index lists for crate $1
# (0 when the crate or the version is not there). Fails on any other index answer.
published_count() {
  local name=$1 version=$2 lower path status tmp
  lower=$(printf '%s' "$name" | tr 'A-Z' 'a-z')
  case ${#lower} in
    1) path="1/$lower" ;; 2) path="2/$lower" ;; 3) path="3/${lower:0:1}/$lower" ;;
    *) path="${lower:0:2}/${lower:2:2}/$lower" ;;
  esac
  tmp=$(mktemp)
  status=$(curl -sS -o "$tmp" -w '%{http_code}' -A "backbone-local-release" "https://index.crates.io/$path") \
    || { rm -f "$tmp"; die "could not reach the crates.io index for $name"; }
  case "$status" in
    200) python3 -c '
import json, sys
v = sys.argv[2]
print(sum(1 for line in open(sys.argv[1]) if line.strip() and json.loads(line).get("vers") == v))
' "$tmp" "$version" ;;
    404) echo 0 ;;
    *) rm -f "$tmp"; die "crates.io index answered HTTP $status for $name" ;;
  esac
  rm -f "$tmp"
}

# A publish needs a token: CARGO_REGISTRY_TOKEN or the one `cargo login` stored.
# Only its presence is checked; it is never read into this shell or printed.
require_token() {
  local home=${CARGO_HOME:-$HOME/.cargo}
  if [ -n "${CARGO_REGISTRY_TOKEN:-}" ]; then return 0; fi
  if grep -qs '^token' "$home/credentials.toml" "$home/credentials" 2>/dev/null; then return 0; fi
  if grep -qs -A2 'registries.crates-io' "$home/credentials.toml" 2>/dev/null; then return 0; fi
  die "no crates.io token: run 'cargo login' or set CARGO_REGISTRY_TOKEN"
}

# Refuse when the release tag already exists here or on origin, before anything is
# published: a tag that cannot be created after a publish leaves a release untagged.
require_tag_free() {
  local dir=$1 tag=$2
  git -C "$dir" rev-parse -q --verify "refs/tags/$tag" >/dev/null \
    && die "a local tag $tag already exists in $dir; delete it (git tag -d $tag) if origin does not have it"
  [ -z "$(git -C "$dir" ls-remote --tags --refs origin "refs/tags/$tag")" ] \
    || die "origin already has the tag $tag"
}

# Create the annotated release tag on HEAD and push it, the way the workflows did.
tag_and_push() {
  local dir=$1 tag=$2
  # Checked before the publish too (see require_tag_free); a tag that appeared since
  # must not be overwritten.
  git -C "$dir" tag -a "$tag" -m "$tag" HEAD
  git -C "$dir" push --quiet origin "$tag"
  note "tagged and pushed $tag"
}
