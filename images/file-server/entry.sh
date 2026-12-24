#!/usr/bin/env bash
# Make each group of SSH_USERS one time, then run the start script of the base image.
# The base script makes one group for each user, and stops when two users share a
# group ID or use one that the image has.
set -euo pipefail

IFS=',' read -ra entries <<<"${SSH_USERS:-}"
for entry in "${entries[@]}"; do
  IFS=':' read -ra fields <<<"$entry"
  gid="${fields[2]:-}"
  if [[ -n "$gid" ]] && ! getent group "$gid" >/dev/null; then
    groupadd -g "$gid" "g$gid"
  fi
done

# With SSH_GROUPS set, the base script makes no group for a user. The root group exists.
export SSH_GROUPS=root:0
exec /entry.sh "$@"
