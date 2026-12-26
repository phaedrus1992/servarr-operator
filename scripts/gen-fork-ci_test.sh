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

# A comment above a key, no blank line between keys, and a job key after the cache step.
cat >"$tmp/ci.yaml" <<'YAML'
name: CI
concurrency:
  group: x
# Lints are errors.
env:
  RUSTFLAGS: -Dwarnings
jobs:
  test:
    steps:
      # uses: Swatinem/rust-cache@abc
      - name: Real step
        run: true
      - uses: astral-sh/setup-uv@abc
        with:
          enable-cache: true
      - uses: Swatinem/rust-cache@abc
    timeout-minutes: 5
YAML
gen
out=$(cat "$tmp/fork.yaml")
[[ $out == *$'# Lints are errors.\nenv:\n  RUSTFLAGS: -Dwarnings'* ]] || fail "env is not copied"
[[ $out == *"name: Real step"* ]] || fail "a commented cache line removed a step"
[[ $out == *"timeout-minutes: 5"* ]] || fail "a job key left with the cache step"
[[ $out != *"enable-cache: true"* ]] || fail "setup-uv still caches"
[[ $(grep -c 'enable-cache:' "$tmp/fork.yaml") -eq 1 ]] || fail "duplicate enable-cache key"

printf 'name: CI\n\njobs:\n  a:\n    if: false\n' >"$tmp/ci.yaml"
rejects 1 "the fork guard needs that key"

printf 'name: CI\nshell: x\njobs:\n  a:\n    runs-on: x\n' >"$tmp/ci.yaml"
rejects 1 "unknown top-level keys"

printf 'name: CI\n\njobs:\n  a:\n    steps:\n    - run: true\n' >"$tmp/ci.yaml"
rejects 1 "six-space"

printf 'name: CI\n\njobs:\n  a:\n    steps:\n      - uses: astral-sh/setup-uv@abc\n        with: {a: 1}\n' >"$tmp/ci.yaml"
rejects 1 "as a block"

printf 'name: CI\n\njobs:\n  a:\n    steps: # note\n        - run: true\n' >"$tmp/ci.yaml"
rejects 1 "six-space"

printf 'name: CI\n\njobs:\n  a:\n    steps:\n      - run: true\n        - run: false\n' >"$tmp/ci.yaml"
rejects 1 "six-space"

# A deeper comment before the first step is valid, and a quoted action is still a use.
printf 'name: CI\n\njobs:\n  a:\n    steps:\n          # note\n      - uses: "astral-sh/setup-uv@abc"\n' >"$tmp/ci.yaml"
gen
[[ $(cat "$tmp/fork.yaml") == *"enable-cache: false"* ]] || fail "a quoted action kept its cache"

# A line that only mentions an action is not a use of it.
printf 'name: CI\n\njobs:\n  a:\n    steps:\n      - run: |\n          echo "uses: astral-sh/setup-uv@abc"\n' >"$tmp/ci.yaml"
gen
[[ $(cat "$tmp/fork.yaml") != *"enable-cache"* ]] || fail "a mention counted as a use"

printf 'name: CI\n\njobs:\n  a:\n    steps:\n      - run: true\n      -\n        run: false\n' >"$tmp/ci.yaml"
rejects 1 "six-space"

# A spelling that the cache step cannot read is refused.
for step in '-   uses: astral-sh/setup-uv@abc' '- {uses: astral-sh/setup-uv@abc}' \
  '- "uses": aquasecurity/trivy-action@abc' '- {name: uv, uses: astral-sh/setup-uv@abc}'; do
  printf 'name: CI\n\njobs:\n  a:\n    steps:\n      - run: true\n      %s\n' "$step" >"$tmp/ci.yaml"
  rejects 1 "write"
done

# A folded `uses` value, plain or quoted, is refused.
for value in 'astral-sh/setup-uv@abc' '"astral-sh/setup-uv@abc"'; do
  printf 'name: CI\n\njobs:\n  a:\n    steps:\n      - uses: >-\n          %s\n' "$value" >"$tmp/ci.yaml"
  rejects 1 "write"
done

# A step whose first key is `with:` would get a second `with:` key.
printf 'name: CI\n\njobs:\n  a:\n    steps:\n      - with:\n          version: 1\n        uses: astral-sh/setup-uv@abc\n' >"$tmp/ci.yaml"
rejects 1 "first on the step"

printf 'name: CI\n\njobs:\n    a:\n        runs-on: x\n' >"$tmp/ci.yaml"
rejects 1 "found no job"

echo "gen-fork-ci: all tests passed"
