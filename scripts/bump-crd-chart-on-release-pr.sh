#!/usr/bin/env bash
# Bumps the CRD chart version on the open release PR of a branch, when it needs a bump.
#
# Usage: bump-crd-chart-on-release-pr.sh <base-branch>
#
# Each release run calls it, so a commit that leaves the PR body unchanged, or an
# earlier failed run, still gets the bump. Needs a full clone, and GH_TOKEN with
# write access to push the commit.
set -euo pipefail

if (($# != 1)) || [[ -z "$1" ]]; then
  echo "usage: bump-crd-chart-on-release-pr.sh <base-branch>" >&2
  exit 2
fi
base="$1"
scripts="$(cd "$(dirname "$0")" && pwd)"
chart=charts/servarr-crds/Chart.yaml

pr="$(bash "$scripts/find-release-pr.sh" "$base")"
if [[ -z "$pr" ]]; then
  echo "::notice::no release PR is open for ${base}, so the CRD chart needs no bump yet"
  exit 0
fi
read -r _ _ head_branch <<<"$pr"

git fetch -q --tags origin "$base" "$head_branch"
# The bump script of this run, and not the one of the PR branch.
work="$(mktemp -d)"
cp "$scripts/bump-crd-chart-version.sh" "$work/bump.sh"
start="$(git symbolic-ref -q --short HEAD || git rev-parse HEAD)"
# The later steps of the job run the scripts of the starting commit.
trap 'git checkout -q -f "$start"; rm -r -f -- "$work"' EXIT
git checkout -q -B "$head_branch" "origin/$head_branch"
# The PR branch can lack a later commit, so the templates come from the base.
BASE_BRANCH="$base" TEMPLATES_REF="origin/$base" bash "$work/bump.sh"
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
