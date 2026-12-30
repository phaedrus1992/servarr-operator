#!/usr/bin/env bash
# Names the commits that release-please cannot put in the next changelog.
#
# Usage: missed-commits.sh <branch-head>
#
# release-please reads the history in commit-date order and stops at the last
# release. A commit that is not newer than that release, and merged after it, is
# not in the changelog and does not count for the version.
#
# Exit 0: there is no such commit. Exit 1: it names them. Exit 2: bad usage, or
# git cannot read the history.
set -euo pipefail

die() {
  echo "missed-commits: $1" >&2
  exit 2
}

(($# == 1)) || die "usage: missed-commits.sh <branch-head>"
head_commit="$1"

manifest="$(git show "$head_commit:.release-please-manifest.json")" ||
  die "cannot read the manifest of $head_commit"
version="$(jq -er '.["."]' <<<"$manifest")" || die "the manifest has no version"
released="$(git log -1 --format=%ct "v$version" --)" || die "the tag v$version does not exist"
commits="$(git log --no-merges --format='%ct %h %s' "v$version..$head_commit" --)" ||
  die "cannot list the commits since v$version"

old="$(awk -v released="$released" '$1 != "" && $1 + 0 <= released + 0 { sub(/^[0-9]+ /, ""); print }' \
  <<<"$commits")"
if [[ -n "$old" ]]; then
  echo "$old"
  exit 1
fi
