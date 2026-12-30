#!/usr/bin/env bash
# Tests for missed-commits.sh, in a scratch repository.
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
printf '{".": "1.0.0"}\n' >.release-please-manifest.json
git add -A
git commit -q -m "chore(main): release 1.0.0"
git tag v1.0.0
commit() {
  git commit -q --allow-empty -m "$1"
  git rev-parse HEAD
}

# expect <name> <wanted exit> <body> [argument]...
expect() {
  local name="$1" want="$2" got=0
  printf '%s\n' "$3" >"$work/body"
  shift 3
  bash "$script" HEAD "$work/body" "$@" >"$work/out" 2>&1 || got=$?
  if [[ "$got" != "$want" ]]; then
    echo "FAIL: $name: exit $got, want $want: $(<"$work/out")" >&2
    failures=$((failures + 1))
  fi
}

expect "no commit since the release passes" 0 ""
fix="$(commit "fix(api): keep the value (#12)")"
expect "a listed sha passes" 0 "* keep the value ([abc](https://example/commit/$fix))"
expect "a listed text passes" 0 "* **api:** keep the value ([#12](https://example/12))"
expect "a missing fix fails" 1 "* another change"
if ! grep -q 'keep the value' "$work/out"; then
  echo "FAIL: the output does not name the missed commit" >&2
  failures=$((failures + 1))
fi
listed="* keep the value"
expect "a text inside another entry does not count" 1 "* keep the value and more"
commit "docs: a page" >/dev/null
commit "Old subject with no type" >/dev/null
expect "a hidden type is not needed on main" 0 "$listed"
expect "each type is needed on a release branch" 1 "$listed" --all-types
commit "refactor!: drop a field" >/dev/null
expect "a breaking change of a hidden type is needed" 1 "$listed"

git reset -q --hard v1.0.0
commit "revert: undo the field" >/dev/null
expect "a missing revert fails" 1 ""
git reset -q --hard v1.0.0
git commit -q --allow-empty -m "docs: a page" -m "BREAKING CHANGE: the field is gone"
expect "a breaking footer on a hidden type is needed" 1 ""
git reset -q --hard v1.0.0
git commit -q --allow-empty -m "docs: a page" -m "fix: a further change"
expect "a further line of the body is needed" 1 ""
expect "a listed further line passes" 0 "* a further change"

git tag -d v1.0.0 >/dev/null
expect "a missing release tag is an error" 2 ""

if ((failures > 0)); then
  echo "$failures test(s) failed" >&2
  exit 1
fi
echo "all missed-commits tests passed"
