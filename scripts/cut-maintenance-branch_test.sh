#!/usr/bin/env bash
# Tests for cut-maintenance-branch.sh and highest-release.sh, with a scratch origin.
set -euo pipefail

scripts="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -r -f -- "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
unset GH_TOKEN

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

git init -q --bare -b main "$work/origin.git"
git clone -q "$work/origin.git" "$work/repo" 2>/dev/null
cd "$work/repo"
echo old >code.txt
git add -A
git commit -q -m "chore: start"
git tag v2.9.0
git tag v2.10.1

# Each file that the script copies, as main holds it at the new major.
files="$(bash "$scripts/cut-maintenance-branch.sh" --list-files)"
for file in $files; do
  mkdir -p "$(dirname "$file")"
  echo "new $file" >"$file"
done
echo new >code.txt
printf '{".": "3.0.0"}\n' >.release-please-manifest.json
git add -A
git commit -q -m "chore(main): release 3.0.0"
git tag v3.0.0
git push -q origin main --tags

highest() { bash "$scripts/highest-release.sh" "$@"; }
[[ "$(highest tag)" == v3.0.0 ]] || fail "the highest tag is $(highest tag)"
[[ "$(highest tag-below 3)" == v2.10.1 ]] || fail "below 3 is $(highest tag-below 3)"
[[ -z "$(highest tag-below 2)" ]] || fail "nothing is below major 2"
[[ -z "$(highest branch)" ]] || fail "no release branch exists yet"

heads() { git ls-remote --heads origin 'release/*'; }
bash "$scripts/cut-maintenance-branch.sh" 2.11.0 v2.10.1 >/dev/null
[[ -z "$(heads)" ]] || fail "a minor release cut a branch"
bash "$scripts/cut-maintenance-branch.sh" 3.0.0 "" >/dev/null
[[ -z "$(heads)" ]] || fail "a release with no earlier tag cut a branch"

bash "$scripts/cut-maintenance-branch.sh" 3.0.0 v2.10.1 >/dev/null
git fetch -q origin
[[ "$(git show origin/release/2.x:code.txt)" == old ]] || fail "the branch does not start at v2.10.1"
[[ "$(git show origin/release/2.x:.release-please-manifest.json)" == '{".": "2.10.1"}' ]] ||
  fail "the manifest does not hold the old version"
for file in $files; do
  [[ "$(git show "origin/release/2.x:$file")" == "new $file" ]] || fail "$file was not copied"
done
[[ "$(git rev-parse --abbrev-ref HEAD)" == main ]] || fail "the script did not return to main"
[[ "$(highest branch)" == release/2.x ]] || fail "the highest branch is $(highest branch)"

before="$(heads)"
bash "$scripts/cut-maintenance-branch.sh" 3.0.0 v2.10.1 >/dev/null
[[ "$(heads)" == "$before" ]] || fail "a second run changed the branch"

git push -q origin main:refs/heads/release/10.x
git push -q origin "v2.10.1^{commit}:refs/heads/release/7.x"
out="$(bash "$scripts/cut-maintenance-branch.sh" 8.0.0 v7.0.0)"
[[ "$out" == *"::warning::release/7.x exists with no release manifest"* ]] ||
  fail "a branch with no manifest gives no warning: $out"
[[ "$(highest branch)" == release/10.x ]] || fail "branches do not sort by number"
echo "all cut-maintenance-branch tests passed"
