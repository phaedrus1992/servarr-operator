#!/usr/bin/env bash
# Tests for resolve-release-files.sh, with real merges in a scratch repository.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/resolve-release-files.sh"
work="$(mktemp -d)"
trap 'rm -r -f -- "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

# write_release <version> <serde version> <crd chart version>
write_release() {
  mkdir -p charts/servarr-operator charts/servarr-crds
  cat >Cargo.toml <<EOF
[workspace.package]
version = "$1"
edition = "2024"

[workspace.dependencies]
a = "1"
b = "1"
c = "1"
serde = { version = "=$2" }
EOF
  cat >Cargo.lock <<EOF
[[package]]
name = "serde"
version = "$2"
source = "registry+https://example.invalid"

[[package]]
name = "servarr-api"
version = "$1"
EOF
  printf 'name: servarr-operator\nversion: %s # x-release-please-version\nappVersion: "%s"\n' \
    "$1" "$1" >charts/servarr-operator/Chart.yaml
  printf 'name: servarr-crds\nversion: %s\nappVersion: "%s"\n' "$3" "$1" \
    >charts/servarr-crds/Chart.yaml
  printf '{".": "%s"}\n' "$1" >.release-please-manifest.json
  printf '# Changelog\n\n## [%s]\n' "$1" >CHANGELOG.md
}

new_repo() {
  rm -rf "$work/repo"
  git init -q -b main "$work/repo"
  cd "$work/repo"
  write_release 1.0.0 1.0.0 1.0.0
  seq 1 9 >code.txt
  git add -A
  git commit -q -m "chore: start"
  git branch release/1.x
}

commit_all() {
  git add -A
  git commit -q -m "$1"
}

# Commits the merge of release/1.x with the tree of the script.
merge_release() {
  local tree commit
  tree="$(bash "$script" main release/1.x)" || return
  commit="$(git commit-tree "$tree" -p main -p release/1.x -m "Merge branch 'release/1.x'")"
  git reset -q --keep "$commit"
}

# A patch release on the old line, with a dependency bump.
new_repo
write_release 2.0.0 1.0.0 1.1.0
commit_all "chore(main): release 2.0.0"
git switch -q release/1.x
write_release 1.0.1 1.0.9 1.0.1
commit_all "fix: bump serde"
git switch -q main
merge_release || fail "a version-only conflict stays"
grep -q '^version = "2.0.0"$' Cargo.toml || fail "Cargo.toml lost the target version"
grep -q '=1.0.9' Cargo.toml || fail "the dependency bump is lost in Cargo.toml"
grep -q '"1.0.9"' < <(grep -A1 '"serde"' Cargo.lock) || fail "the dependency bump is lost in Cargo.lock"
grep -q '"2.0.0"' < <(grep -A1 '"servarr-api"' Cargo.lock) || fail "Cargo.lock lost the local version"
grep -q '^version: 2.0.0 ' charts/servarr-operator/Chart.yaml || fail "the chart version moved"
grep -q '^version: 1.1.0$' charts/servarr-crds/Chart.yaml || fail "the CRD chart version moved"
grep -q '"\.": "2\.0\.0"' .release-please-manifest.json || fail "the manifest moved"
grep -q '\[2.0.0\]' CHANGELOG.md || fail "the changelog moved"

# The target did not change since the merge base, so git merges cleanly.
new_repo
git commit -q --allow-empty -m "docs: nothing"
git switch -q release/1.x
write_release 1.0.1 1.0.0 1.0.1
commit_all "chore(main): release 1.0.1"
git switch -q main
merge_release || fail "a clean merge fails"
grep -q '^version = "1.0.0"$' Cargo.toml || fail "a clean merge moved the version"
grep -q '"\.": "1\.0\.0"' .release-please-manifest.json || fail "a clean merge moved the manifest"

# A real conflict stays.
new_repo
echo main >code.txt
write_release 2.0.0 1.0.0 1.0.0
commit_all "feat: main side"
git switch -q release/1.x
echo release >code.txt
write_release 1.0.1 1.0.0 1.0.0
commit_all "fix: release side"
git switch -q main
status=0
out="$(bash "$script" main release/1.x 2>&1)" || status=$?
[[ "$status" == 1 ]] || fail "a code conflict gives exit $status, want 1: $out"
[[ "$out" == *code.txt* ]] || fail "the output does not name code.txt: $out"
[[ "$out" != *Cargo.toml* ]] || fail "Cargo.toml stays in conflict: $out"

status=0
bash "$script" main no-such-branch >/dev/null 2>&1 || status=$?
[[ "$status" == 3 ]] || fail "a commit that git cannot read gives exit $status, want 3"

# The merge computes the same tree with no checkout of either side.
new_repo
write_release 2.0.0 1.0.0 1.1.0
commit_all "chore(main): release 2.0.0"
git switch -q release/1.x
write_release 1.0.1 1.0.9 1.0.1
commit_all "fix: bump serde"
git switch -q main
first="$(bash "$script" main release/1.x)"
git switch -q --detach release/1.x
[[ "$(bash "$script" main release/1.x)" == "$first" ]] || fail "the tree depends on the checkout"

# A conflict in a version file stays when it is not a version line.
new_repo
write_release 2.0.0 3.0.0 1.1.0
commit_all "feat: main side"
git switch -q release/1.x
write_release 1.0.1 1.0.9 1.0.1
commit_all "fix: release side"
git switch -q main
status=0
out="$(bash "$script" main release/1.x 2>&1)" || status=$?
[[ "$status" == 1 && "$out" == *Cargo.toml* && "$out" == *Cargo.lock* ]] ||
  fail "a dependency conflict gives exit $status: $out"

# A file that only the source adds keeps its content.
new_repo
git switch -q release/1.x
write_release 1.0.1 1.0.0 1.0.0
mkdir -p charts/extra
printf 'name: extra\nversion: 9.9.9\n' >charts/extra/Chart.yaml
commit_all "feat: a new chart"
git switch -q main
merge_release || fail "an added chart fails"
grep -q '^version: 9.9.9$' charts/extra/Chart.yaml || fail "the added chart changed"

# Each other line of the source survives, for random dependency edits.
for round in 1 2 3 4 5; do
  new_repo
  write_release 2.0.0 1.0.0 1.1.0
  commit_all "chore(main): release 2.0.0"
  git switch -q release/1.x
  write_release 1.0.1 1.0.0 1.0.1
  dependency="dep$RANDOM = \"$RANDOM\""
  printf '%s\n' "$dependency" >>Cargo.toml
  commit_all "fix: add a dependency"
  git switch -q main
  merge_release || fail "round $round: the merge fails with $dependency"
  grep -qx "$dependency" Cargo.toml || fail "round $round: $dependency is lost"
  [[ "$(git diff HEAD^1 -- Cargo.toml | grep -c '^[+-][^+-]')" == 1 ]] ||
    fail "round $round: another line of Cargo.toml changed"
done

echo "all resolve-release-files tests passed"
