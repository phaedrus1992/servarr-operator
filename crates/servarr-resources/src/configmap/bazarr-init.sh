#!/bin/sh
# Bazarr reads its API key from auth.apikey, and makes a random one when it is absent (#1152).
set -eu
CONFIG=/config/config/config.yaml

if [ ! -f "$CONFIG" ]; then
  mkdir -p "$(dirname "$CONFIG")"
  cat >"$CONFIG" <<BAZARR_EOF
auth:
  apikey: ${BAZARR_API_KEY}
  type: ${BAZARR_AUTH_TYPE:-noauth}
  username: ${BAZARR_USERNAME:-}
  password: ${BAZARR_PASSWORD_MD5:-}
BAZARR_EOF
  echo "bazarr-init: wrote $CONFIG"
  exit 0
fi

# An existing file keeps every other value. Only the API key of the operator is set in it.
umask 077
TMP="$CONFIG.operator"
trap 'rm -f "$TMP"' EXIT
# The key reaches awk through the environment, which keeps it out of the argument list.
awk '
  /^auth:/ { print; print "  apikey: " ENVIRON["BAZARR_API_KEY"]; inside = 1; found = 1; next }
  inside && /^  apikey:/ { next }
  /^[^ ]/ { inside = 0 }
  { print }
  END { if (!found) print "auth:\n  apikey: " ENVIRON["BAZARR_API_KEY"] }
' "$CONFIG" >"$TMP"
# Write through the file, so it keeps its owner and mode.
cat "$TMP" >"$CONFIG"
echo "bazarr-init: set the API key in $CONFIG"
