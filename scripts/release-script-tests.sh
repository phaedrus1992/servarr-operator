#!/usr/bin/env bash
# Runs the tests of the release scripts. The pre-push hook and CI call it.
set -euo pipefail

cd "$(dirname "$0")/.."
# The cut test covers highest-release.sh too, and the merge test find-release-pr.sh.
for test in merge-release-pr missed-commits highest-release cut-maintenance-branch \
  resolve-release-files bump-crd-chart-on-release-pr bump-crd-chart-version; do
  bash "scripts/${test}_test.sh"
done
bash scripts/changelog-extract.sh --self-check
# The copy list of a maintenance branch names each script that its workflows run.
files="$(bash scripts/cut-maintenance-branch.sh --list-files)"
workflows="$(grep -E '^\.github/' <<<"$files")"
# shellcheck disable=SC2086 # One path on each line, and no path has a space.
used="$(grep -ohE 'scripts/[a-z-]+\.sh' $workflows | sort -u)"
for script in $used; do
  if ! grep -qx "$script" <<<"$files"; then
    echo "FAIL: a maintenance workflow runs $script, which cut-maintenance-branch.sh does not copy" >&2
    exit 1
  fi
done
echo "all release script tests passed"
