//! The init containers of the two `sshd` apps.

use k8s_openapi::api::core::v1::{Container, SecurityContext, VolumeMount};
use servarr_crds::{AppConfig, AppType, HOST_KEYS_VOLUME, PersistenceSpec, ServarrApp};

use super::entry_patch::ENTRY_PATCH_SCRIPT;
use super::security::shell_to_apk_package;

/// `sshd` refuses a private key that its own user owns and others can read. The pod
/// `fsGroup` gives each key mode 0660 on every mount, so the mode is set at every start.
/// A key that another user owns passes that check, and `chmod` on it would fail.
const KEYGEN_SCRIPT: &str = r#"#!/bin/sh
set -e
KEY_DIR="/etc/ssh/keys"
mkdir -p "$KEY_DIR"
# Generate host keys if they don't exist
for type in rsa ecdsa ed25519; do
  key_file="$KEY_DIR/ssh_host_${type}_key"
  # An empty file is left by a first start that stopped early. It holds no identity.
  if [ ! -s "$key_file" ]; then
    echo "Generating $type host key..."
    rm -f "$key_file" "$key_file.pub"
    ssh-keygen -t "$type" -f "$key_file" -N "" -q
  fi
  if [ -O "$key_file" ]; then
    chmod 600 "$key_file"
  else
    echo "Another user owns $key_file, so its mode does not change."
  fi
done
echo "Host keys ready."
"#;

/// Adds the step that makes the host keys of a `FileServer` or an `SshBastion`.
pub(super) fn push_host_key_step(
    init: &mut Vec<Container>,
    app: &ServarrApp,
    persistence: &PersistenceSpec,
    image: &str,
    security_context: &SecurityContext,
) {
    // `removedDefaultVolumes` can drop the volume, and then the image makes its own keys.
    let kept = persistence
        .volumes
        .iter()
        .any(|v| v.name == HOST_KEYS_VOLUME);
    if !kept || !matches!(app.spec.app, AppType::FileServer | AppType::SshBastion) {
        return;
    }
    init.push(Container {
        name: "generate-host-keys".into(),
        image: Some(image.to_string()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), KEYGEN_SCRIPT.into()]),
        security_context: Some(security_context.clone()),
        volume_mounts: Some(vec![VolumeMount {
            name: HOST_KEYS_VOLUME.into(),
            mount_path: "/etc/ssh/keys".into(),
            ..Default::default()
        }]),
        ..Default::default()
    });
}

/// The key copy, shell install, and home folder steps of the jump host.
pub(super) fn push_bastion_steps(
    init: &mut Vec<Container>,
    app: &ServarrApp,
    image: &str,
    security_context: &SecurityContext,
) {
    let ssh_config = match app.spec.app_config {
        Some(AppConfig::SshBastion(ref sc)) if app.spec.app == AppType::SshBastion => sc,
        _ => return,
    };

    if ssh_config.users.iter().any(|u| !u.public_keys.is_empty()) {
        // Copy authorized_keys from Secret staging path to emptyDir with proper permissions.
        // sshd StrictModes requires non-world-writable directory; 700 satisfies it.
        let copy_keys_script = r#"#!/bin/sh
set -e
mkdir -p /etc/authorized_keys
for f in /etc/authorized_keys.src/*; do cp "$f" /etc/authorized_keys/; done
chmod 700 /etc/authorized_keys
chmod 644 /etc/authorized_keys/*
chown -R root:root /etc/authorized_keys
echo "Authorized keys copied and permissions set."
"#;

        init.push(Container {
            name: "copy-authorized-keys".into(),
            image: Some(image.to_string()),
            command: Some(vec!["/bin/sh".into(), "-c".into(), copy_keys_script.into()]),
            security_context: Some(security_context.clone()),
            volume_mounts: Some(vec![
                VolumeMount {
                    name: "authorized-keys-src".into(),
                    mount_path: "/etc/authorized_keys.src".into(),
                    read_only: Some(true),
                    ..Default::default()
                },
                VolumeMount {
                    name: "authorized-keys".into(),
                    mount_path: "/etc/authorized_keys".into(),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        });
    }

    // Patch entry.sh to no longer skip chown/chmod on authorized_keys
    // (they're now in a writable emptyDir with proper permissions from copy-authorized-keys)
    let mut patch_script = String::from(ENTRY_PATCH_SCRIPT);

    // Collect any non-default shells requested by users and install their packages.
    let shell_packages: Vec<&str> = ssh_config
        .users
        .iter()
        .filter_map(|u| shell_to_apk_package(u.shell.as_deref()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    if !shell_packages.is_empty() {
        // The names come from shell_to_apk_package, a fixed list. No spec value reaches the shell.
        let pkgs = shell_packages.join(" ");
        patch_script.push_str(&format!(
            "# Install shells requested by users\napk add --no-cache {pkgs} >/dev/null || {{ echo 'Cannot install shells {pkgs}: apk add failed. Check that the pod can reach the Alpine package mirror.' >&2; exit 1; }}\n"
        ));
    }

    init.push(Container {
        name: "patch-entry".into(),
        image: Some(image.to_string()),
        command: Some(vec!["/bin/sh".into(), "-c".into(), patch_script]),
        security_context: Some(security_context.clone()),
        ..Default::default()
    });

    // Set up per-user ~/.ssh directories with correct ownership and permissions.
    // The PVCs are mounted read-write; this init container initialises them on first boot
    // and is idempotent on subsequent restarts.
    let shell_users = &ssh_config.users;
    if !shell_users.is_empty() {
        let setup_cmds: String = shell_users
            .iter()
            .map(|u| {
                format!(
                    "mkdir -p /home/{name}/.ssh\nchown 0:0 /home/{name}/.ssh\nchmod 700 /home/{name}/.ssh\nchown {uid}:{gid} /home/{name}/.ssh",
                    name = u.name,
                    uid = u.uid,
                    gid = u.gid,
                )
            })
            .collect::<Vec<_>>()
            .join("\n");

        // The pod has no FOWNER, so the mode changes only while root owns the folder, and
        // a restart finds a folder that the user owns.
        let setup_script =
            format!("#!/bin/sh\nset -e\n{setup_cmds}\necho 'SSH home dirs ready.'\n");

        let setup_mounts: Vec<VolumeMount> = shell_users
            .iter()
            .map(|u| VolumeMount {
                name: format!("ssh-home-{}", u.name),
                mount_path: format!("/home/{}/.ssh", u.name),
                ..Default::default()
            })
            .collect();

        init.push(Container {
            name: "setup-ssh-home".into(),
            image: Some(image.to_string()),
            command: Some(vec!["/bin/sh".into(), "-c".into(), setup_script]),
            security_context: Some(security_context.clone()),
            volume_mounts: Some(setup_mounts),
            ..Default::default()
        });
    }
}
