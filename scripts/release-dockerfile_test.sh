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
  expected="$(grep -E "^$line " Dockerfile | tail -n 1 || true)"
  [[ -n "$expected" ]] || fail "Dockerfile has no $line line"
  grep -qxF "$expected" <<<"$out" || fail "the release image lacks the $line line of Dockerfile"
done
grep -qxE 'USER [0-9]+:[0-9]+' <<<"$out" || fail "the user must be a number"

grep -v '^USER ' Dockerfile >"$work/no-user"
if bash scripts/release-dockerfile.sh "$work/no-user" >/dev/null 2>"$work/err"; then
  fail "a Dockerfile with no USER line must be refused"
fi
grep -qF '^USER ' "$work/err" || fail "the refusal must name the missing USER line"

cat Dockerfile >"$work/two-users"
# The newline in front keeps the line separate when the Dockerfile ends without one.
printf '\nUSER 1:1\n' >>"$work/two-users"
if bash scripts/release-dockerfile.sh "$work/two-users" >/dev/null 2>"$work/err"; then
  fail "a Dockerfile with two USER lines must be refused"
fi
grep -qF 'exactly one line' "$work/err" || fail "the refusal must ask for one line"

echo "release-dockerfile_test: all tests passed"
