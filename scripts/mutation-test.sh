#!/usr/bin/env bash
#
# Run cargo-mutants over the reconciler and CRD-parsing modules (#640).
#
# The scope lives in .cargo/mutants.toml (examine_globs), so this script and the
# mutation workflow select the same files. The absolute build timeout is a
# command-line flag, not a config key, so this script passes it explicitly.
#
# Usage:
#   scripts/mutation-test.sh [options] [cargo-mutants options...]
#
# Options:
#   -h, --help       Show this help and exit.
#   -o, --output DIR Write results to DIR/mutants.out (default: ./mutants.out).
#
# Any other option is passed through to cargo-mutants. For example:
#   scripts/mutation-test.sh --baseline skip     Skip the unmutated baseline.
#   scripts/mutation-test.sh -j 4                Limit parallel jobs.
#
# Exit code is the cargo-mutants exit code:
#   0 all mutants caught, 2 survivors, 3 timeout, 4 baseline failed, 70 error.
# ---
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

# Pinned to the version the baseline was triaged against, matching the workflow.
CARGO_MUTANTS_VERSION="${CARGO_MUTANTS_VERSION:-27.1.0}"

usage() {
  sed -n '3,/^# ---/p' "$0" | sed 's/^# \{0,1\}//'
}

output_dir=""
passthrough=()

while [[ $# -gt 0 ]]; do
  case "$1" in
  -h | --help)
    usage
    exit 0
    ;;
  -o | --output)
    if [[ $# -lt 2 ]]; then
      echo "error: $1 needs a directory argument" >&2
      exit 70
    fi
    output_dir="$2"
    if [[ -z "$output_dir" ]]; then
      echo "error: $1 needs a directory argument" >&2
      exit 70
    fi
    # Resolve to an absolute path, because the script cd's to the repo root
    # before running cargo-mutants.
    output_dir="$(cd "$output_dir" 2>/dev/null && pwd)" || output_dir="$PWD/$output_dir"
    shift 2
    ;;
  --output=*)
    output_dir="${1#--output=}"
    if [[ -z "$output_dir" ]]; then
      echo "error: --output needs a directory argument" >&2
      exit 70
    fi
    # Resolve to an absolute path, because the script cd's to the repo root
    # before running cargo-mutants.
    output_dir="$(cd "$output_dir" 2>/dev/null && pwd)" || output_dir="$PWD/$output_dir"
    shift
    ;;
  *)
    passthrough+=("$1")
    shift
    ;;
  esac
done

cd "$ROOT_DIR"

if ! command -v cargo-mutants >/dev/null 2>&1; then
  echo "error: cargo-mutants is not on PATH" >&2
  echo "install it with: cargo install --locked cargo-mutants --version ${CARGO_MUTANTS_VERSION}" >&2
  exit 70
fi

# --build-timeout is a command-line flag, not a config key. 600s covers the cold
# build of the workspace on a runner with no cache.
args=(--build-timeout 600)
if [[ -n "$output_dir" ]]; then
  args+=(--output "$output_dir")
fi
args+=("${passthrough[@]+"${passthrough[@]}"}")

exec cargo mutants "${args[@]}"
