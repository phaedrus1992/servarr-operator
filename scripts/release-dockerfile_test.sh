#!/usr/bin/env bash
# Tests for scripts/release-dockerfile.sh.
set -euo pipefail

cd "$(dirname "$0")/.."
work="$(mktemp -d)"
trap 'rm -r "$work"' EXIT

fail() {
  echo "release-dockerfile_test: $1" >&2
  exit 1
}

out="$(bash scripts/release-dockerfile.sh)"
for line in FROM USER ENTRYPOINT; do
  expected="$(grep -E "^$line " Dockerfile | tail -n 1)"
  grep -qxF "$expected" <<<"$out" || fail "the release image lacks the $line line of Dockerfile"
done
grep -qxE 'USER [0-9]+:[0-9]+' <<<"$out" || fail "the user must be a number"

grep -v '^USER ' Dockerfile >"$work/no-user"
if bash scripts/release-dockerfile.sh "$work/no-user" >/dev/null 2>&1; then
  fail "a Dockerfile with no USER line must be refused"
fi

echo "release-dockerfile_test: all tests passed"
