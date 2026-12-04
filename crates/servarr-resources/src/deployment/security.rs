//! Pod and container security contexts for each security profile.

use k8s_openapi::api::core::v1::{
    AppArmorProfile, Capabilities, PodSecurityContext, SeccompProfile, SecurityContext,
};
use kube::ResourceExt;
use servarr_crds::{AppDefaults, SecurityProfile, SecurityProfileType, ServarrApp};

/// The runtime profile confines the container, and an exec inside it inherits the profile
/// instead of transitioning to a profile attached to a binary path on the node.
fn runtime_default_apparmor() -> AppArmorProfile {
    AppArmorProfile {
        type_: "RuntimeDefault".into(),
        ..Default::default()
    }
}

pub(super) fn build_security_contexts(
    profile: &SecurityProfile,
    app: &ServarrApp,
    defaults: &AppDefaults,
    _uid: i64,
    gid: i64,
) -> (SecurityContext, PodSecurityContext) {
    match profile.profile_type {
        SecurityProfileType::LinuxServer => (
            SecurityContext {
                allow_privilege_escalation: Some(false),
                read_only_root_filesystem: Some(false),
                run_as_non_root: Some(false),
                capabilities: Some(Capabilities {
                    drop: Some(vec!["ALL".into()]),
                    add: Some(vec![
                        "CHOWN".into(),
                        "FOWNER".into(),
                        "SETGID".into(),
                        "SETUID".into(),
                    ]),
                }),
                app_armor_profile: Some(runtime_default_apparmor()),
                ..Default::default()
            },
            PodSecurityContext {
                fs_group: Some(gid),
                seccomp_profile: Some(SeccompProfile {
                    type_: "RuntimeDefault".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ),
        SecurityProfileType::NonRoot => (
            SecurityContext {
                allow_privilege_escalation: Some(false),
                read_only_root_filesystem: Some(false),
                run_as_non_root: Some(true),
                run_as_user: Some(profile.user),
                run_as_group: Some(profile.group),
                capabilities: Some(Capabilities {
                    drop: Some(vec!["ALL".into()]),
                    ..Default::default()
                }),
                app_armor_profile: Some(runtime_default_apparmor()),
                ..Default::default()
            },
            PodSecurityContext {
                fs_group: Some(profile.group),
                seccomp_profile: Some(SeccompProfile {
                    type_: "RuntimeDefault".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ),
        SecurityProfileType::Custom => {
            let run_as_non_root = profile.run_as_non_root.unwrap_or(true);
            let read_only_root = profile.read_only_root_filesystem.unwrap_or(false);
            let allow_priv_esc = profile.allow_privilege_escalation.unwrap_or(false);
            // Always set runAsUser/runAsGroup explicitly for Custom profiles.
            // The default uid (65534/nobody) is safe; if a user explicitly sets 0
            // they get root, which is an intentional (if inadvisable) choice.
            let run_as_user = Some(profile.user);
            let run_as_group = Some(profile.group);
            if profile.user == 0 {
                // Only warn if root is a deviation from the app's defaults.
                // Apps like SshBastion intentionally run as root (bind :22, SYS_CHROOT, etc.)
                // — silent for them, loud for everything else.
                if defaults.security.user != 0 {
                    tracing::warn!(
                        app = %app.name_any(),
                        "Custom security profile runs as root (user=0); this may be intentional for \
                         the app type but unexpected for others"
                    );
                }
            }
            let caps_drop = if profile.capabilities_drop.is_empty() {
                Some(vec!["ALL".into()])
            } else {
                Some(profile.capabilities_drop.clone())
            };
            (
                SecurityContext {
                    allow_privilege_escalation: Some(allow_priv_esc),
                    read_only_root_filesystem: Some(read_only_root),
                    run_as_non_root: Some(run_as_non_root),
                    run_as_user,
                    run_as_group,
                    capabilities: Some(Capabilities {
                        drop: caps_drop,
                        add: if profile.capabilities_add.is_empty() {
                            None
                        } else {
                            Some(profile.capabilities_add.clone())
                        },
                    }),
                    app_armor_profile: Some(runtime_default_apparmor()),
                    ..Default::default()
                },
                PodSecurityContext {
                    fs_group: run_as_group,
                    seccomp_profile: Some(SeccompProfile {
                        type_: "RuntimeDefault".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
        }
    }
}

/// Map a shell binary path to its Alpine apk package name.
/// Returns `None` for the default `/bin/sh` (already present in Alpine) and for
/// unknown paths (let the user handle those manually).
pub(super) fn shell_to_apk_package(shell: Option<&str>) -> Option<&'static str> {
    match shell {
        Some("/bin/bash") | Some("/usr/bin/bash") => Some("bash"),
        Some("/bin/zsh") | Some("/usr/bin/zsh") => Some("zsh"),
        Some("/bin/fish") | Some("/usr/bin/fish") | Some("/usr/local/bin/fish") => Some("fish"),
        _ => None,
    }
}
