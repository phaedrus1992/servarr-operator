#!/usr/bin/env bash
# Merges the open release-please PR of a branch after its checks pass.
#
# Usage: merge-release-pr.sh <branch> --expect-base <sha> [--moved-is-ok]
#
# <sha> is the branch head that the run started from. A branch that moved since
# then holds a commit that the PR does not list. With --moved-is-ok, the run for
# that commit merges the PR, so this run stops. Without it, this run fails.
#
# Needs a clone with the tags, and GH_TOKEN, or a gh login, with write access to
# contents and pull requests. RUN_WAIT_TRIES and RUN_WAIT_SECONDS set how long it
# waits for the CI run to start.
#
# Exit 0: merged, no release PR is open, or the branch moved and that is allowed.
# Exit 1: a check failed, no CI run started, the branch moved, the changelog
# misses a commit, or the PR head moved. Exit 2: bad usage.
set -euo pipefail

usage() {
  echo "usage: merge-release-pr.sh <branch> --expect-base <sha> [--moved-is-ok]" >&2
  exit 2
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
read -r number sha _ <<<"$pr"

run=""
for ((try = 0; try < ${RUN_WAIT_TRIES:-60}; try++)); do
  # One failed call is not the end of the wait.
  run="$(gh run list --commit "$sha" --workflow ci.yaml --limit 1 \
    --json databaseId --jq '.[0].databaseId // empty')" || run=""
  [[ -n "$run" ]] && break
  sleep "${RUN_WAIT_SECONDS:-10}"
done
if [[ -z "$run" ]]; then
  echo "::error::no CI run started for release PR #${number} at ${sha}." \
    "Check that the release token can start workflows." >&2
  exit 1
fi

# The run holds each job, and a job with "needs" has no check until it starts.
if ! gh run watch "$run" --exit-status --interval 30 >/dev/null; then
  echo "::error::CI run ${run} failed for release PR #${number}, so it is not merged" >&2
  exit 1
fi
if ! gh pr checks "$number" >/dev/null; then
  echo "::error::a check of release PR #${number} did not pass, so it is not merged" >&2
  exit 1
fi

base_now="$(gh api "repos/{owner}/{repo}/git/ref/heads/${branch}" --jq .object.sha)"
if [[ "$base_now" != "$expected_base" ]]; then
  if [[ -n "$moved_is_ok" ]]; then
    echo "::notice::${branch} got a commit during the run, so the next run merges #${number}"
    exit 0
  fi
  echo "::error::${branch} got a commit during the run, so #${number} does not list it." \
    "Run the workflow again." >&2
  exit 1
fi

body="$(mktemp)"
trap 'rm -f -- "$body"' EXIT
gh pr view "$number" --json body --jq .body >"$body"
types=()
[[ "$branch" == release/* ]] && types=(--all-types)
if ! bash "$scripts/missed-commits.sh" "$expected_base" "$body" "${types[@]+"${types[@]}"}"; then
  echo "::error::the changelog of #${number} misses the commits above." \
    "Add a commit to ${branch} with one \"<type>: <text>\" line for each of them" \
    "at the end of its message. See RELEASING.md." >&2
  exit 1
fi

if ! gh pr merge "$number" --merge --match-head-commit "$sha"; then
  echo "::error::cannot merge release PR #${number} at ${sha}." \
    "If the head moved, run the workflow again." >&2
  exit 1
fi
echo "merged release PR #${number} at ${sha}"
