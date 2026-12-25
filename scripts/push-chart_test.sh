#!/usr/bin/env bash
# Tests for push-chart.sh with stub helm and cosign commands.
set -euo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -r "$work"' EXIT
digest="sha256:$(printf 'a%.0s' {1..64})"

cat >"$work/helm" <<'STUB'
#!/usr/bin/env bash
[[ -n "${HELM_FAILS:-}" ]] && exit 1
echo "Pushed: ghcr.io/owner/servarr/servarr-crds:1.0.0" >&2
echo "Digest: ${STUB_DIGEST}" >&2
STUB
cat >"$work/cosign" <<'STUB'
#!/usr/bin/env bash
echo "$*" >>"$COSIGN_LOG"
STUB
chmod +x "$work/helm" "$work/cosign"

run() {
  : >"$work/log"
  PATH="$work:$PATH" COSIGN_LOG="$work/log" STUB_DIGEST="$1" \
    bash "$script_dir/push-chart.sh" chart.tgz oci://ghcr.io/owner/servarr >/dev/null 2>&1
}

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

run "$digest" || fail "a good push must succeed"
grep -qF "sign --yes ghcr.io/owner/servarr/servarr-crds@${digest}" "$work/log" ||
  fail "the pushed digest must be signed"
grep -q '^verify ' "$work/log" || fail "the signature must be verified"

if run "not-a-digest"; then
  fail "a push with no digest must fail"
fi
[[ ! -s "$work/log" ]] || fail "nothing may be signed without a digest"

if HELM_FAILS=1 run "$digest"; then
  fail "a failed push must fail"
fi
[[ ! -s "$work/log" ]] || fail "nothing may be signed after a failed push"

echo "push-chart.sh tests passed"
