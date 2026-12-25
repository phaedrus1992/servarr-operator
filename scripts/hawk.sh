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
  printf 'Install it with: scripts/hawk.sh install --force\n' >&2
  exit 1
}

install_hawk() {
  rustup toolchain install "$toolchain" --profile minimal \
    --component rustc-dev,llvm-tools-preview
  RUSTC_BOOTSTRAP=1 cargo install --locked cargo-hawk --version "$hawk_version" "$@"
}

require_setup() {
  local found status=0 compiler components
  # stderr goes to the terminal, so a warning is not read as part of the version.
  found="$(cargo hawk --version)" || status=$?
  [[ $status -eq 0 ]] || die "\"cargo hawk --version\" failed with status $status"
  [[ "$found" == "cargo hawk $hawk_version" ]] ||
    die "need version $hawk_version, got \"$found\""
  # A cargo that rustup does not manage ignores RUSTUP_TOOLCHAIN.
  compiler="$(rustc --version)"
  [[ "$compiler" == "rustc $toolchain "* ]] ||
    die "RUSTUP_TOOLCHAIN=$toolchain did not take effect, rustc is \"$compiler\""
  components="$(rustup component list --installed --toolchain "$toolchain")"
  [[ "$components" == *rustc-dev* ]] || die "toolchain $toolchain has no rustc-dev component"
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
