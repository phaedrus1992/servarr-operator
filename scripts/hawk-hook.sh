#!/usr/bin/env bash
# Usage: scripts/hawk-hook.sh
# The pre-push cargo-hawk check. It uses the same versions as the hawk job in ci.yaml (#1076).
set -euo pipefail

export RUSTUP_TOOLCHAIN=1.100.1
hawk_version=0.1.18

found="$(cargo hawk --version 2>&1 || true)"
if [[ "$found" != "cargo hawk $hawk_version" ]]; then
  printf 'Cannot run cargo-hawk: need version %s, got "%s".\n' "$hawk_version" "$found" >&2
  printf 'Install it with the commands in docs/contributing.md.\n' >&2
  exit 1
fi

# servarr_api and servarr_crds are excluded: sibling workspace crates use their pub surface.
cargo hawk check --manifest-path Cargo.toml \
  --exclude-crate servarr_api --exclude-crate servarr_crds \
  -D hawk::unnecessary_public -W hawk::unnecessary_restricted_visibility
