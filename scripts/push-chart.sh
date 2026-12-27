#!/usr/bin/env bash
# Push a packaged chart to an OCI registry, then sign and verify its digest (#1114).
# A version that is already published with the same content is only signed, so a rerun of a
# release repairs a failed signature. A published version with other content is refused.
# Usage: push-chart.sh <chart.tgz> <oci://registry/path>
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: push-chart.sh <chart.tgz> <oci://registry/path>" >&2
  exit 2
fi
package="$1"
registry="$2"

# The identity is the workflow that signs, on the tag path or the reusable path.
identity='^https://github\.com/phaedrus1992/servarr-operator/\.github/workflows/(release|_publish)\.yaml@refs/tags/v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'

die() {
  echo "::error::push-chart.sh: $1" >&2
  exit 1
}

# Set `digest` from the output of `helm push` or `helm pull`.
read_digest() {
  digest="$(awk '$1 == "Digest:" { print $2 }' <<<"$1")"
  [[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || return 1
}

chart="$(helm show chart "$package")" || die "cannot read $package"
name="$(awk '/^name:/ { print $2 }' <<<"$chart")"
version="$(awk '/^version:/ { print $2 }' <<<"$chart")"
[[ -n "$name" && -n "$version" ]] || die "$package names no chart and version"

work="$(mktemp -d)"
trap 'rm -r "$work"' EXIT
mkdir "$work/published" "$work/local" "$work/remote"

if pulled="$(helm pull "$registry/$name" --version "$version" -d "$work/published" 2>&1)"; then
  tar xzf "$package" -C "$work/local"
  tar xzf "$work/published/$name-$version.tgz" -C "$work/remote"
  different=0
  diff -r "$work/local" "$work/remote" >&2 || different=$?
  [[ "$different" -le 1 ]] || die "cannot compare $name $version with the published chart"
  [[ "$different" -eq 0 ]] ||
    die "$name $version is already published with other content. Bump the chart version."
  read_digest "$pulled" || die "helm pull printed no digest for $name $version"
  echo "$name $version is already published with the same content"
else
  # Only a missing version may be pushed. Another fault could hide a published one, and its
  # message can also say "not found", so match the reference of the version.
  grep -qF "${registry#oci://}/$name:$version: not found" <<<"$pulled" ||
    die "cannot tell whether $name $version is published: $pulled"
  output="$(helm push "$package" "$registry" 2>&1)" ||
    die "helm push of $package to $registry failed: $output"
  echo "$output"
  read_digest "$output" || die "helm push printed no digest, so $name $version is not signed"
fi

reference="${registry#oci://}/$name@$digest"

sign_and_verify() {
  cosign sign --yes "$reference" || return 1
  cosign verify \
    --certificate-identity-regexp "$identity" \
    --certificate-oidc-issuer 'https://token.actions.githubusercontent.com' \
    "$reference" >/dev/null && return
  echo "push-chart.sh: $reference is signed, but the signature does not verify against the" \
    "identity of a v* release tag, from ${GITHUB_REF:-an unknown ref}" >&2
  return 1
}

for attempt in 1 2 3; do
  if sign_and_verify; then
    echo "signed $reference"
    exit 0
  fi
  echo "push-chart.sh: signing attempt $attempt of 3 failed for $reference" >&2
  [[ "$attempt" -eq 3 ]] || sleep "${PUSH_CHART_RETRY_DELAY:-15}"
done
die "$reference is published but not signed with a verified signature. Run the release job again from its tag."
