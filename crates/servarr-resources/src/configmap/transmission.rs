//! The Transmission ConfigMap: settings, the apply-settings init script, and the auth script.

use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::{AppConfig, AppType, DEFAULT_GID, DEFAULT_UID, ServarrApp};
use std::collections::BTreeMap;
use tracing::warn;

use crate::common;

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
SETTINGS_FILE="/config/settings.json"
OVERRIDE_FILE="/scripts/settings-override.json"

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
if [ -f /run/secrets/admin/username ] && [ -f /run/secrets/admin/password ]; then
  echo "Injecting admin credentials into settings..."
  CRED_USER=$(cat /run/secrets/admin/username)
  # The password file holds the operator-derived salted hash, not the plaintext (#848).
  CRED_PASS=$(cat /run/secrets/admin/password)
  jq -n \
    --arg user "$CRED_USER" \
    --arg pass "$CRED_PASS" \
    '{{"rpc-authentication-required": true, "rpc-username": $user, "rpc-password": $pass}}' \
    > "$AUTH_FILE"
fi

# Merge override settings and auth credentials into existing settings.
# Build the file under a same-directory temp name and rename it into place, so a reader
# never sees a partial file and the final inode is born with the intended owner and mode.
echo "Applying settings overrides..."
TMP=$(mktemp)
DEST_TMP="$(dirname "$SETTINGS_FILE")/.settings.json.$$"
if jq -s '.[0] * .[1] * .[2]' "$SETTINGS_FILE" "$OVERRIDE_FILE" "$AUTH_FILE" > "$TMP" 2>/dev/null; then
    if cp "$TMP" "$DEST_TMP" 2>/dev/null &&
        chown {uid}:{gid} "$DEST_TMP" 2>/dev/null &&
        chmod 0644 "$DEST_TMP" 2>/dev/null &&
        mv -f "$DEST_TMP" "$SETTINGS_FILE" 2>/dev/null; then
        echo "settings.json replaced atomically"
    else
        rm -f "$DEST_TMP"
        echo "Warning: could not write settings.json (check file ownership on adopted PVC)"
    fi
else
    echo "Warning: could not read settings.json (check file ownership on adopted PVC), skipping merge"
fi
rm -f "$TMP" "$AUTH_FILE"

# Fix ownership (best-effort: may not be possible on adopted PVCs owned by a different uid).
# The daemon may run as a uid this init container did not create. Make the config directory
# traversable and settings.json readable, so the daemon reads what this script wrote. The
# file holds a salted password hash, not plaintext.
if ! chown_err=$(chown {uid}:{gid} "$SETTINGS_FILE" 2>&1); then
    echo "Warning: could not chown settings.json to {uid}:{gid} (continuing): $chown_err"
fi
if ! chmod_err=$(chmod 755 "$(dirname "$SETTINGS_FILE")" 2>&1); then
    echo "Warning: could not chmod the config directory to 755 (continuing): $chmod_err"
fi
if ! chmod_err=$(chmod 644 "$SETTINGS_FILE" 2>&1); then
    echo "Warning: could not chmod settings.json to 644 (continuing): $chmod_err"
fi

echo "Settings applied; see any warnings above."
"#
    )
}

pub(super) fn build(app: &ServarrApp) -> Option<ConfigMap> {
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

    let apply_script = apply_settings_script(uid, gid);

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
SETTINGS_FILE="/config/settings.json"

if [ ! -f /run/secrets/admin/username ] || [ ! -f /run/secrets/admin/password ]; then
  echo "[transmission-auth] No admin credentials mounted, skipping"
  exit 0
fi

if [ ! -f "$SETTINGS_FILE" ]; then
  echo "[transmission-auth] settings.json not found, skipping"
  exit 0
fi

CRED_USER=$(cat /run/secrets/admin/username)
# The password file holds the operator-derived salted hash, not the plaintext (#848).
CRED_PASS=$(cat /run/secrets/admin/password)

echo "[transmission-auth] $(date -u +%FT%TZ) Setting admin credentials..."
TMP=$(mktemp)
jq \
  --arg user "$CRED_USER" \
  --arg pass "$CRED_PASS" \
  '.["rpc-authentication-required"] = true | .["rpc-username"] = $user | .["rpc-password"] = $pass' \
  "$SETTINGS_FILE" > "$TMP"
cp "$TMP" "$SETTINGS_FILE"
rm -f "$TMP"
echo "[transmission-auth] $(date -u +%FT%TZ) Admin credentials set successfully."
"#;

    let mut data = BTreeMap::new();
    data.insert("settings-override.json".into(), settings_json);
    data.insert("apply-settings.sh".into(), apply_script);
    data.insert("99-transmission-auth.sh".into(), auth_script.to_string());
    // Empty marker that makes init-transmission-config depend on init-envfile.
    // See the mount in build_volume_mounts for the reason.
    data.insert("init-envfile-dep".into(), String::new());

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
