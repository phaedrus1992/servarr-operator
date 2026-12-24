//! Tell the owner of an SSH bastion or a FileServer which users got nothing.

use servarr_api::TenantSafeMessage;
use servarr_crds::{AppConfig, Condition, ServarrApp, condition_types};

/// A `True` condition that names each user, or folder of a user, that the builders left out.
pub(super) fn skipped_condition(app: &ServarrApp, now: &str) -> Option<Condition> {
    let (kind, reason, names, advice) = match app.spec.app_config {
        Some(AppConfig::SshBastion(ref config)) => {
            let (_, skipped) = servarr_resources::ssh_bastion::shell_users(&config.users);
            (
                condition_types::SSH_USERS_SKIPPED,
                "UnsupportedUser",
                skipped.join(", "),
                "The SSH bastion takes only shell users with a valid name and shell. Move a sync user to \
                 a FileServer.",
            )
        }
        Some(AppConfig::FileServer(_)) => (
            condition_types::FILE_USERS_SKIPPED,
            "InvalidUserOrFolder",
            servarr_resources::file_server::skipped(app).join(", "),
            "Check the name, uid, gid, publicKeys, and folders of each. `allFolders` needs a \
             library volume or NFS mount.",
        ),
        _ => return None,
    };
    if names.is_empty() {
        return None;
    }
    let message = format!("Nothing for: {names}. {advice}");
    Some(Condition::ok(
        kind,
        reason,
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
        assert!(text.contains("Nothing for: alice, bob."), "{text}");

        app.spec.app_config = Some(AppConfig::SshBastion(SshBastionConfig {
            users: vec![user("admin", SshMode::Shell)],
            ..Default::default()
        }));
        assert!(skipped_condition(&app, "2026-01-01T00:00:00Z").is_none());
    }

    #[test]
    fn status_names_each_skipped_file_user_and_folder() {
        let mut app = ServarrApp::new("files", Default::default());
        app.spec.app_config = Some(AppConfig::FileServer(
            serde_json::from_value(serde_json::json!({ "users": [
                { "name": "alice", "uid": 1000, "gid": 1000, "folders": ["films"],
                  "publicKeys": "ssh-ed25519 AAAA a" },
                { "name": "bob", "uid": 33, "gid": 33 },
            ]}))
            .expect("config"),
        ));
        let condition = skipped_condition(&app, "2026-01-01T00:00:00Z").expect("condition");
        let text = serde_json::to_string(&condition).expect("json");
        assert!(text.contains("FileUsersSkipped"), "{text}");
        assert!(text.contains("Nothing for: alice:films, bob."), "{text}");
    }
}
