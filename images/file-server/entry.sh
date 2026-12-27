#!/usr/bin/env bash
# Make each group of SSH_USERS one time, then run the start script of the base image.
# The base script makes one group for each user, and stops when two users share a
# group ID or use one that the image has.
set -euo pipefail

# Name the command, and the user when one is at work.
trap 'echo "entry.sh: failed: $BASH_COMMAND (SSH_USERS entry: ${entry:-none})" >&2' ERR

# The SFTP chroot has no /proc, so sshd closes each possible descriptor one by one. A node can
# allow a billion of them, and the session then spins until the client leaves (#1155).
max_files=65536
current_files="$(ulimit -n)"
if [[ "$current_files" == unlimited ]] || ((current_files > max_files)); then
  ulimit -n "$max_files"
fi

# A user with no mounted folder still needs a folder, and ChrootDirectory needs one
# that only root can write.
mkdir -p /srv/users
chmod 0755 /srv/users

IFS=',' read -ra entries <<<"${SSH_USERS:-}"
for entry in "${entries[@]}"; do
  IFS=':' read -ra fields <<<"$entry"
  name="${fields[0]:-}"
  if [[ -n "$name" ]]; then
    mkdir -p "/srv/users/$name"
    chown root:root "/srv/users/$name"
    chmod 0755 "/srv/users/$name"
  fi
  gid="${fields[2]:-}"
  if [[ -n "$gid" ]] && ! getent group "$gid" >/dev/null; then
    groupadd -g "$gid" "g$gid"
  fi
done
trap - ERR

# With SSH_GROUPS set, the base script makes no group for a user. The root group exists.
export SSH_GROUPS=root:0
exec /entry.sh "$@"
