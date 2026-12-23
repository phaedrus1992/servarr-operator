#!/usr/bin/env bash
# Tests for gen-fork-ci.py.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

cat >"$tmp/ci.yaml" <<'YAML'
name: CI

on:
  push:

jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - name: Checkout
        uses: actions/checkout@abc

      - name: Rust cache
        uses: Swatinem/rust-cache@abc

      - name: Install uv
        uses: astral-sh/setup-uv@abc

      - name: Scan
        uses: aquasecurity/trivy-action@abc
        with:
          scan-type: image
YAML

gen() {
  python3 "$here/gen-fork-ci.py" --source "$tmp/ci.yaml" --output "$tmp/fork.yaml" "$@"
}

gen
out=$(cat "$tmp/fork.yaml")

[[ $out == *"pull_request:"* ]] || fail "no pull_request trigger"
[[ $out != *"  push:"* ]] || fail "push trigger is left"
[[ $out != *"rust-cache"* ]] || fail "rust cache step is left"
[[ $out == *"enable-cache: false"* ]] || fail "setup-uv still caches"
[[ $out == *"cache: 'false'"* ]] || fail "trivy still caches"
[[ $out == *"&& 'test' || 'test (not a fork)'"* ]] || fail "job has no fork-only name"
gen --check || fail "--check rejects a fresh file"

echo "# edited by hand" >>"$tmp/fork.yaml"
if gen --check 2>/dev/null; then
  fail "--check accepts a stale file"
fi

printf 'name: CI\n' >"$tmp/ci.yaml"
if gen 2>/dev/null; then
  fail "a source with no jobs is accepted"
fi

echo "gen-fork-ci: all tests passed"
