#!/usr/bin/env bash
# Usage: scripts/hawk.sh check
#        scripts/hawk.sh install [cargo install flags]
#
# The one owner of the cargo-hawk version and its Rust toolchain. CI, the pre-push hook, and
# docs/contributing.md all call this script.
set -euo pipefail

# cargo-hawk hooks unstable compiler internals, so the two versions move as a pair. 0.1.18 does
# not compile with Rust 1.101.0 (#1076).
toolchain=1.100.1
hawk_version=0.1.18

export RUSTUP_TOOLCHAIN="$toolchain"

die() {
  printf 'Cannot run cargo-hawk: %s.\n' "$1" >&2
  printf '%s\n' "${2:-Install it with: scripts/hawk.sh install --force}" >&2
  exit 1
}

install_hawk() {
  rustup toolchain install "$toolchain" --profile minimal \
    --component rustc-dev,llvm-tools-preview
  RUSTC_BOOTSTRAP=1 cargo install --locked cargo-hawk --version "$hawk_version" "$@"
}

require_setup() {
  local found status=0 components
  # stderr goes to the terminal, so a warning is not read as part of the version.
  found="$(cargo hawk --version)" || status=$?
  [[ $status -eq 0 ]] || die "\"cargo hawk --version\" failed with status $status"
  [[ "$found" == "cargo hawk $hawk_version" ]] ||
    die "need version $hawk_version, got \"$found\""
  require_toolchain rustc
  require_toolchain cargo
  components="$(rustup component list --installed --toolchain "$toolchain")" ||
    die "cannot list the components of toolchain $toolchain"
  [[ "$components" == *rustc-dev* ]] || die "toolchain $toolchain has no rustc-dev component"
}

# A cargo or rustc that rustup does not manage ignores RUSTUP_TOOLCHAIN.
require_toolchain() {
  local tool=$1 found path_hint="Put the rustup proxies, such as ~/.cargo/bin, first on PATH."
  found="$("$tool" --version)" || die "\"$tool --version\" failed" "$path_hint"
  [[ "$found" == "$tool $toolchain "* ]] ||
    die "RUSTUP_TOOLCHAIN=$toolchain did not take effect, $tool is \"$found\"" "$path_hint"
}

check() {
  require_setup
  # servarr_api and servarr_crds are excluded: sibling workspace crates use their pub surface.
  # --target-dir keeps the instrumented build, so the next run and the CI cache reuse it (#728).
  cargo hawk check --manifest-path Cargo.toml --target-dir target/hawk \
    --exclude-crate servarr_api --exclude-crate servarr_crds \
    -D hawk::unnecessary_public -D hawk::unnecessary_restricted_visibility
}

case "${1:-}" in
check)
  check
  ;;
install)
  shift
  install_hawk "$@"
  ;;
*)
  printf 'Usage: scripts/hawk.sh check|install [cargo install flags]\n' >&2
  exit 2
  ;;
esac
