#!/bin/sh
# Runs from custom-cont-init.d, after the image has written its own values to settings.json.
# It applies the settings of the user again (#917), and then the admin credentials.
set -e
# The temp file holds the settings with the rpc-password hash, so it is owner-only and
# removed on every exit path (#848).
umask 077
SETTINGS_FILE="/config/settings.json"
USER_FILE="/run/servarr/settings-user.json"
TMP=""
cleanup() {
  rm -f "$TMP"
}
trap cleanup EXIT

# A partial credential mount is a broken projection, not a reason to stay silent.
if [ -f /run/secrets/admin/username ] && [ ! -f /run/secrets/admin/password ]; then
  echo "[transmission-auth] Error: username is mounted but password is not. Mount both files, or neither." >&2
  exit 1
fi
if [ ! -f /run/secrets/admin/username ] && [ -f /run/secrets/admin/password ]; then
  echo "[transmission-auth] Error: password is mounted but username is not. Mount both files, or neither." >&2
  exit 1
fi

if [ ! -f "$SETTINGS_FILE" ]; then
  echo "[transmission-auth] settings.json not found, skipping"
  exit 0
fi

has_credentials=false
if [ -f /run/secrets/admin/username ] && [ -f /run/secrets/admin/password ]; then
  has_credentials=true
  echo "[transmission-auth] $(date -u +%FT%TZ) Setting admin credentials..."
  TMP=$(mktemp)
  # --rawfile keeps the values out of the argument list. The password file holds the
  # operator-derived salted hash, not the plaintext (#848).
  if jq \
    --rawfile user /run/secrets/admin/username \
    --rawfile pass /run/secrets/admin/password \
    '.["rpc-authentication-required"] = true | .["rpc-username"] = ($user | rtrimstr("\n")) | .["rpc-password"] = ($pass | rtrimstr("\n"))' \
    "$SETTINGS_FILE" >"$TMP" 2>/dev/null; then
    cp "$TMP" "$SETTINGS_FILE"
    echo "[transmission-auth] $(date -u +%FT%TZ) Admin credentials set successfully."
  else
    echo "[transmission-auth] Could not apply the admin credentials to settings.json" >&2
    exit 1
  fi
  rm -f "$TMP"
else
  echo "[transmission-auth] No admin credentials mounted"
fi

if [ -f "$USER_FILE" ]; then
  TMP=$(mktemp)
  # The mounted credentials win over the same keys in the user file. jq can quote the
  # operands in its error, and this file holds the hash, so its message is not shown.
  if jq -s --argjson creds "$has_credentials" \
    '.[0] * (.[1] | if $creds then del(."rpc-authentication-required", ."rpc-username", ."rpc-password") else . end)' \
    "$SETTINGS_FILE" "$USER_FILE" >"$TMP" 2>/dev/null; then
    cp "$TMP" "$SETTINGS_FILE"
    echo "[transmission-auth] Applied the settings from the ServarrApp again."
  else
    echo "[transmission-auth] Could not apply the settings from the ServarrApp. The daemon starts without them." >&2
    exit 1
  fi
fi
