#!/usr/bin/env bash
# Tests for check-commit-messages.sh, in a scratch repository.
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/check-commit-messages.sh"
work="$(mktemp -d)"
trap 'rm -r -f -- "$work"' EXIT
cd "$work"

git init -q -b main repo
cd repo
git config user.name test
git config user.email test@example.invalid
git config commit.gpgsign false
git config core.hooksPath /dev/null

commit() { git commit -q --allow-empty -m "$1"; }
failures=0

# Runs the script and compares its exit status.
expect() {
  local want="$1" name="$2" got=0
  shift 2
  bash "$script" "$@" >/dev/null 2>&1 || got=$?
  if [[ "$got" != "$want" ]]; then
    echo "FAIL: $name: exit $got, want $want" >&2
    failures=$((failures + 1))
  fi
}

message() { printf '%b' "$1" >"$work/msg"; }

message 'feat(api): add a field\n'
expect 0 "a good subject passes" --file "$work/msg"
message 'Update stuff\n'
expect 1 "a subject with no type fails" --file "$work/msg"
message "Merge branch 'release/1.x'\n"
expect 0 "a merge subject passes" --file "$work/msg"
message 'Revert "feat: add a field"\n'
expect 0 "a revert subject passes" --file "$work/msg"
message 'feat!: drop a field\n'
expect 0 "a breaking subject passes without the flag" --file "$work/msg"
expect 1 "a breaking subject fails with the flag" --file "$work/msg" --forbid-breaking
message 'fix: a thing\n\nBREAKING CHANGE: the field is gone\n'
expect 1 "a breaking footer fails with the flag" --file "$work/msg" --forbid-breaking
message '# comment\nfix: a thing\n# ------------------------ >8 ------------------------\nBREAKING CHANGE: in the diff\n'
expect 0 "comments and the text below the scissors line are skipped" \
  --file "$work/msg" --forbid-breaking
message 'chore(release/1.x): release 1.4.2\n'
expect 0 "the release commit of a release branch passes" --file "$work/msg" --forbid-breaking
message 'fix: a thing\n\nBREAKING-CHANGE: the field is gone\n'
expect 1 "a hyphenated breaking footer fails with the flag" --file "$work/msg" --forbid-breaking
message 'fix: a thing\n\nfeat!: drop a field\n'
expect 1 "a breaking line in the body fails with the flag" --file "$work/msg" --forbid-breaking
message 'fix: a typo\n\nrelease-as: 99.0.0\n'
expect 1 "a Release-As footer fails" --file "$work/msg"

# Each listed type passes with and without a scope and a "!", and no other word does.
for type in feat fix perf build image refactor test docs ci chore style revert; do
  for suffix in '' '!' '(api)' '(release/2.x)!' '(a.b_c-d)'; do
    message "${type}${suffix}: text $RANDOM\n"
    expect 0 "\"${type}${suffix}:\" passes" --file "$work/msg"
    message "${type}x${suffix}: text\n"
    expect 1 "\"${type}x${suffix}:\" fails" --file "$work/msg"
  done
  for subject in "${type}:no space" "${type}: " "${type}(API): text" "${type} text"; do
    message "${subject}\n"
    expect 1 "\"${subject}\" fails" --file "$work/msg"
  done
done

expect 2 "a missing message file is a usage error" --file "$work/none"
expect 2 "no mode is a usage error"

commit "Old subject without a type"
git update-ref refs/remotes/origin/main HEAD
expect 0 "an empty range passes" --range origin/main..HEAD
expect 2 "a range that git cannot read is an error" --range nothing..HEAD

git switch -q -c topic
commit "fix: a good one"
expect 0 "a good range passes" --range origin/main..HEAD
expect 0 "a topic branch skips the commits of main" --branch topic
commit "Bad subject"
expect 1 "a bad commit in a range fails" --range origin/main..HEAD
expect 1 "a bad commit on a topic branch fails" --branch topic

git switch -q main
git switch -q -c release/1.x
commit "fix: on the release branch"
git update-ref refs/remotes/origin/release/1.x HEAD
git switch -q main
git merge -q --no-ff release/1.x -m "Merge branch 'release/1.x'"
git update-ref refs/remotes/origin/main HEAD

git switch -q -c from-release release/1.x
commit "feat!: break it"
expect 1 "a breaking commit on a branch from a release branch fails" --branch from-release
git switch -q -c from-main main
commit "feat!: break it"
expect 0 "a breaking commit on a branch from main passes" --branch from-main

git switch -q release/1.x
before="$(git rev-parse HEAD)"
commit "feat!: break it"
expect 1 "a breaking push to a release branch fails" --branch release/1.x --before "$before"
git switch -q main
before="$(git rev-parse HEAD)"
commit "Bad push to main"
expect 1 "a bad push to main fails" --branch main --before "$before"
zeros=0000000000000000000000000000000000000000
expect 1 "a new branch with no earlier commit is checked" --branch main --before "$zeros"

if ((failures > 0)); then
  echo "$failures test(s) failed" >&2
  exit 1
fi
echo "all check-commit-messages tests passed"
