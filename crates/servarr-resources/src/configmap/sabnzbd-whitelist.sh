#!/bin/sh
# SABnzbd answers 403 to a Host name that is not in host_whitelist (#1172).
# The first argument is the list of names to add. A name that is in the file stays.
set -eu
INI_FILE=/config/sabnzbd.ini
WANTED=$1
export WANTED

if [ ! -f "$INI_FILE" ]; then
  printf '[misc]\nhost_whitelist = %s, \n' "$WANTED" >"$INI_FILE"
  echo "sabnzbd-whitelist: wrote $INI_FILE"
  exit 0
fi

TMP=$(mktemp "$INI_FILE.XXXXXX")
trap 'rm -f "$TMP"' EXIT
trap 'exit 1' HUP INT TERM
# The copy takes the mode and the owner of the file.
cp -p "$INI_FILE" "$TMP"
awk '
  function merged(old, list, seen, n, i, name, out) {
    n = split(old "," ENVIRON["WANTED"], list, ",")
    for (i = 1; i <= n; i++) {
      name = list[i]
      gsub(/^[ \t]+|[ \t\r]+$/, "", name)
      if (name != "" && !(name in seen)) {
        seen[name] = 1
        out = out name ", "
      }
    }
    return out
  }
  /^\[/ {
    if (misc && !done) {
      print "host_whitelist = " merged("")
      done = 1
    }
    misc = ($0 ~ /^\[misc\]/)
  }
  misc && /^host_whitelist *=/ {
    sub(/^[^=]*=/, "")
    print "host_whitelist = " merged($0)
    done = 1
    next
  }
  { print }
  END {
    if (!done) {
      if (!misc) print "[misc]"
      print "host_whitelist = " merged("")
    }
  }
' "$INI_FILE" >"$TMP"
if cmp -s "$TMP" "$INI_FILE"; then
  exit 0
fi
mv "$TMP" "$INI_FILE"
echo "sabnzbd-whitelist: updated $INI_FILE"
