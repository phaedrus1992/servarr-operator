//! The Transmission ConfigMap: the default `settings.json` and the init scripts (#834, #848).

use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::{AppConfig, AppType, DEFAULT_GID, DEFAULT_UID, ServarrApp};
use std::collections::BTreeMap;
use tracing::warn;

use crate::common;

/// Default Transmission settings written by the init container.
///
/// The RPC IP whitelist is on, because it is the only access restriction of an app with no
/// `adminCredentials`. The init scripts turn it off when credentials are mounted (#891).
fn default_transmission_settings() -> String {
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
        "rpc-whitelist-enabled": true,
        "rpc-whitelist": "127.0.0.1,::1,10.*,172.*,192.168.*",
        "cache-size-mb": 4,
        "umask": "002",
        "rename-partial-files": true,
        "start-added-torrents": true,
    }))
    .unwrap()
}

/// Build the init script that merges settings and credentials into `settings.json` (#834, #848).
fn apply_settings_script(uid: i64, gid: i64, user_set_whitelist: bool) -> String {
    // A whitelisted client skips the RPC credentials, so credentials turn the whitelist off.
    let whitelist = if user_set_whitelist {
        ""
    } else {
        r#", "rpc-whitelist-enabled": false"#
    };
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
# A partial credential mount is a broken projection, not a reason to serve RPC without auth.
if [ -f /run/secrets/admin/username ] && [ ! -f /run/secrets/admin/password ]; then
  echo "Error: /run/secrets/admin/username is mounted but /run/secrets/admin/password is not. Mount both files, or neither." >&2
  exit 1
fi
if [ ! -f /run/secrets/admin/username ] && [ -f /run/secrets/admin/password ]; then
  echo "Error: /run/secrets/admin/password is mounted but /run/secrets/admin/username is not. Mount both files, or neither." >&2
  exit 1
fi
if [ -f /run/secrets/admin/username ] && [ -f /run/secrets/admin/password ]; then
  echo "Injecting admin credentials into settings..."
  # --rawfile keeps the values out of the argument list. The password file holds the
  # operator-derived salted hash, not the plaintext (#848). A single trailing newline is
  # stripped explicitly, because shell command substitution used to do that implicitly.
  jq -n \
    --rawfile user /run/secrets/admin/username \
    --rawfile pass /run/secrets/admin/password \
    '{{"rpc-authentication-required": true, "rpc-username": ($user | rtrimstr("\n")), "rpc-password": ($pass | rtrimstr("\n")){whitelist}}}' \
    > "$AUTH_FILE"
fi

# Merge override settings and auth credentials into existing settings.
# Write to /tmp first so we never touch a stale /config/*.tmp owned by a
# different uid, then copy back to settings.json (owner-writable).
echo "Applying settings overrides..."
TMP=$(mktemp)
# jq quotes the operands in its error text, and one operand holds the rpc-password hash, so
# the cause is determined here instead of echoing jq's message (#848).
cause=""
if ! jq empty "$OVERRIDE_FILE" >/dev/null 2>&1; then
  cause="settings-override.json is not valid JSON"
elif ! jq empty "$SETTINGS_FILE" >/dev/null 2>&1; then
  cause="settings.json is not readable JSON (check file ownership on an adopted PVC)"
fi
if [ -z "$cause" ] && jq -s '.[0] * .[1] * .[2]' "$SETTINGS_FILE" "$OVERRIDE_FILE" "$AUTH_FILE" > "$TMP" 2>/dev/null; then
    cp "$TMP" "$SETTINGS_FILE" 2>/dev/null \
        || echo "Warning: could not write settings.json (check file ownership on adopted PVC)"
else
    echo "Warning: settings merge failed: ${{cause:-a settings file is not a JSON object}}" >&2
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

/// Build the ConfigMap that holds the Transmission settings and init scripts.
pub(super) fn build_transmission(app: &ServarrApp) -> Option<ConfigMap> {
    if !matches!(app.spec.app, AppType::Transmission) {
        return None;
    }

    let uid = app.spec.uid.unwrap_or(DEFAULT_UID);
    let gid = app.spec.gid.unwrap_or(DEFAULT_GID);

    let settings_json = if let Some(AppConfig::Transmission(ref tc)) = app.spec.app_config {
        if tc.settings.is_null() {
            default_transmission_settings()
        } else {
            serde_json::to_string_pretty(&tc.settings).unwrap_or_else(|e| {
                warn!(error = %e, "failed to serialize Transmission settings; ConfigMap will have empty settings");
                String::new()
            })
        }
    } else {
        default_transmission_settings()
    };

    let user_set_whitelist = matches!(
        app.spec.app_config,
        Some(AppConfig::Transmission(ref tc)) if tc.settings.get("rpc-whitelist-enabled").is_some()
    );
    let apply_script = apply_settings_script(uid, gid, user_set_whitelist);
    let auth_whitelist = if user_set_whitelist {
        ""
    } else {
        r#" | .["rpc-whitelist-enabled"] = false"#
    };

    // Custom cont-init.d script that runs AFTER init-transmission-config.
    // Dependency chain: init-transmission-config → init-config-end → init-mods
    //   → init-mods-package-install → init-mods-end → init-custom-files
    // So this script is guaranteed to execute after init-transmission-config has
    // already written rpc-authentication-required (which may be false if USER/PASS
    // were not yet in the s6 container env due to the init-envfile race).
    //
    // This script re-applies auth settings from the mounted secret, winning the race.
    let auth_script = r#"#!/bin/sh
set -e
# The temp file holds the settings with the rpc-password hash, so it is owner-only and
# removed on every exit path (#848).
umask 077
SETTINGS_FILE="/config/settings.json"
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
if [ ! -f /run/secrets/admin/username ] || [ ! -f /run/secrets/admin/password ]; then
  echo "[transmission-auth] No admin credentials mounted, skipping"
  exit 0
fi

if [ ! -f "$SETTINGS_FILE" ]; then
  echo "[transmission-auth] settings.json not found, skipping"
  exit 0
fi

echo "[transmission-auth] Setting admin credentials..."
TMP=$(mktemp)
# --rawfile keeps the values out of the argument list. The password file holds the
# operator-derived salted hash, not the plaintext (#848). jq can quote the operands in
# its error, and this file holds the hash, so its message is not shown: the else branch
# names the failure instead.
if jq \
  --rawfile user /run/secrets/admin/username \
  --rawfile pass /run/secrets/admin/password \
  '.["rpc-authentication-required"] = true | .["rpc-username"] = ($user | rtrimstr("\n")) | .["rpc-password"] = ($pass | rtrimstr("\n"))__WHITELIST__' \
  "$SETTINGS_FILE" > "$TMP" 2>/dev/null; then
  cp "$TMP" "$SETTINGS_FILE"
  echo "[transmission-auth] Admin credentials set successfully."
else
  echo "[transmission-auth] Could not apply the admin credentials to settings.json" >&2
  exit 1
fi
"#;

    let mut data = BTreeMap::new();
    data.insert("settings-override.json".into(), settings_json);
    data.insert("apply-settings.sh".into(), apply_script);
    data.insert(
        "99-transmission-auth.sh".into(),
        auth_script.replace("__WHITELIST__", auth_whitelist),
    );

    Some(ConfigMap {
        metadata: ObjectMeta {
            name: Some(common::app_name(app)),
            namespace: Some(common::app_namespace(app)),
            labels: Some(common::labels(app)),
            owner_references: Some(vec![common::owner_reference(app)]),
            ..Default::default()
        },
        data: Some(data),
        ..Default::default()
    })
}
