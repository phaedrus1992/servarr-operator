#!/usr/bin/env bash
# Make the folder of each user in SSH_USERS. A user with no mounted folder
# still needs it, and ChrootDirectory needs a folder that only root can write.
set -euo pipefail

mkdir -p /srv/users
chmod 0755 /srv/users

IFS=',' read -ra entries <<<"${SSH_USERS:-}"
for entry in "${entries[@]}"; do
  name="${entry%%:*}"
  if [[ -n "$name" ]]; then
    mkdir -p "/srv/users/$name"
    chown root:root "/srv/users/$name"
    chmod 0755 "/srv/users/$name"
  fi
done
