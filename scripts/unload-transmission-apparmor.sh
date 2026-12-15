#!/usr/bin/env bash
#
# Remove the host AppArmor profile of transmission-daemon before the smoke test.
#
# A host profile with that name also applies to the daemon in the container. It denies the
# read of settings.json, so the smoke test would measure the host and not the operator.
#
# Usage: scripts/unload-transmission-apparmor.sh [--check]
#   --check  report a loaded profile and fail, but change nothing
#
# Only the profiles named transmission-daemon are touched.
#
set -euo pipefail

APPARMOR_DIR="${APPARMOR_DIR:-/sys/kernel/security/apparmor}"
SUDO="${SUDO-sudo}"

# Run a command through SUDO. An empty SUDO runs it directly.
as_root() {
  if [[ -n "$SUDO" ]]; then
    "$SUDO" "$@"
  else
    "$@"
  fi
}

# Print the names of the loaded transmission profiles. The list is readable by root only.
loaded_profiles() {
  local all
  # errexit is off inside $(...), so a failed read is checked here.
  all=$(as_root cat "$APPARMOR_DIR/profiles") || {
    echo "ERROR: cannot read $APPARMOR_DIR/profiles. Run with sudo access." >&2
    return 1
  }
  # Exact names, so that another profile with this word stays loaded.
  printf '%s\n' "$all" |
    sed -n -E 's#^(transmission-daemon|/usr/bin/transmission-daemon) \(.*\)$#\1#p'
}

main() {
  local mode=${1:-} names name
  case "$mode" in
    '' | --check) ;;
    -h | --help)
      echo "Usage: $0 [--check]"
      return 0
      ;;
    *)
      echo "ERROR: unknown argument: $mode. Usage: $0 [--check]" >&2
      return 2
      ;;
  esac
  if [[ ! -e "$APPARMOR_DIR/profiles" ]]; then
    echo "AppArmor is not enabled on this host"
    return 0
  fi
  names=$(loaded_profiles)
  if [[ -z "$names" ]]; then
    echo "no transmission AppArmor profile is loaded"
    return 0
  fi
  if [[ "$mode" == "--check" ]]; then
    echo "ERROR: these AppArmor profiles change the smoke test result: ${names}" >&2
    echo "  Run scripts/unload-transmission-apparmor.sh, then run the smoke test again." >&2
    return 1
  fi
  while IFS= read -r name; do
    echo "unloading AppArmor profile ${name}"
    printf '%s' "$name" | as_root tee "$APPARMOR_DIR/.remove" >/dev/null
  done <<<"$names"
  names=$(loaded_profiles)
  if [[ -n "$names" ]]; then
    echo "ERROR: AppArmor profiles are still loaded: ${names}" >&2
    return 1
  fi
}

main "$@"
