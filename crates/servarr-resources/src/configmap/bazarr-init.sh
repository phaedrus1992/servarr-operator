#!/bin/sh
# Bazarr reads its API key from auth.apikey, and makes a random one when it is absent (#1152).
set -eu
CONFIG=/config/config/config.yaml
# The file holds the API key and the password hash of Bazarr.
umask 077

: "${BAZARR_API_KEY:?bazarr-init: BAZARR_API_KEY is empty. Check the api-key Secret of the app}"

# The key goes into YAML as plain text, so another character can change the file.
case "$BAZARR_API_KEY" in
  *[!A-Za-z0-9_-]*)
    echo "bazarr-init: BAZARR_API_KEY may hold only letters, digits, - and _" >&2
    exit 1
    ;;
esac

mkdir -p "$(dirname "$CONFIG")"
TMP=$(mktemp "$CONFIG.XXXXXX")
trap 'rm -f "$TMP"' EXIT

if [ ! -s "$CONFIG" ]; then
  cat >"$TMP" <<BAZARR_EOF
auth:
  apikey: ${BAZARR_API_KEY}
  type: noauth
  username:
  password:
BAZARR_EOF
  mv "$TMP" "$CONFIG"
  echo "bazarr-init: wrote $CONFIG"
  exit 0
fi

# An existing file keeps every other value. Only the API key of the operator is set in it.
# The copy takes the mode and the owner of the file.
cp -p "$CONFIG" "$TMP"
# The key reaches awk through the environment, which keeps it out of the argument list.
awk '
  /^auth:/ { print "auth:"; print "  apikey: " ENVIRON["BAZARR_API_KEY"]; inside = 1; found = 1; next }
  inside && /^ +apikey:/ { next }
  /^[^ #]/ { inside = 0 }
  { print }
  END { if (!found) print "auth:\n  apikey: " ENVIRON["BAZARR_API_KEY"] }
' "$CONFIG" >"$TMP"
if cmp -s "$TMP" "$CONFIG"; then
  exit 0
fi
# A rename replaces the file in one step, so a stopped container leaves no cut file.
mv "$TMP" "$CONFIG"
echo "bazarr-init: set the API key in $CONFIG"
