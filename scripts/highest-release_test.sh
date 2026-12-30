#!/usr/bin/env bash
# Tests for highest-release.sh, in a scratch repository.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/highest-release.sh"
work="$(mktemp -d)"
trap 'rm -r -f -- "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

git init -q --bare -b main "$work/origin.git"
git clone -q "$work/origin.git" "$work/repo" 2>/dev/null
cd "$work/repo"
git commit -q --allow-empty -m "chore: start"
git push -q origin main

[[ "$(bash "$script" tag | wc -c)" -eq 0 ]] || fail "no tag prints something"
[[ "$(bash "$script" branch | wc -c)" -eq 0 ]] || fail "no branch prints something"

git tag v2.0.0-rc1
git tag release-x
[[ -z "$(bash "$script" tag)" ]] || fail "a pre-release or another tag counts"

# Random tag sets, compared with a maximum that this loop computes.
for round in 1 2 3 4 5 6 7 8; do
  tags=$(git tag -l)
  for old in $tags; do git tag -d "$old" >/dev/null; done
  best=0 best_tag="" below=0 below_tag=""
  for _ in 1 2 3 4 5 6; do
    major=$((RANDOM % 3 + 1)) minor=$((RANDOM % 12)) patch=$((RANDOM % 12))
    tag="v$major.$minor.$patch"
    git tag -f "$tag" >/dev/null
    rank=$((major * 10000 + minor * 100 + patch))
    if ((rank > best)); then best=$rank best_tag=$tag; fi
    if ((major < 3 && rank > below)); then below=$rank below_tag=$tag; fi
  done
  [[ "$(bash "$script" tag)" == "$best_tag" ]] ||
    fail "round $round: highest of $(git tag -l | tr '\n' ' ') is $best_tag"
  [[ "$(bash "$script" tag-below 3)" == "$below_tag" ]] ||
    fail "round $round: below 3 of $(git tag -l | tr '\n' ' ') is $below_tag"
done

git push -q origin main:refs/heads/release/2.x main:refs/heads/release/10.x \
  main:refs/heads/release/9.x
[[ "$(bash "$script" branch)" == release/10.x ]] || fail "branches do not sort by number"

git remote set-url origin "$work/none"
if bash "$script" branch >/dev/null 2>&1; then
  fail "a remote that git cannot read passes"
fi
echo "all highest-release tests passed"
