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
used=""
while IFS= read -r workflow; do
  [[ "$workflow" == .github/* ]] || continue
  found="$(grep -ohE 'scripts/[A-Za-z0-9._-]+\.sh' "$workflow" || true)"
  used+="$found"$'\n'
done <<<"$files"
checked=0
while IFS= read -r script; do
  [[ -n "$script" ]] || continue
  checked=$((checked + 1))
  if ! grep -qx "$script" <<<"$files"; then
    echo "FAIL: a maintenance workflow runs $script, which cut-maintenance-branch.sh does not copy" >&2
    exit 1
  fi
done <<<"$used"
if ((checked == 0)); then
  echo "FAIL: found no script in the maintenance workflows" >&2
  exit 1
fi
# The commit check accepts each type that a release config names.
for type in $(jq -r '.packages["."]["changelog-sections"][].type' release-please-config*.json); do
  grep -Eq "^types='([a-z]+\|)*${type}(\|[a-z]+)*'" scripts/check-commit-messages.sh || {
    echo "FAIL: check-commit-messages.sh refuses the type $type of a release config" >&2
    exit 1
  }
done
# The missed-commit check and release-please stop at the same depth.
for config in release-please-config*.json; do
  depth="$(jq -er '."commit-search-depth"' "$config")"
  grep -q "COMMIT_SEARCH_DEPTH:-${depth}}" scripts/missed-commits.sh || {
    echo "FAIL: missed-commits.sh does not use the commit-search-depth of $config" >&2
    exit 1
  }
done
echo "all release script tests passed"
