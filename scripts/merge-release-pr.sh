#!/usr/bin/env bash
# Merges the open release-please PR of a branch after its CI run passes.
#
# Usage: merge-release-pr.sh <branch> --expect-base <sha> [--moved-is-ok]
#
# <sha> is the branch head that the run started from. A branch that moved since
# then holds a commit that the PR does not list. With --moved-is-ok, the run for
# that commit merges the PR, so this run stops. Without it, this run fails.
#
# Needs a clone with the tags, and GH_TOKEN, or a gh login, with write access to
# contents and pull requests and read access to actions. It does not use
# "gh run watch" or "gh pr checks", which a fine-grained token cannot call.
# RUN_WAIT_TRIES and RUN_WAIT_SECONDS set how long it waits for the CI run to
# start. RUN_POLL_TRIES and RUN_POLL_SECONDS set how long it waits for the end.
#
# Exit 0: merged, no release PR is open, or the branch moved and that is allowed.
# Exit 1: CI failed or did not finish, the branch moved, the changelog misses a
# commit or cannot be checked, or the PR head moved. Exit 2: bad usage.
set -euo pipefail

usage() {
  echo "usage: merge-release-pr.sh <branch> --expect-base <sha> [--moved-is-ok]" >&2
  exit 2
}

fail() {
  echo "::error::$1" >&2
  exit 1
}

(($# == 3 || $# == 4)) && [[ -n "$1" && "$2" == --expect-base && -n "$3" ]] || usage
[[ "${4:---moved-is-ok}" == --moved-is-ok ]] || usage
branch="$1"
expected_base="$3"
moved_is_ok="${4:-}"
scripts="$(cd "$(dirname "$0")" && pwd)"

pr="$(bash "$scripts/find-release-pr.sh" "$branch")"
if [[ -z "$pr" ]]; then
  echo "::notice::no release PR is open for ${branch}, so there is nothing to release"
  exit 0
fi
read -r number sha head_branch <<<"$pr"

run=""
for ((try = 0; try < ${RUN_WAIT_TRIES:-60}; try++)); do
  # One failed call is not the end of the wait. gh prints its error on stderr.
  run="$(gh run list --commit "$sha" --workflow ci.yaml --limit 1 \
    --json databaseId --jq '.[0].databaseId // empty')" || run=""
  [[ -n "$run" ]] && break
  sleep "${RUN_WAIT_SECONDS:-10}"
done
[[ -n "$run" ]] || fail "found no CI run for release PR #${number} at ${sha}. Check that the release token can read actions and can start workflows."

# The run holds each required job, so its conclusion covers them all.
result=""
for ((try = 0; try < ${RUN_POLL_TRIES:-180}; try++)); do
  result="$(gh run view "$run" --json status,conclusion \
    --jq 'select(.status == "completed") | .conclusion')" || result=""
  [[ -n "$result" ]] && break
  sleep "${RUN_POLL_SECONDS:-30}"
done
[[ -n "$result" ]] || fail "CI run ${run} did not finish, or gh cannot read it, so #${number} is not merged"
[[ "$result" == success ]] || fail "CI run ${run} ended with \"${result}\", so #${number} is not merged"

# The changelog of the PR branch is complete. The PR body is cut when it is long.
work="$(mktemp -d)"
trap 'rm -r -f -- "$work"' EXIT
git fetch -q origin "$head_branch" || fail "cannot fetch ${head_branch}"
git show "${sha}:CHANGELOG.md" >"$work/changelog" || fail "cannot read the changelog of #${number}"
manifest="$(git show "${sha}:.release-please-manifest.json")" || fail "cannot read the manifest of #${number}"
version="$(jq -er '.["."]' <<<"$manifest")" || fail "the manifest of #${number} has no version"
bash "$scripts/changelog-extract.sh" "$version" "$work/changelog" >"$work/section" ||
  fail "the changelog of #${number} has no section for ${version}"
types=()
[[ "$branch" == release/* ]] && types=(--all-types)
missed=0
bash "$scripts/missed-commits.sh" "$expected_base" "$work/section" "${types[@]+"${types[@]}"}" || missed=$?
if ((missed == 1)); then
  fail "the changelog of #${number} misses the commits above. Add a commit to ${branch} with one \"<type>: <text>\" line for each of them at the end of its message. See RELEASING.md."
fi
((missed == 0)) || fail "cannot check the changelog of #${number} (missed-commits.sh exit ${missed})"

# The last check before the merge, so that the gap for a new commit is small.
base_now="$(gh api "repos/{owner}/{repo}/git/ref/heads/${branch}" --jq .object.sha)"
if [[ "$base_now" != "$expected_base" ]]; then
  if [[ -n "$moved_is_ok" ]]; then
    echo "::notice::${branch} got a commit during the run, so the next run merges #${number}"
    exit 0
  fi
  fail "${branch} got a commit during the run, so #${number} does not list it. Run the workflow again."
fi

gh pr merge "$number" --merge --match-head-commit "$sha" ||
  fail "cannot merge release PR #${number} at ${sha}. If the head moved, run the workflow again."
echo "merged release PR #${number} at ${sha}"
