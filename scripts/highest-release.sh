#!/usr/bin/env bash
# Prints the highest release, or nothing when there is none.
#
# Usage:
#   highest-release.sh tag                the highest vX.Y.Z tag of this clone
#   highest-release.sh tag-below <major>  the highest tag with a lower major
#   highest-release.sh branch             the highest release/N.x branch of origin
set -euo pipefail

tags() {
  local all
  # A command substitution does not inherit errexit.
  all="$(git tag -l)" || return 1
  awk '/^v[0-9]+\.[0-9]+\.[0-9]+$/' <<<"$all" | sort -t. -k1.2,1n -k2,2n -k3,3n
}

case "${1:-}" in
tag)
  list="$(tags)"
  awk 'NF { last = $0 } END { if (last != "") print last }' <<<"$list"
  ;;
tag-below)
  if [[ ! "${2:-}" =~ ^[0-9]+$ ]]; then
    echo "highest-release: tag-below needs a major number, got \"${2:-}\"" >&2
    exit 2
  fi
  list="$(tags)"
  awk -F. -v major="$2" 'substr($1, 2) + 0 < major + 0 { last = $0 }
    END { if (last != "") print last }' <<<"$list"
  ;;
branch)
  heads="$(git ls-remote --heads origin 'release/*.x')"
  list="$(awk '{ sub("^refs/heads/", "", $2) } $2 ~ /^release\/[0-9]+\.x$/ { print $2 }' <<<"$heads")"
  sort -t/ -k2,2n <<<"$list" | awk 'NF { last = $0 } END { if (last != "") print last }'
  ;;
*)
  echo "usage: highest-release.sh tag | tag-below <major> | branch" >&2
  exit 2
  ;;
esac
