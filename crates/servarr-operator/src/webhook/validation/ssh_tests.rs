use servarr_crds::*;

use super::super::testhelpers::minimal_spec;
use super::*;

// ── validate_ssh_shell_override ──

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
            restricted_rsync: None,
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

fn ssh_bastion_spec_with_user(name: &str) -> ServarrAppSpec {
    let mut spec = minimal_spec(AppType::SshBastion);
    spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
        users: vec![SshUser {
            restricted_rsync: None,
            name: name.into(),
            uid: 1000,
            gid: 1000,
            mode: SshMode::Shell,
            ..Default::default()
        }],
        ..Default::default()
    }));
    spec
}

#[test]
fn ssh_bastion_inputs_valid_name_and_path() {
    let spec = ssh_bastion_spec_with_user("alice_backup");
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
    let spec = ssh_bastion_spec_with_user("");
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("name"));
}

#[test]
fn ssh_bastion_inputs_username_injection() {
    let spec = ssh_bastion_spec_with_user("foo; reboot");
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("name"));
}

#[test]
fn ssh_bastion_inputs_username_uppercase() {
    let spec = ssh_bastion_spec_with_user("Alice");
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_username_starts_with_digit() {
    let spec = ssh_bastion_spec_with_user("1user");
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_username_too_long() {
    let name = "a".repeat(33);
    let spec = ssh_bastion_spec_with_user(&name);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn webhook_refuses_each_mode_but_shell() {
    for mode in [
        SshMode::Sftp,
        SshMode::Scp,
        SshMode::Rsync,
        SshMode::RestrictedRsync,
    ] {
        let mut spec = ssh_bastion_spec_with_user("alice");
        let Some(AppConfig::SshBastion(ref mut config)) = spec.app_config else {
            panic!("bastion config");
        };
        config.users[0].mode = mode.clone();
        let mut errors = Vec::new();
        validate_ssh_bastion_inputs(&spec, &mut errors);
        assert_eq!(errors.len(), 1, "{mode:?}: {errors:?}");
        assert!(
            errors[0].contains("move this user to a FileServer"),
            "{errors:?}"
        );
    }
}
