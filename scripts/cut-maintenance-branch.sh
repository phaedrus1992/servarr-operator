#!/usr/bin/env bash
# Creates release/<old-major>.x when a release raises the major.
#
# Usage: cut-maintenance-branch.sh <new-version> <previous-tag>
#        cut-maintenance-branch.sh --list-files
#
# The branch starts at <previous-tag>. It gets the release workflows, scripts, and
# configs of the current commit, and a manifest with the old version. An empty
# <previous-tag>, a release of the same major, or a branch that exists changes
# nothing. GH_TOKEN needs write access to contents and workflows.
set -euo pipefail

# Each workflow script goes with its test. The ci.yaml of the old tag runs it.
files=(
  .github/workflows/forward-merge-release.yml
  .github/workflows/release-maintenance.yaml
  .github/workflows/release.yaml
  .github/workflows/_publish.yaml
  release-please-config.maintenance.json
  scripts/bump-crd-chart-on-release-pr.sh
  scripts/bump-crd-chart-on-release-pr_test.sh
  scripts/bump-crd-chart-version.sh
  scripts/bump-crd-chart-version_test.sh
  scripts/changelog-extract.sh
  scripts/check-commit-messages.sh
  scripts/check-commit-messages_test.sh
  scripts/find-release-pr.sh
  scripts/highest-release.sh
  scripts/highest-release_test.sh
  scripts/merge-release-pr.sh
  scripts/merge-release-pr_test.sh
  scripts/missed-commits.sh
  scripts/missed-commits_test.sh
  scripts/push-chart.sh
  scripts/push-chart_test.sh
  scripts/release-dockerfile.sh
  scripts/release-dockerfile_test.sh
  scripts/resolve-release-files.sh
  scripts/resolve-release-files_test.sh
  scripts/release-script-tests.sh
)

if [[ "${1:-}" == --list-files ]]; then
  printf '%s\n' "${files[@]}"
  exit 0
fi
if (($# != 2)) || [[ ! "$1" =~ ^([0-9]+)\.[0-9]+\.[0-9]+$ ]]; then
  echo "usage: cut-maintenance-branch.sh <new-version> <previous-tag>" >&2
  exit 2
fi
new_major="${BASH_REMATCH[1]}"
previous="$2"
if [[ -z "$previous" ]]; then
  exit 0
fi
if [[ ! "$previous" =~ ^v([0-9]+)\.[0-9]+\.[0-9]+$ ]]; then
  echo "cut-maintenance-branch: \"$previous\" is not a vX.Y.Z tag" >&2
  exit 2
fi
old_major="${BASH_REMATCH[1]}"
if ((new_major <= old_major)); then
  exit 0
fi
branch="release/${old_major}.x"
heads="$(git ls-remote --heads origin "refs/heads/$branch")"
if [[ -n "$heads" ]]; then
  git fetch -q origin "$branch"
  if ! git cat-file -e FETCH_HEAD:.release-please-manifest.json 2>/dev/null; then
    echo "::warning::$branch exists with no release manifest, so it does not release"
  fi
  exit 0
fi

source_commit="$(git rev-parse HEAD)"
start="$(git symbolic-ref -q --short HEAD || echo "$source_commit")"
trap 'git checkout -q -f "$start"' EXIT
git checkout -q -B "$branch" "$previous"
git checkout -q "$source_commit" -- "${files[@]}"
printf '{".": "%s"}\n' "${previous#v}" >.release-please-manifest.json
git add .release-please-manifest.json "${files[@]}"
# No release for the cut itself. The next change on the branch releases it.
git -c user.name="github-actions[bot]" \
  -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
  commit -q -m "ci: start the $branch maintenance branch [skip ci]"
if [[ -n "${GH_TOKEN:-}" ]]; then
  gh auth setup-git
fi
git push -q origin "$branch"
echo "created $branch at $previous"
