#!/usr/bin/env bash
#
# Bumps the `version:` field of charts/servarr-crds/Chart.yaml when the generated CRD
# templates changed since the last release and the version did not. The release
# workflow runs it on the release PR (#781, #782, #1194).
#
# Environment:
#   WORKSPACE_ROOT  path to the workspace root (default: the git top level)
#   PREV_VERSION    the last release, such as "1.3.1" (default: the manifest of BASE_BRANCH)
#   BASE_BRANCH     the branch that the release PR targets (default: main)
#   TEMPLATES_REF   the commit whose CRD templates count (default: HEAD)
#
set -euo pipefail

WORKSPACE_ROOT="${WORKSPACE_ROOT:-$(git rev-parse --show-toplevel)}"
if [[ -z "${PREV_VERSION:-}" ]]; then
  manifest_ref="origin/${BASE_BRANCH:-main}:.release-please-manifest.json"
  if ! manifest="$(git -C "$WORKSPACE_ROOT" show "$manifest_ref")" ||
    ! PREV_VERSION="$(jq -er '.["."]' <<<"$manifest")"; then
    echo "error: cannot read .release-please-manifest.json from $manifest_ref." \
      "Fetch the base branch, or set PREV_VERSION." >&2
    exit 1
  fi
fi

CHART_FILE="$WORKSPACE_ROOT/charts/servarr-crds/Chart.yaml"
CRD_TEMPLATES_DIR="charts/servarr-crds/templates"
PREV_TAG="v$PREV_VERSION"

if [[ ! -f "$CHART_FILE" ]]; then
  echo "error: $CHART_FILE not found" >&2
  exit 1
fi

if ! git -C "$WORKSPACE_ROOT" rev-parse -q --verify "refs/tags/$PREV_TAG" >/dev/null; then
  echo "error: the tag $PREV_TAG of the last release does not exist. Fetch the tags." >&2
  exit 1
fi

crd_changed="$(git -C "$WORKSPACE_ROOT" diff --name-only "$PREV_TAG" "${TEMPLATES_REF:-HEAD}" -- "$CRD_TEMPLATES_DIR")"
if [[ -z "$crd_changed" ]]; then
  echo "ok: no CRD template changes since $PREV_TAG, servarr-crds chart version untouched"
  exit 0
fi

# release-please rewrites appVersion on each release PR, so only the version field counts.
if ! previous_chart="$(git -C "$WORKSPACE_ROOT" show "$PREV_TAG:charts/servarr-crds/Chart.yaml")"; then
  echo "error: cannot read charts/servarr-crds/Chart.yaml at $PREV_TAG" >&2
  exit 1
fi
previous_version="$(awk '/^version: / { print $2; exit }' <<<"$previous_chart")"
current_version="$(awk '/^version: / { print $2; exit }' "$CHART_FILE")"
if [[ -z "$previous_version" ]]; then
  echo "error: charts/servarr-crds/Chart.yaml at $PREV_TAG has no version line" >&2
  exit 1
fi
if [[ ! "$current_version" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
  echo "error: $CHART_FILE version '$current_version' is not a plain X.Y.Z — refusing to guess a bump" >&2
  exit 1
fi
major="${BASH_REMATCH[1]}"
minor="${BASH_REMATCH[2]}"
patch="${BASH_REMATCH[3]}"
if [[ "$current_version" != "$previous_version" ]]; then
  echo "ok: CRD templates changed since $PREV_TAG, and charts/servarr-crds/Chart.yaml was already bumped"
  exit 0
fi
# main takes a new minor and a release branch takes a patch, so the two lines do
# not give one number to two charts.
if [[ "${BASE_BRANCH:-main}" == main ]]; then
  minor=$((minor + 1))
  patch=0
else
  patch=$((patch + 1))
fi
released=$'\n'
for tag in $(git -C "$WORKSPACE_ROOT" tag -l 'v*'); do
  if chart="$(git -C "$WORKSPACE_ROOT" show "$tag:charts/servarr-crds/Chart.yaml" 2>/dev/null)"; then
    released+="$(awk '/^version: / { print $2; exit }' <<<"$chart")"$'\n'
  fi
done
while [[ "$released" == *$'\n'"$major.$minor.$patch"$'\n'* ]]; do
  patch=$((patch + 1))
done
new_version="$major.$minor.$patch"

sed -i.bak "s/^version: .*/version: $new_version/" "$CHART_FILE"
rm -f "$CHART_FILE.bak"
echo "bumped charts/servarr-crds/Chart.yaml version $current_version -> $new_version" \
  "(CRD templates changed since $PREV_TAG with no matching bump)"
