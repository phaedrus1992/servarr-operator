#!/usr/bin/env bash
# Names the commits that a release PR body does not list.
#
# Usage: missed-commits.sh <branch-head> <pr-body-file> [--all-types]
#
# release-please reads the history in commit-date order and stops at the last
# release. A commit that is dated before that release, and merged after it, is
# not in the changelog. This finds each releasable commit since the last release
# tag that the body does not name. --all-types is for a release branch, where
# each type releases.
#
# Exit 0: the body lists each commit. Exit 1: it names the others. Exit 2: bad
# usage, or git cannot read the history.
set -euo pipefail

if (($# < 2 || $# > 3)) || [[ "${3:---all-types}" != --all-types ]]; then
  echo "usage: missed-commits.sh <branch-head> <pr-body-file> [--all-types]" >&2
  exit 2
fi
head_commit="$1"
body_file="$2"
types='image|feat|fix|perf|build|revert'
if [[ -n "${3:-}" ]]; then
  types="$types|chore|ci|docs|refactor|test|style"
fi
scope='(\([a-z0-9._/-]+\))?'
releasable_re="^((${types})${scope}!?|[a-z]+${scope}!): (.+)\$"

die() {
  echo "missed-commits: $1" >&2
  exit 2
}

[[ -r "$body_file" ]] || die "cannot read $body_file"
manifest="$(git show "$head_commit:.release-please-manifest.json")" ||
  die "cannot read the manifest of $head_commit"
version="$(jq -er '.["."]' <<<"$manifest")" || die "the manifest has no version"
git rev-parse -q --verify "refs/tags/v$version" >/dev/null || die "the tag v$version does not exist"
commits="$(git rev-list --no-merges "v$version..$head_commit")" ||
  die "cannot list the commits since v$version"
body="$(<"$body_file")"

missed=0
for sha in $commits; do
  subject="$(git log -1 --format=%s "$sha")"
  [[ "$subject" =~ $releasable_re ]] || continue
  text="${BASH_REMATCH[${#BASH_REMATCH[@]} - 1]}"
  # release-please writes a pull request number as a link.
  text="${text% (#*)}"
  if [[ "$body" != *"$sha"* && "$body" != *"$text"* ]]; then
    echo "${sha:0:12} $subject"
    missed=1
  fi
done
exit "$missed"
