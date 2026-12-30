#!/usr/bin/env bash
# Names the commits that the changelog section of a release does not list.
#
# Usage: missed-commits.sh <branch-head> <section-file> [--all-types]
#
# release-please reads the history in commit-date order and stops at the last
# release. A commit that is dated before that release, and merged after it, is
# not in the changelog. This finds each releasable line of each commit since the
# last release tag that the section does not list. --all-types is for a release
# branch, where each type releases.
#
# Exit 0: the section lists each commit. Exit 1: it names the others. Exit 2: bad
# usage, or git cannot read the history.
set -euo pipefail

if (($# < 2 || $# > 3)) || [[ "${3:---all-types}" != --all-types ]]; then
  echo "usage: missed-commits.sh <branch-head> <section-file> [--all-types]" >&2
  exit 2
fi
head_commit="$1"
section_file="$2"
releasing='image|feat|fix|perf|build|revert'
hidden='chore|ci|docs|refactor|test|style'
if [[ -n "${3:-}" ]]; then
  releasing="$releasing|$hidden"
fi
scope='(\([a-z0-9._/-]+\))?'
# A line that releases: a releasing type, or a "!" after any type.
line_re="^((${releasing})${scope}!?|(${hidden})${scope}!): (.+)"

die() {
  echo "missed-commits: $1" >&2
  exit 2
}

[[ -r "$section_file" ]] || die "cannot read $section_file"
manifest="$(git show "$head_commit:.release-please-manifest.json")" ||
  die "cannot read the manifest of $head_commit"
version="$(jq -er '.["."]' <<<"$manifest")" || die "the manifest has no version"
git rev-parse -q --verify "refs/tags/v$version" >/dev/null || die "the tag v$version does not exist"
commits="$(git rev-list --no-merges "v$version..$head_commit")" ||
  die "cannot list the commits since v$version"
section="$(<"$section_file")"

# The text of each entry, without the list mark, the scope, and the links.
entries=$'\n'
while IFS= read -r entry; do
  [[ "$entry" == "* "* ]] || continue
  entry="${entry#\* }"
  [[ "$entry" != \*\**:\*\*\ * ]] || entry="${entry#*:\*\* }"
  entry="${entry%% (\[*}"
  entries+="$entry"$'\n'
done <<<"$section"

listed() { [[ "$entries" == *$'\n'"$1"$'\n'* ]]; }

missed=0
for sha in $commits; do
  # A link in the section names the commit.
  [[ "$section" != *"$sha"* ]] || continue
  message="$(git log -1 --format=%B "$sha")"
  subject="${message%%$'\n'*}"
  if grep -Eq '^BREAKING[ -]CHANGE: ' <<<"$message" && ! [[ "$subject" =~ $line_re ]]; then
    echo "${sha:0:12} $subject"
    missed=1
    continue
  fi
  while IFS= read -r line; do
    [[ "$line" =~ $line_re ]] || continue
    text="${BASH_REMATCH[${#BASH_REMATCH[@]} - 1]}"
    # release-please writes a pull request number as a link.
    text="${text% (#*)}"
    if ! listed "$text"; then
      echo "${sha:0:12} $line"
      missed=1
    fi
  done <<<"$message"
done
exit "$missed"
