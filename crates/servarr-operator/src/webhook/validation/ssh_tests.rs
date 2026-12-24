use servarr_crds::*;

use super::super::testhelpers::minimal_spec;
use super::*;

// ── validate_ssh_shell_override ──

#[test]
fn ssh_shell_override_non_ssh_app() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_ssh_shell_override(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn ssh_shell_override_interactive_mode() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        users: vec![SshUser {
            name: "alice".into(),
            uid: 1000,
            gid: 1000,
            mode: SshMode::Shell,
            shell: Some("/bin/zsh".into()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let mut errors = Vec::new();
    validate_ssh_shell_override(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn ssh_shell_override_restricted_rsync() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        users: vec![SshUser {
            name: "bob".into(),
            uid: 1001,
            gid: 1001,
            mode: SshMode::RestrictedRsync,
            shell: Some("/bin/bash".into()),
            ..Default::default()
        }],
        ..Default::default()
    }));
    let mut errors = Vec::new();
    validate_ssh_shell_override(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("restricted-rsync"));
}

// ── validate_ssh_security_context ──

#[test]
fn ssh_security_context_non_ssh_app() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn ssh_security_context_readonly_without_auth_keys_volume() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.security = Some(SecurityProfile {
        profile_type: SecurityProfileType::Custom,
        user: 1000,
        group: 1000,
        run_as_non_root: Some(false),
        read_only_root_filesystem: Some(true),
        allow_privilege_escalation: Some(false),
        capabilities_add: vec![],
        capabilities_drop: vec![],
    });
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("readOnlyRootFilesystem"));
    assert!(errors[0].contains("authorized-keys"));
}

#[test]
fn ssh_security_context_readonly_with_auth_keys_volume() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.security = Some(SecurityProfile {
        profile_type: SecurityProfileType::Custom,
        user: 1000,
        group: 1000,
        run_as_non_root: Some(false),
        read_only_root_filesystem: Some(true),
        allow_privilege_escalation: Some(false),
        capabilities_add: vec![],
        capabilities_drop: vec![],
    });
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "authorized-keys".into(),
            mount_path: "/etc/authorized_keys".into(),
            ..Default::default()
        }],
        nfs_mounts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn ssh_security_context_nonroot_without_chown_capability() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.security = Some(SecurityProfile {
        profile_type: SecurityProfileType::Custom,
        user: 1000,
        group: 1000,
        run_as_non_root: Some(true),
        read_only_root_filesystem: Some(false),
        allow_privilege_escalation: Some(false),
        capabilities_add: vec![],
        capabilities_drop: vec![],
    });
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("runAsNonRoot"));
    assert!(errors[0].contains("CHOWN"));
}

#[test]
fn ssh_security_context_nonroot_with_chown_capability() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.security = Some(SecurityProfile {
        profile_type: SecurityProfileType::Custom,
        user: 1000,
        group: 1000,
        run_as_non_root: Some(true),
        read_only_root_filesystem: Some(false),
        allow_privilege_escalation: Some(false),
        capabilities_add: vec!["CHOWN".into()],
        capabilities_drop: vec![],
    });
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn ssh_security_context_combined_constraints() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.security = Some(SecurityProfile {
        profile_type: SecurityProfileType::Custom,
        user: 1000,
        group: 1000,
        run_as_non_root: Some(true),
        read_only_root_filesystem: Some(true),
        allow_privilege_escalation: Some(false),
        capabilities_add: vec!["CHOWN".into()],
        capabilities_drop: vec![],
    });
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "authorized-keys".into(),
            mount_path: "/etc/authorized_keys".into(),
            ..Default::default()
        }],
        nfs_mounts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn ssh_security_context_no_security_field() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.security = None;
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn ssh_security_context_both_flags_missing_auth_keys() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.security = Some(SecurityProfile {
        profile_type: SecurityProfileType::Custom,
        user: 1000,
        group: 1000,
        run_as_non_root: Some(true),
        read_only_root_filesystem: Some(true),
        allow_privilege_escalation: Some(false),
        capabilities_add: vec!["CHOWN".into()],
        capabilities_drop: vec![],
    });
    spec.persistence = None;
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("readOnlyRootFilesystem"));
    assert!(errors[0].contains("authorized-keys"));
}

#[test]
fn ssh_security_context_both_flags_missing_chown() {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig::default()));
    spec.security = Some(SecurityProfile {
        profile_type: SecurityProfileType::Custom,
        user: 1000,
        group: 1000,
        run_as_non_root: Some(true),
        read_only_root_filesystem: Some(true),
        allow_privilege_escalation: Some(false),
        capabilities_add: vec![],
        capabilities_drop: vec![],
    });
    spec.persistence = Some(PersistenceSpec {
        volumes: vec![PvcVolume {
            name: "authorized-keys".into(),
            mount_path: "/etc/authorized_keys".into(),
            ..Default::default()
        }],
        nfs_mounts: vec![],
        ..Default::default()
    });
    let mut errors = Vec::new();
    validate_ssh_security_context(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("runAsNonRoot"));
    assert!(errors[0].contains("CHOWN"));
}

// ── user.shell validation ──

fn spec_with_shell(shell: Option<&str>) -> ServarrAppSpec {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        users: vec![SshUser {
            name: "alice".into(),
            uid: 1000,
            gid: 1000,
            mode: SshMode::Shell,
            shell: shell.map(str::to_owned),
            ..Default::default()
        }],
        ..Default::default()
    }));
    spec
}

#[test]
fn ssh_bastion_inputs_shell_valid() {
    let spec = spec_with_shell(Some("/bin/bash"));
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
}

