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

# No blank lines: a removed or changed step must not touch its neighbours.
cat >"$tmp/ci.yaml" <<'YAML'
name: CI

on:
  push:

permissions:
  contents: read

jobs:
  build_Docs:
    runs-on: ubuntu-latest
    steps:
      - uses: Swatinem/rust-cache@abc
      - name: Install uv
        uses: astral-sh/setup-uv@abc
      - name: Keep me
        uses: example/other@abc
        with:
          key: value
  scan:
    runs-on: ubuntu-latest
    steps:
      - uses: aquasecurity/trivy-action@abc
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
[[ $out == *"contents: read"* ]] || fail "permissions are not copied"
[[ $out != *"rust-cache"* ]] || fail "rust cache step is left"
[[ $out == *"&& 'build_Docs' || 'build_Docs (not a fork)'"* ]] || fail "a job lost its guard"
[[ $out == *"&& 'scan' || 'scan (not a fork)'"* ]] || fail "the second job lost its guard"
[[ $out == *$'setup-uv@abc\n        with:\n          enable-cache: false\n      - name: Keep me'* ]] ||
  fail "enable-cache is not on the setup-uv step"
[[ $out == *$'with:\n          key: value'* ]] || fail "a neighbour step changed"
[[ $out == *$'with:\n          cache: \'false\'\n          scan-type: image'* ]] || fail "trivy still caches"
gen --check || fail "--check rejects a fresh file"

# Expects exit status $1 and the text $2 on stderr.
rejects() {
  local want=$1 text=$2 rc=0
  shift 2
  gen "$@" 2>"$tmp/err" || rc=$?
  [[ $rc -eq $want ]] || fail "expected exit $want, got $rc"
  grep -qF -- "$text" "$tmp/err" || fail "stderr lacks: $text"
}

echo "# edited by hand" >>"$tmp/fork.yaml"
rejects 1 "is out of date" --check

printf 'jobs:\n' >"$tmp/ci.yaml"
rejects 1 "no top-level 'jobs:' line"

printf 'name: CI\n\njobs:\n  odd: # comment\n    runs-on: x\n' >"$tmp/ci.yaml"
rejects 1 "cannot read the job header"

echo "gen-fork-ci: all tests passed"
