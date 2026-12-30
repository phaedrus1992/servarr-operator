#!/usr/bin/env bash
set -euo pipefail

# Print the changelog body for a given version.
# Usage: changelog-extract.sh <version> [changelog-path]
#   <version>        e.g. 1.2.3 (no leading v)
# Exits 1 if no matching "## [<version>]" or "### [<version>]" section exists.
#
# --self-check runs an inline assertion on a fixture and exits.

extract() {
  local version="$1" file="$2"
  # The dots of the version are literal in the header expression.
  awk -v ver="${version//./[.]}" '
    BEGIN { found = 0 }
    # release-please writes "## [1.2.0](url) (date)", or "###" for a patch release.
    $0 ~ "^###? \\[" ver "\\]" { found = 1; next }
    found && (/^###? \[[0-9]/ || /^\[[0-9]+\.[0-9]+\.[0-9]+\]: /) { exit }
    found { print }
  ' "$file"
}

self_check() {
  local out
  tmp="$(mktemp)"
  # EXIT, because each failure path exits.
  trap 'rm -f -- "${tmp:-}"' EXIT
  cat >"$tmp" <<'EOF'
# Changelog

## [1x2x0] - 2026-01-03

- Wrong section

## [1.2.0] - 2026-01-02

### Added

- Second thing

## [1.1.0] - 2026-01-01

### Added

- First thing

[1.1.0]: https://example/compare/v1.0.0...v1.1.0
EOF
  out="$(extract "1.2.0" "$tmp")"
  case "$out" in
  *"Second thing"*) ;;
  *)
    echo "self-check FAILED: missing current section body" >&2
    exit 1
    ;;
  esac
  if [[ "$out" == *"First thing"* || "$out" == *"compare"* || "$out" == *"Wrong section"* ]]; then
    echo "self-check FAILED: an older section or a link line leaked" >&2
    exit 1
  fi
  cat >"$tmp" <<'EOF'
# Changelog

## [2.1.0](https://example/compare) (2027-01-01)

### Added

* New thing

### [2.0.1](https://example/compare) (2026-12-30)

### Fixed

* Old thing
EOF
  out="$(extract "2.1.0" "$tmp")"
  if [[ "$out" != *"New thing"* || "$out" == *"Old thing"* ]]; then
    echo "self-check FAILED: release-please minor heading" >&2
    exit 1
  fi
  out="$(extract "2.0.1" "$tmp")"
  if [[ "$out" != *"Old thing"* ]]; then
    echo "self-check FAILED: release-please patch heading" >&2
    exit 1
  fi
  if (main "9.9.9" "$tmp") >/dev/null 2>&1; then
    echo "self-check FAILED: a missing section passes" >&2
    exit 1
  fi
  echo "self-check OK"
}

main() {
  if [ "${1:-}" = "--self-check" ]; then
    self_check
    exit 0
  fi
  if [ $# -lt 1 ]; then
    echo "usage: changelog-extract.sh <version> [changelog-path]" >&2
    exit 2
  fi
  local version="$1"
  local file="${2:-CHANGELOG.md}"
  local body
  body="$(extract "$version" "$file")"
  # Strip leading and trailing blank lines (portable: no GNU `tac`).
  body="$(printf '%s\n' "$body" | awk '
    NF && !started { started = 1 }
    started { buf[++n] = $0 }
    END {
      while (n > 0 && buf[n] ~ /^[[:space:]]*$/) n--
      for (i = 1; i <= n; i++) print buf[i]
    }
  ')"
  if [ -z "$body" ]; then
    echo "no changelog section found for version $version in $file" >&2
    exit 1
  fi
  printf '%s\n' "$body"
}

main "$@"
