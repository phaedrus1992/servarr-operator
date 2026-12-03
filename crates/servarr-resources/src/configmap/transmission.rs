//! Default Transmission `settings.json` written by the init container (#834).

/// Default Transmission settings written by the init container.
///
/// The RPC IP whitelist is off. A whitelisted client is exempt from the RPC credentials,
/// so leaving it on would exempt localhost and the LAN from authentication. A user can
/// enable it through `settings`.
pub(super) fn default_transmission_settings() -> String {
    #[expect(
        clippy::unwrap_used,
        reason = "serde_json::json! literal is always serializable"
    )]
    serde_json::to_string_pretty(&serde_json::json!({
        "download-dir": "/downloads/complete",
        "incomplete-dir": "/downloads/incomplete",
        "incomplete-dir-enabled": true,
        "dht-enabled": true,
        "pex-enabled": true,
        "lpd-enabled": false,
        "encryption": 1,
        "speed-limit-down-enabled": false,
        "speed-limit-up-enabled": false,
        "ratio-limit-enabled": false,
        "download-queue-enabled": true,
        "download-queue-size": 5,
        "seed-queue-enabled": true,
        "seed-queue-size": 10,
        "rpc-host-whitelist-enabled": false,
        "rpc-whitelist-enabled": false,
        "rpc-whitelist": "127.0.0.1,::1,10.*,172.*,192.168.*",
        "cache-size-mb": 4,
        "umask": "002",
        "rename-partial-files": true,
        "start-added-torrents": true,
    }))
    .unwrap()
}

/// Build the init script that merges settings and credentials into `settings.json` (#834, #848).
pub(super) fn apply_settings_script(uid: i64, gid: i64) -> String {
    format!(
        r#"#!/bin/sh
set -e
# Temp files hold credential-derived JSON, so they must be owner-only and cleaned on
# every exit path, including a failed jq or copy (#848).
umask 077
SETTINGS_FILE="/config/settings.json"
OVERRIDE_FILE="/scripts/settings-override.json"
AUTH_FILE=""
TMP=""
cleanup() {{
  rm -f "$AUTH_FILE" "$TMP"
}}
trap cleanup EXIT

# Install jq if not present
if ! command -v jq >/dev/null 2>&1; then
  echo "Installing jq..."
  apk add --no-cache jq >/dev/null || {{ echo "Cannot install jq: apk add failed. Check that the pod can reach the Alpine package mirror." >&2; exit 1; }}
fi

# If settings.json doesn't exist, create a minimal one.
# /config may be world-writable on first boot (before linuxserver /init runs).
if [ ! -f "$SETTINGS_FILE" ]; then
  echo "Creating initial settings.json..."
  echo '{{}}' > "$SETTINGS_FILE"
fi

# Build optional admin credentials overlay.
# Mounted at /run/secrets/admin/ when adminCredentials is set on the ServarrApp.
# Injecting here (init container) avoids the race between init-envfile and
# init-transmission-config that occurs when using the FILE__ env var mechanism.
AUTH_FILE=$(mktemp)
echo '{{}}' > "$AUTH_FILE"
if [ -f /run/secrets/admin/username ] || [ -f /run/secrets/admin/password ]; then
  if [ ! -f /run/secrets/admin/username ] || [ ! -f /run/secrets/admin/password ]; then
    echo "Warning: only one admin credential file is mounted, so authentication is not configured" >&2
  fi
fi
if [ -f /run/secrets/admin/username ] && [ -f /run/secrets/admin/password ]; then
  echo "Injecting admin credentials into settings..."
  # --rawfile keeps the values out of the argument list. The password file holds the
  # operator-derived salted hash, not the plaintext (#848). A single trailing newline is
  # stripped explicitly, because shell command substitution used to do that implicitly.
  jq -n \
    --rawfile user /run/secrets/admin/username \
    --rawfile pass /run/secrets/admin/password \
    '{{"rpc-authentication-required": true, "rpc-username": ($user | rtrimstr("\n")), "rpc-password": ($pass | rtrimstr("\n"))}}' \
    > "$AUTH_FILE"
fi

# Merge override settings and auth credentials into existing settings.
# Write to /tmp first so we never touch a stale /config/*.tmp owned by a
# different uid, then copy back to settings.json (owner-writable).
echo "Applying settings overrides..."
TMP=$(mktemp)
if jq_err=$(jq -s '.[0] * .[1] * .[2]' "$SETTINGS_FILE" "$OVERRIDE_FILE" "$AUTH_FILE" > "$TMP" 2>&1); then
    cp "$TMP" "$SETTINGS_FILE" 2>/dev/null \
        || echo "Warning: could not write settings.json (check file ownership on adopted PVC)"
else
    echo "Warning: settings merge failed: $jq_err" >&2
    echo "Warning: check settings.json ownership on an adopted PVC, and that settings-override.json is valid JSON"
fi
rm -f "$TMP" "$AUTH_FILE"

# Fix ownership (best-effort: may not be possible on adopted PVCs owned by a different uid)
# Mode 660 keeps the group bit set. LSIO init runs as root without CAP_DAC_OVERRIDE, so it
# reads this file through the pod fsGroup (#834).
if ! chown_err=$(chown {uid}:{gid} "$SETTINGS_FILE" 2>&1); then
    echo "Warning: could not chown settings.json to {uid}:{gid} (continuing): $chown_err"
fi
if ! chmod_err=$(chmod 660 "$SETTINGS_FILE" 2>&1); then
    echo "Warning: could not chmod settings.json to 660 (continuing): $chmod_err"
fi

echo "Settings applied; see any warnings above."
"#
    )
}
