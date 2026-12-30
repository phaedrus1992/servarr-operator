#!/usr/bin/env bash
# Bumps the CRD chart version on a release-please branch, when it needs a bump.
#
# Usage: bump-crd-chart-on-release-pr.sh <release-pr-branch> <base-branch>
#
# Needs a full clone, and GH_TOKEN with write access to push the commit.
set -euo pipefail

if (($# != 2)) || [[ -z "$1" || -z "$2" ]]; then
  echo "usage: bump-crd-chart-on-release-pr.sh <release-pr-branch> <base-branch>" >&2
  exit 2
fi
head_branch="$1"
base="$2"
chart=charts/servarr-crds/Chart.yaml

git fetch -q origin "$base" "$head_branch"
git checkout -q -B "$head_branch" "origin/$head_branch"
BASE_BRANCH="$base" bash scripts/bump-crd-chart-version.sh
if git diff --quiet -- "$chart"; then
  exit 0
fi
git -c user.name="github-actions[bot]" \
  -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
  commit -q -m "chore: bump the CRD chart version" -- "$chart"
if [[ -n "${GH_TOKEN:-}" ]]; then
  gh auth setup-git
fi
git push -q origin "HEAD:$head_branch"