#[test]
fn ssh_bastion_inputs_shell_relative() {
    let spec = spec_with_shell(Some("bash"));
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("shell"));
}

#[test]
fn ssh_bastion_inputs_shell_with_colon() {
    let spec = spec_with_shell(Some("/bin/bash:/etc/passwd"));
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("shell"));
}

#[test]
fn ssh_bastion_inputs_shell_with_newline() {
    let spec = spec_with_shell(Some("/bin/bash\n/bin/sh"));
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("shell"));
}

// ── validate_ssh_bastion_inputs ──

fn ssh_bastion_spec_with_user(name: &str, allowed_paths: Vec<String>) -> ServarrAppSpec {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        users: vec![SshUser {
            name: name.into(),
            uid: 1000,
            gid: 1000,
            mode: SshMode::RestrictedRsync,
            restricted_rsync: Some(RestrictedRsyncConfig { allowed_paths }),
            ..Default::default()
        }],
        ..Default::default()
    }));
    spec
}

#[test]
fn ssh_bastion_inputs_valid_name_and_path() {
    let spec = ssh_bastion_spec_with_user("alice_backup", vec!["/media/shows".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert!(errors.is_empty(), "unexpected errors: {errors:?}");
}

#[test]
fn ssh_bastion_inputs_non_ssh_app() {
    let spec = minimal_spec(AppType::Sonarr);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert!(errors.is_empty());
}

#[test]
fn ssh_bastion_inputs_empty_username() {
    let spec = ssh_bastion_spec_with_user("", vec!["/data".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("name"));
}

#[test]
fn ssh_bastion_inputs_username_injection() {
    let spec = ssh_bastion_spec_with_user("foo; reboot", vec!["/data".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("name"));
}

#[test]
fn ssh_bastion_inputs_username_uppercase() {
    let spec = ssh_bastion_spec_with_user("Alice", vec!["/data".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_username_starts_with_digit() {
    let spec = ssh_bastion_spec_with_user("1user", vec!["/data".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_username_too_long() {
    let name = "a".repeat(33);
    let spec = ssh_bastion_spec_with_user(&name, vec!["/data".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_path_relative() {
    let spec = ssh_bastion_spec_with_user("alice", vec!["media/shows".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("allowedPaths"));
}

#[test]
fn ssh_bastion_inputs_path_quote_injection() {
    let spec = ssh_bastion_spec_with_user("alice", vec!["/media\" /etc \"".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_path_dollar_injection() {
    let spec = ssh_bastion_spec_with_user("alice", vec!["/media/$HOME".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_path_backtick_injection() {
    let spec = ssh_bastion_spec_with_user("alice", vec!["/media/`id`".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_path_whitespace() {
    let spec = ssh_bastion_spec_with_user("alice", vec!["/media/my shows".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_path_dot_segment() {
    let spec = ssh_bastion_spec_with_user("alice", vec!["/data/../etc".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("allowedPaths"));
    assert!(
        errors[0].contains("empty, \".\" or \"..\" segments"),
        "{errors:?}"
    );
}

#[test]
fn ssh_bastion_inputs_path_empty_segment() {
    for path in ["/data//x", "//data", "/data//", "//"] {
        assert!(!is_valid_allowed_path(path), "{path}");
    }
}

#[test]
fn ssh_bastion_inputs_path_root_and_trailing_slash() {
    for path in ["/", "/data/media/"] {
        assert!(is_valid_allowed_path(path), "{path}");
    }
}

#[test]
fn ssh_bastion_inputs_restricted_rsync_needs_a_path() {
    let spec = ssh_bastion_spec_with_user("alice", vec![]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("needs at least one"), "{errors:?}");
}

proptest::proptest! {
    #[test]
    fn a_path_is_accepted_only_with_plain_segments(
        segments in proptest::collection::vec("(|\\.|\\.\\.|[a-z]{1,4})", 0..5),
        trailing: bool,
    ) {
        let slash = if trailing { "/" } else { "" };
        let path = format!("/{}{slash}", segments.join("/"));
        let inner = &path[1..];
        let inner = inner.strip_suffix('/').unwrap_or(inner);
        let plain = path == "/"
            || inner.split('/').all(|seg| !matches!(seg, "" | "." | ".."));
        proptest::prop_assert_eq!(is_valid_allowed_path(&path), plain, "{}", path);
    }
}

#[test]
fn ssh_bastion_inputs_path_clean() {
    let spec = ssh_bastion_spec_with_user("alice", vec!["/data/media".into()]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 0);
}

proptest::proptest! {
    #[test]
    fn an_accepted_allowed_path_is_absolute_without_dot_segments(
        path in "[/a. $;`\"]{0,12}",
    ) {
        if is_valid_allowed_path(&path) {
            proptest::prop_assert!(path.starts_with('/'));
            proptest::prop_assert!(path.split('/').all(|part| part != "." && part != ".."));
            proptest::prop_assert!(!path.contains(['$', '`', '"']));
        }
    }
}

proptest::proptest! {
    #[test]
    fn a_plain_path_is_accepted_and_a_dot_segment_is_not(
        parts in proptest::collection::vec("[a-z0-9]{1,8}", 1..5),
        dots in "[.]{1,2}",
    ) {
        let plain = format!("/{}", parts.join("/"));
        proptest::prop_assert!(is_valid_allowed_path(&plain));
        let dotted = format!("{plain}/{dots}");
        proptest::prop_assert!(!is_valid_allowed_path(&dotted));
    }
}
