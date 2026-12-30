#!/usr/bin/env bash
# Tests for missed-commits.sh, in a scratch repository with fixed commit dates.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/missed-commits.sh"
work="$(mktemp -d)"
trap 'rm -r -f -- "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

failures=0
git init -q -b main "$work/repo"
cd "$work/repo"

# commit_at <unix time> <message>
commit_at() {
  GIT_COMMITTER_DATE="@$1 +0000" GIT_AUTHOR_DATE="@$1 +0000" \
    git commit -q --allow-empty -m "$2"
}

printf '{".": "1.0.0"}\n' >.release-please-manifest.json
git add -A
commit_at 1000 "chore: start"
git branch side
commit_at 2000 "chore(main): release 1.0.0"
git tag v1.0.0

# expect <name> <wanted exit>
expect() {
  local got=0
  bash "$script" HEAD >"$work/out" 2>&1 || got=$?
  if [[ "$got" != "$2" ]]; then
    echo "FAIL: $1: exit $got, want $2: $(<"$work/out")" >&2
    failures=$((failures + 1))
  fi
}

expect "no commit since the release passes" 0
commit_at 3000 "fix: a later commit"
expect "a commit after the release passes" 0

git switch -q side
commit_at 1500 "docs: an early commit"
git switch -q main
GIT_COMMITTER_DATE="@4000 +0000" git merge -q --no-ff side -m "Merge branch 'side'"
expect "an early commit that merged after the release fails" 1
if ! grep -q 'docs: an early commit' "$work/out" || grep -q 'a later commit\|Merge branch' "$work/out"; then
  echo "FAIL: the output must name the early commit only: $(<"$work/out")" >&2
  failures=$((failures + 1))
fi

git reset -q --hard v1.0.0
commit_at 2000 "fix: in the same second"
expect "a commit of the same second as the release fails" 1

git reset -q --hard v1.0.0
commit_at 3000 "fix: one"
commit_at 3001 "fix: two"
COMMIT_SEARCH_DEPTH=3 expect "a range inside the search depth passes" 0
COMMIT_SEARCH_DEPTH=2 expect "a range that fills the search depth fails" 3
grep -q 'release-please reads only' "$work/out" || {
  echo "FAIL: the output does not name the search depth: $(<"$work/out")" >&2
  failures=$((failures + 1))
}

git tag -d v1.0.0 >/dev/null
expect "a missing release tag is an error" 2

if ((failures > 0)); then
  echo "$failures test(s) failed" >&2
  exit 1
fi
echo "all missed-commits tests passed"
