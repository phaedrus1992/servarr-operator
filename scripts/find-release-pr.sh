#!/usr/bin/env bash
# Prints "<number> <head sha> <head branch>" of the open release-please PR of a
# branch, or nothing when there is none.
#
# Usage: find-release-pr.sh <branch>
set -euo pipefail

if (($# != 1)) || [[ -z "$1" ]]; then
  echo "usage: find-release-pr.sh <branch>" >&2
  exit 2
fi
head_branch="release-please--branches--$1"
prs="$(gh pr list --base "$1" --head "$head_branch" --state open \
  --json number,headRefOid,isCrossRepository)"
# --head also matches the same branch name in a fork.
jq -r --arg head "$head_branch" '[.[] | select(.isCrossRepository | not)][0] // empty
  | "\(.number) \(.headRefOid) \($head)"' <<<"$prs"
