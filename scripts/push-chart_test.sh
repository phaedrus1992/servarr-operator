#!/usr/bin/env bash
# Tests for push-chart.sh with stub helm and cosign commands.
set -euo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -r "$work"' EXIT
digest="sha256:$(printf 'a%.0s' {1..64})"

mkdir -p "$work/src/servarr-crds" "$work/other/servarr-crds"
echo "name: servarr-crds" >"$work/src/servarr-crds/Chart.yaml"
echo "changed" >"$work/other/servarr-crds/Chart.yaml"
tar czf "$work/chart.tgz" -C "$work/src" servarr-crds
tar czf "$work/other.tgz" -C "$work/other" servarr-crds

# PUBLISHED holds the package that the registry has. PULL_ERROR replaces the answer of a pull.
cat >"$work/helm" <<'STUB'
#!/usr/bin/env bash
case "$1" in
  show)
    printf 'name: servarr-crds\nversion: 1.0.0\n'
    ;;
  pull)
    if [[ -z "${PUBLISHED:-}" ]]; then
      # The text of Helm 4 for a version that GHCR does not have.
      missing='failed to perform "FetchReference" on source:'
      missing="$missing ghcr.io/owner/servarr/servarr-crds:1.0.0: not found"
      echo "Error: ${PULL_ERROR:-$missing}" >&2
      exit 1
    fi
    cp "$PUBLISHED" "${@: -1}/servarr-crds-1.0.0.tgz"
    echo "Digest: ${STUB_DIGEST}" >&2
    ;;
  push)
    echo "push" >>"$LOG"
    echo "Digest: ${STUB_DIGEST}" >&2
    ;;
esac
STUB
cat >"$work/cosign" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$LOG"
[[ "${COSIGN_FAILS:-}" != "$1" ]]
STUB
chmod +x "$work/helm" "$work/cosign"

# run [VAR=value]... : run the script with a stub setup, and keep its output in $work/out.
run() {
  : >"$work/log"
  env PATH="$work:$PATH" LOG="$work/log" STUB_DIGEST="$digest" PUSH_CHART_RETRY_DELAY=0 "$@" \
    bash "$script_dir/push-chart.sh" "$work/chart.tgz" oci://ghcr.io/owner/servarr \
    >"$work/out" 2>&1
}

fail() {
  echo "FAIL: $1" >&2
  cat "$work/out" >&2
  exit 1
}

said() {
  grep -qF "$1" "$work/out" || fail "expected the message: $1"
}

signed="sign --yes ghcr.io/owner/servarr/servarr-crds@${digest}"

run || fail "a new version must be pushed and signed"
grep -qx push "$work/log" || fail "a new version must be pushed"
grep -qxF "$signed" "$work/log" || fail "the pushed digest must be signed"
grep -q '^verify ' "$work/log" || fail "the signature must be verified"

run PUBLISHED="$work/chart.tgz" || fail "a rerun with the same content must succeed"
! grep -qx push "$work/log" || fail "a published version must not be pushed again"
grep -qxF "$signed" "$work/log" || fail "a rerun must sign the published digest"

if run PUBLISHED="$work/other.tgz"; then
  fail "a published version with other content must be refused"
fi
said "already published with other content"
[[ ! -s "$work/log" ]] || fail "nothing may be pushed or signed over other content"

for fault in "unauthorized" 'exec: "docker-credential-x": executable file not found in PATH'; do
  if run PULL_ERROR="$fault"; then
    fail "an unknown registry fault must stop the push: $fault"
  fi
  said "cannot tell whether"
  [[ ! -s "$work/log" ]] || fail "nothing may be pushed after a registry fault"
done

for step in sign verify; do
  if run COSIGN_FAILS="$step"; then
    fail "a failed cosign $step must fail the script"
  fi
  said "published but not signed"
  ! grep -q '^signed ' "$work/out" || fail "a failed $step must not report a signature"
  [[ "$(grep -c '^sign ' "$work/log")" -eq 3 ]] || fail "a failed $step must be tried 3 times"
done

# Each published identity pattern names the refs that sign a release (#1128).
root="$script_dir/.."
base=https://github.com/phaedrus1992/servarr-operator/.github/workflows
patterns=0
while IFS= read -r pattern; do
  patterns=$((patterns + 1))
  if [[ $pattern == *file-server-image* ]]; then
    good=(file-server-image.yaml@refs/heads/main file-server-image.yaml@refs/heads/release/2.x)
    bad=(file-server-image.yaml@refs/heads/feat/x file-server-image.yaml@refs/tags/v2.0.0)
  else
    good=(_publish.yaml@refs/tags/v2.0.0 release.yaml@refs/tags/v2.0.0-rc-1)
    bad=(_publish.yaml@refs/heads/main release.yaml@refs/tags/v2.0 release.yaml@refs/tags/v2.0.0.1)
  fi
  for ref in "${good[@]}"; do
    [[ $base/$ref =~ $pattern ]] || fail "an identity pattern rejects $ref: $pattern"
  done
  for ref in "${bad[@]}"; do
    [[ ! $base/$ref =~ $pattern ]] || fail "an identity pattern accepts $ref: $pattern"
  done
done < <(grep -ohE "'[^']*github\\\\\.com/phaedrus1992/[^']*'" "$root/scripts/push-chart.sh" \
  "$root/.github/workflows/_publish.yaml" "$root/.github/workflows/file-server-image.yaml" \
  "$root/docs/image-verification.md" | tr -d "'")
[[ $patterns -eq 7 ]] || fail "expected 7 identity patterns, found $patterns"
# The file server image is signed only from the refs that its identity pattern accepts.
grep -qF "if: github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/heads/release/')" \
  "$root/.github/workflows/file-server-image.yaml" || fail "the publish gate of the file server changed"

echo "push-chart.sh tests passed"
