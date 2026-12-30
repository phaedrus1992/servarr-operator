#!/usr/bin/env bash
# Merges the open release-please PR of a branch after its checks pass.
#
# Usage: merge-release-pr.sh <branch> [--stop-if-base-moves]
#
# --stop-if-base-moves leaves the PR open when the branch got a commit during the
# wait. The run for that commit puts it in the changelog and merges the PR.
#
# Needs GH_TOKEN, or a gh login, with write access to contents and pull requests.
# RUN_WAIT_TRIES and RUN_WAIT_SECONDS set how long it waits for the CI run to start.
#
# Exit 0: merged, or no release PR is open. Exit 1: a check failed, no CI run
# started, or the PR head moved. Exit 2: bad usage.
set -euo pipefail

if (($# < 1 || $# > 2)) || [[ -z "$1" || "${2:---stop-if-base-moves}" != --stop-if-base-moves ]]; then
  echo "usage: merge-release-pr.sh <branch> [--stop-if-base-moves]" >&2
  exit 2
fi
branch="$1"
stop_if_moved="${2:-}"
base_head() { gh api "repos/{owner}/{repo}/git/ref/heads/${branch}" --jq .object.sha; }
head_branch="release-please--branches--${branch}"

prs="$(gh pr list --base "$branch" --head "$head_branch" --state open \
  --json number,headRefOid,isCrossRepository)"
# --head also matches the same branch name in a fork.
pr="$(jq -r '[.[] | select(.isCrossRepository | not)][0] // empty
  | "\(.number) \(.headRefOid)"' <<<"$prs")"
if [[ -z "$pr" ]]; then
  echo "::notice::no release PR is open for ${branch}, so there is nothing to release"
  exit 0
fi
read -r number sha <<<"$pr"
if [[ -n "$stop_if_moved" ]]; then
  base_at_start="$(base_head)"
fi

run=""
for ((try = 0; try < ${RUN_WAIT_TRIES:-60}; try++)); do
  run="$(gh run list --commit "$sha" --workflow ci.yaml --limit 1 \
    --json databaseId --jq '.[0].databaseId // empty')"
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
if [[ -n "$stop_if_moved" ]]; then
  base_now="$(base_head)"
  if [[ "$base_now" != "$base_at_start" ]]; then
    echo "::notice::${branch} got a commit during the checks, so the next run merges #${number}"
    exit 0
  fi
fi
if ! gh pr merge "$number" --merge --match-head-commit "$sha"; then
  echo "::error::cannot merge release PR #${number} at ${sha}." \
    "If the head moved, run the workflow again." >&2
  exit 1
fi
echo "merged release PR #${number} at ${sha}"
