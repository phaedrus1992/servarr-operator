#!/usr/bin/env bash
#
# Tests for scripts/unload-transmission-apparmor.sh against a fake securityfs folder.
#
# Usage: scripts/unload-transmission-apparmor_test.sh
#
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
UNDER_TEST="$SCRIPT_DIR/unload-transmission-apparmor.sh"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT
fail_count=0

# A fake `sudo`. A write to `.remove` deletes that profile from the list, as the kernel does.
cat >"$WORK_DIR/kernel" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ "$1" == tee ]]; then
  name=$(cat)
  list="$(dirname "$2")/profiles"
  grep -v "^${name} (" "$list" >"$list.new" || true
  mv "$list.new" "$list"
else
  exec "$@"
fi
EOF
# A fake `sudo` that ignores the removal.
cat >"$WORK_DIR/stuck" <<'EOF'
#!/usr/bin/env bash
if [[ "$1" == tee ]]; then cat >/dev/null; else exec "$@"; fi
EOF
printf '#!/usr/bin/env bash\nexit 1\n' >"$WORK_DIR/refused"
chmod +x "$WORK_DIR/kernel" "$WORK_DIR/stuck" "$WORK_DIR/refused"

# expect <name> <want-status> <sudo> <profile list or -> [args...]
expect() {
  local name=$1 want=$2 sudo_cmd=$3 list=$4 got=0
  shift 4
  local dir="$WORK_DIR/$name"
  mkdir -p "$dir"
  [[ "$list" == - ]] || printf '%s\n' "$list" >"$dir/profiles"
  APPARMOR_DIR="$dir" SUDO="$WORK_DIR/$sudo_cmd" bash "$UNDER_TEST" "$@" >/dev/null 2>&1 || got=$?
  if [[ $got -eq $want ]]; then
    echo "ok   $name"
  else
    echo "FAIL $name: exit $got, want $want"
    fail_count=$((fail_count + 1))
  fi
}

expect no-apparmor 0 kernel -
expect no-profile 0 kernel "docker-default (enforce)"
expect removes-profile 0 kernel "transmission-daemon (enforce)"
expect profile-stays 1 stuck "transmission-daemon (enforce)"
expect check-only 1 kernel "transmission-daemon (enforce)" --check
expect sudo-refused 1 refused "transmission-daemon (enforce)" --check
# Another profile with the word stays loaded, so there is nothing to do.
expect other-profile 0 stuck "transmission-gtk (enforce)"
expect unknown-argument 2 kernel "transmission-daemon (enforce)" --chek
grep -q "^transmission-daemon " "$WORK_DIR/unknown-argument/profiles" || {
  echo "FAIL unknown-argument changed the profile list"
  fail_count=$((fail_count + 1))
}

[[ $fail_count -eq 0 ]]
