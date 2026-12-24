//! Tell the owner of an SSH bastion which users got no account.

use servarr_api::TenantSafeMessage;
use servarr_crds::{AppConfig, Condition, ServarrApp};

const SSH_USERS_SKIPPED: &str = "SshUsersSkipped";

/// A `True` condition that names each user with a mode other than `shell`.
pub(super) fn skipped_condition(app: &ServarrApp, now: &str) -> Option<Condition> {
    let Some(AppConfig::SshBastion(ref config)) = app.spec.app_config else {
        return None;
    };
    let (_, skipped) = servarr_resources::ssh_bastion::shell_users(&config.users);
    if skipped.is_empty() {
        return None;
    }
    let message = format!(
        "No account for: {}. The SSH bastion takes only shell users. Move each of these \
         users to a FileServer.",
        skipped.join(", ")
    );
    Some(Condition::ok(
        SSH_USERS_SKIPPED,
        "UnsupportedMode",
        TenantSafeMessage::new(message),
        now,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use servarr_crds::{SshBastionConfig, SshMode, SshUser};

    #[test]
    fn status_names_each_skipped_user() {
        let user = |name: &str, mode: SshMode| SshUser {
            restricted_rsync: None,
            name: name.into(),
            mode,
            ..Default::default()
        };
        let mut app = ServarrApp::new("jump", Default::default());
        app.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
            users: vec![
                user("admin", SshMode::Shell),
                user("alice", SshMode::Rsync),
                user("bob", SshMode::Sftp),
            ],
            ..Default::default()
        }));
        let condition = skipped_condition(&app, "2026-01-01T00:00:00Z").expect("condition");
        let text = serde_json::to_string(&condition).expect("json");
        assert!(text.contains("SshUsersSkipped"), "{text}");
        assert!(text.contains("No account for: alice, bob."), "{text}");

        app.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
            users: vec![user("admin", SshMode::Shell)],
            ..Default::default()
        }));
        assert!(skipped_condition(&app, "2026-01-01T00:00:00Z").is_none());
    }
}
