#!/usr/bin/env bash
# Tests for hawk.sh. Fake cargo, rustc, and rustup commands stand in for the real ones.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

cat >"$tmp/cargo" <<'SH'
#!/usr/bin/env bash
if [[ "$*" == "hawk --version" ]]; then
  echo "warning: something on stderr" >&2
  echo "${FAKE_HAWK-cargo hawk 0.1.18}"
  exit "${FAKE_HAWK_STATUS:-0}"
fi
if [[ "$*" == "--version" ]]; then
  echo "cargo ${FAKE_CARGO-$RUSTUP_TOOLCHAIN} (abc 2026-01-01)"
  exit 0
fi
echo "$RUSTUP_TOOLCHAIN: $*" >>"$FAKE_LOG"
SH
cat >"$tmp/rustc" <<'SH'
#!/usr/bin/env bash
echo "rustc ${FAKE_RUSTC-$RUSTUP_TOOLCHAIN} (abc 2026-01-01)"
SH
cat >"$tmp/rustup" <<'SH'
#!/usr/bin/env bash
if [[ "$1" == component ]]; then
  echo "${FAKE_COMPONENTS-rustc-dev-aarch64}"
  exit 0
fi
echo "rustup $*" >>"$FAKE_LOG"
exit "${FAKE_RUSTUP_STATUS:-0}"
SH
chmod +x "$tmp/cargo" "$tmp/rustc" "$tmp/rustup"

run() {
  : >"$tmp/log"
  PATH="$tmp:$PATH" FAKE_LOG="$tmp/log" "$here/hawk.sh" "$@" >"$tmp/out" 2>&1
}

expect_failure() {
  local message=$1
  if run check; then
    fail "check passed, want: $message"
  fi
  grep -qF -- "$message" "$tmp/out" || fail "want '$message', got: $(cat "$tmp/out")"
}

run check || fail "a good setup failed: $(cat "$tmp/out")"
grep -q -- '--target-dir target/hawk' "$tmp/log" || fail "no target dir: $(cat "$tmp/log")"
for flag in '-D hawk::unnecessary_public' '-D hawk::unnecessary_restricted_visibility' \
  '--exclude-crate servarr_api' '--exclude-crate servarr_crds'; do
  grep -qF -- "$flag" "$tmp/log" || fail "no '$flag' in: $(cat "$tmp/log")"
done

FAKE_HAWK='cargo hawk 0.0.1' expect_failure 'need version 0.1.18, got "cargo hawk 0.0.1"'
FAKE_HAWK_STATUS=101 expect_failure '"cargo hawk --version" failed with status 101'
FAKE_RUSTC=1.0.0 expect_failure 'did not take effect, rustc is'
FAKE_CARGO=1.0.0 expect_failure 'did not take effect, cargo is'
grep -qF 'first on PATH' "$tmp/out" || fail "the PATH hint is missing: $(cat "$tmp/out")"
FAKE_COMPONENTS=clippy expect_failure 'has no rustc-dev component'

run install --force || fail "install failed: $(cat "$tmp/out")"
grep -q 'rustup toolchain install .* --component rustc-dev,llvm-tools-preview' "$tmp/log" ||
  fail "no toolchain install: $(cat "$tmp/log")"
grep -q '^1\.100\.1: install --locked cargo-hawk --version 0.1.18 --force' "$tmp/log" ||
  fail "no hawk install: $(cat "$tmp/log")"

if FAKE_RUSTUP_STATUS=1 run install; then
  fail "install passed after a failed toolchain install"
fi
if grep -q 'install --locked' "$tmp/log"; then
  fail "cargo install ran after a failed toolchain install"
fi

if run bogus; then
  fail "an unknown command passed"
fi

echo "hawk_test.sh: all tests passed"
