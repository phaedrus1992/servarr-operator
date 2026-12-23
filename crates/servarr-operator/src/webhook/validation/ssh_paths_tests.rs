use servarr_crds::*;

use super::super::testhelpers::minimal_spec;
use super::*;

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
    let spec = ssh_bastion_spec_with_user("", vec![]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("name"));
}

#[test]
fn ssh_bastion_inputs_username_injection() {
    let spec = ssh_bastion_spec_with_user("foo; reboot", vec![]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("name"));
}

#[test]
fn ssh_bastion_inputs_username_uppercase() {
    let spec = ssh_bastion_spec_with_user("Alice", vec![]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_username_starts_with_digit() {
    let spec = ssh_bastion_spec_with_user("1user", vec![]);
    let mut errors = Vec::new();
    validate_ssh_bastion_inputs(&spec, &mut errors);
    assert_eq!(errors.len(), 1);
}

#[test]
fn ssh_bastion_inputs_username_too_long() {
    let name = "a".repeat(33);
    let spec = ssh_bastion_spec_with_user(&name, vec![]);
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
    assert!(errors[0].contains("\".\" or \"..\" segments"), "{errors:?}");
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
