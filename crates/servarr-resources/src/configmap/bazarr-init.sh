#!/bin/sh
# Bazarr reads its API key from auth.apikey, and makes a random one when it is absent (#1152).
set -eu
# The character classes below mean ASCII.
export LC_ALL=C
CONFIG=/config/config/config.yaml
# The file holds the API key and the password hash of Bazarr.
umask 077

: "${BAZARR_API_KEY:?bazarr-init: BAZARR_API_KEY is empty. Check the api-key Secret of the app}"

# A Secret that is made from a file often ends with a line break.
NL='
'
CR=$(printf '\r')
BAZARR_API_KEY=${BAZARR_API_KEY%"${BAZARR_API_KEY##*[!"$NL$CR"]}"}

# The operator sends the key in an HTTP header, which holds visible ASCII only.
SECRET="Secret ${BAZARR_API_KEY_SECRET:-<app>-api-key}"
if [ -z "$BAZARR_API_KEY" ]; then
  echo "bazarr-init: api-key in $SECRET holds only line breaks" >&2
  exit 1
fi
case "$BAZARR_API_KEY" in
*[![:graph:]]*)
  echo "bazarr-init: api-key in $SECRET must hold visible ASCII characters, with no space" >&2
  exit 1
  ;;
esac
# A single-quoted YAML scalar keeps each character, and writes a quote as two.
BAZARR_API_KEY_ESCAPED=$(printf '%s' "$BAZARR_API_KEY" | sed "s/'/''/g")
export BAZARR_API_KEY_ESCAPED

mkdir -p "$(dirname "$CONFIG")"
TMP=$(mktemp "$CONFIG.XXXXXX")
trap 'rm -f "$TMP"' EXIT
# A signal then leaves through the EXIT trap, so no copy of the key stays.
trap 'exit 1' HUP INT TERM

if [ ! -s "$CONFIG" ]; then
  cat >"$TMP" <<BAZARR_EOF
auth:
  apikey: '${BAZARR_API_KEY_ESCAPED}'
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
  /^auth:/ { print "auth:"; print "  apikey: " "\047" ENVIRON["BAZARR_API_KEY_ESCAPED"] "\047"; inside = 1; found = 1; next }
  inside && /^ +apikey:/ { next }
  /^[^ #]/ { inside = 0 }
  { print }
  END { if (!found) print "auth:\n  apikey: " "\047" ENVIRON["BAZARR_API_KEY_ESCAPED"] "\047" }
' "$CONFIG" >"$TMP"
if cmp -s "$TMP" "$CONFIG"; then
  exit 0
fi
# A rename replaces the file in one step, so a stopped container leaves no cut file.
mv "$TMP" "$CONFIG"
echo "bazarr-init: set the API key in $CONFIG"
