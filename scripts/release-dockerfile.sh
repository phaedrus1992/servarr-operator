#!/usr/bin/env bash
# Usage: scripts/release-dockerfile.sh [DOCKERFILE]
#
# Print the Dockerfile of the released image. The release job builds it from binaries that
# it already has. The base image, the user and the entry point come from the root
# Dockerfile, which the smoke test builds, so that both images stay the same (#1081).
set -euo pipefail

source_file="${1:-$(dirname "${BASH_SOURCE[0]}")/../Dockerfile}"
if [[ ! -r "$source_file" ]]; then
  printf 'Cannot read %s: give the path of a readable Dockerfile.\n' "$source_file" >&2
  exit 1
fi

# Print the only line of the source file that matches the pattern.
only_line() {
  local lines status=0
  lines="$(grep -E "$1" "$source_file")" || status=$?
  if ((status > 1)); then
    printf 'Cannot read %s: grep failed. Give the path of a Dockerfile.\n' "$source_file" >&2
    return 1
  fi
  if [[ -z "$lines" || "$lines" == *$'\n'* ]]; then
    printf 'Cannot use %s: keep exactly one line that matches "%s".\n' "$source_file" "$1" >&2
    return 1
  fi
  printf '%s\n' "$lines"
}

base="$(only_line '^FROM gcr\.io/distroless/')"
user="$(only_line '^USER ')"
entrypoint="$(only_line '^ENTRYPOINT ')"

printf '%s\n' "$base" 'ARG TARGETARCH' \
  "COPY servarr-operator-\${TARGETARCH} /servarr-operator" "$user" "$entrypoint"
