#!/usr/bin/env bash
# Point git at the versioned hooks in .githooks/ (the pre-push Rust gate). Run once per clone; every
# worktree of the clone shares the setting and runs its own checked-out copy of the hook.
set -euo pipefail
cd "$(dirname "$0")/.."
git config core.hooksPath .githooks
echo "install-hooks: core.hooksPath = $(git config core.hooksPath); pre-push runs scripts/rust-gate.py --changed --guard"
