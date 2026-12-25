#!/usr/bin/env bash
# Push a packaged chart to an OCI registry, then sign and verify the pushed digest (#1114).
# Usage: push-chart.sh <chart.tgz> <oci://registry/path>
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: push-chart.sh <chart.tgz> <oci://registry/path>" >&2
  exit 2
fi

# The identity is the workflow that signs, on the tag path or the reusable path.
identity='https://github\.com/phaedrus1992/servarr-operator/\.github/workflows/(release|_publish)\.yaml@.*'

if ! output="$(helm push "$1" "$2" 2>&1)"; then
  echo "$output" >&2
  echo "push-chart.sh: helm push of $1 to $2 failed" >&2
  exit 1
fi
echo "$output"

pushed="$(awk '$1 == "Pushed:" { print $2 }' <<<"$output")"
digest="$(awk '$1 == "Digest:" { print $2 }' <<<"$output")"
if [[ -z "$pushed" || ! "$digest" =~ ^sha256:[0-9a-f]{64}$ ]]; then
  echo "push-chart.sh: helm push printed no reference and digest for $1, so it is not signed" >&2
  exit 1
fi

# The last colon starts the tag. A registry port has a slash after its colon.
reference="${pushed%:*}@${digest}"
cosign sign --yes "$reference"
cosign verify \
  --certificate-identity-regexp "$identity" \
  --certificate-oidc-issuer 'https://token.actions.githubusercontent.com' \
  "$reference" >/dev/null
echo "signed $reference"
