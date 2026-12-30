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
# git cannot read the history. Exit 3: the range reaches the search depth.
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

# release-please stops after this many commits, and only logs a warning. The
# release configs set the same number.
depth="${COMMIT_SEARCH_DEPTH:-5000}"
count="$(git rev-list --count "v$version..$head_commit" --)" || die "cannot count the commits"
if ((count >= depth)); then
  echo "$count commits since v$version, and release-please reads only $depth"
  exit 3
fi

old="$(awk -v released="$released" '$1 != "" && $1 + 0 <= released + 0 { sub(/^[0-9]+ /, ""); print }' \
  <<<"$commits")"
if [[ -n "$old" ]]; then
  echo "$old"
  exit 1
fi
