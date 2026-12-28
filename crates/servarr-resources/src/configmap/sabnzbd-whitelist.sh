#!/bin/sh
# SABnzbd answers 403 to a Host name that is not in host_whitelist (#1172).
# The first argument is the list of names to add. A name that the user added stays. A name
# that the last run added, and that is not in the argument, goes.
set -eu
INI_FILE=/config/sabnzbd.ini
WANTED=${1:?sabnzbd-whitelist: give the list of host names as the first argument}
# The names that the last run added.
STATE="$(dirname "$INI_FILE")/.operator-host-whitelist"
OLD=""
if [ -f "$STATE" ]; then
  OLD=$(cat "$STATE")
fi
export WANTED OLD

# The file holds the API key and the password of SABnzbd.
umask 077
if [ ! -f "$INI_FILE" ]; then
  printf '[misc]\n' >"$INI_FILE"
fi

TMP=$(mktemp "$INI_FILE.XXXXXX")
trap 'rm -f "$TMP"' EXIT
trap 'exit 1' HUP INT TERM
# The copy takes the mode and the owner of the file.
cp -p "$INI_FILE" "$TMP"
awk '
  function trimmed(name) {
    gsub(/^[ \t]+|[ \t\r]+$/, "", name)
    return name
  }
  function merged(old, list, seen, gone, wanted, n, i, name, out) {
    n = split(ENVIRON["WANTED"], list, ",")
    for (i = 1; i <= n; i++) wanted[trimmed(list[i])] = 1
    n = split(ENVIRON["OLD"], list, ",")
    for (i = 1; i <= n; i++) {
      name = trimmed(list[i])
      if (!(name in wanted)) gone[name] = 1
    }
    n = split(old "," ENVIRON["WANTED"], list, ",")
    for (i = 1; i <= n; i++) {
      name = trimmed(list[i])
      if (name != "" && !(name in gone) && !(name in seen)) {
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
  rm -f "$TMP"
else
  mv "$TMP" "$INI_FILE"
  echo "sabnzbd-whitelist: updated $INI_FILE"
fi
printf '%s\n' "$WANTED" >"$STATE"
