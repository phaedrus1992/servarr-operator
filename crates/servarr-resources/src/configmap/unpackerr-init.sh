#!/bin/sh
# Write unpackerr.conf on the first start. A file that is there stays as it is.
# The operator appends one block for each *arr app, and the end of the script.
set -eu
# The character classes below mean ASCII.
export LC_ALL=C
CONFIG=/config/unpackerr.conf
NL='
'
CR=$(printf '\r')

# Print the value of the variable $1 as a TOML string. $2 is the value.
toml_string() {
  # A Secret that is made from a file often ends with a line break.
  value=${2%"${2##*[!"$NL$CR"]}"}
  case "$value" in
  *[[:cntrl:]]*)
    echo "unpackerr-init: $1 holds a control character. Correct the Secret or the url" >&2
    return 1
    ;;
  esac
  if [ -z "$value" ]; then
    echo "unpackerr-init: $1 is empty. Correct the Secret or the url" >&2
    return 1
  fi
  # An assignment keeps the status of sed, so a failed sed stops the script.
  escaped=$(printf '%s' "$value" | sed 's/\\/\\\\/g; s/"/\\"/g') || return 1
  printf '"%s"' "$escaped"
}

if [ -f "$CONFIG" ]; then
  echo "unpackerr-init: config already exists, skipping"
  exit 0
fi
mkdir -p "$(dirname "$CONFIG")"
# A start that fails leaves no unpackerr.conf, so the next start writes it.
TMP=$(mktemp "$CONFIG.XXXXXX")
trap 'rm -f "$TMP"' EXIT
trap 'exit 1' HUP INT TERM
# The app can run as another user than this container, and mktemp makes a private file.
chmod 644 "$TMP"
cat >"$TMP" <<UNPACKERR_EOF
[webserver]
  metrics = true
UNPACKERR_EOF
