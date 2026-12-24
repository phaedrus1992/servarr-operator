//! The users of the SSH bastion.

use k8s_openapi::api::core::v1::VolumeMount;
use servarr_crds::{SshMode, SshUser};

/// The ConfigMap key of the `sshd` settings of the rsync users.
pub(crate) const SSHD_CONF_KEY: &str = "sshd-rsync.conf";

/// The image includes this directory at the start of `sshd_config`.
const SSHD_CONF_PATH: &str = "/etc/ssh/sshd_config.d/10-servarr-rsync.conf";

fn uses_wrapper(user: &SshUser) -> bool {
    matches!(user.mode, SshMode::Rsync | SshMode::RestrictedRsync)
}

fn wrapper_path(name: &str) -> String {
    format!("/usr/local/bin/restricted-rsync-{name}")
}

/// A login shell does not see an SFTP request, because `sshd` serves it itself. A
/// `ForceCommand` sends each request of the user to the wrapper.
pub(crate) fn sshd_rsync_conf(users: &[SshUser]) -> String {
    users
        .iter()
        .filter(|user| uses_wrapper(user))
        .map(|user| {
            format!(
                "Match User {}\n  ForceCommand {}\n  DisableForwarding yes\n  PermitTTY no\n  \
                 PermitUserRC no\n",
                user.name,
                wrapper_path(&user.name)
            )
        })
        .collect()
}

/// One `SSH_USERS` entry: `name:uid:gid:shell`. An rsync user always gets the wrapper.
pub(crate) fn ssh_users_entry(user: &SshUser) -> String {
    let shell = if uses_wrapper(user) {
        wrapper_path(&user.name)
    } else {
        user.shell.clone().unwrap_or_else(|| "/bin/sh".to_string())
    };
    format!("{}:{}:{}:{shell}", user.name, user.uid, user.gid)
}

/// The mounts of the wrapper scripts and of their `sshd` settings.
pub(crate) fn rsync_mounts(users: &[SshUser]) -> Vec<VolumeMount> {
    let mount = |path: String, key: String| VolumeMount {
        name: "restricted-rsync".into(),
        mount_path: path,
        sub_path: Some(key),
        read_only: Some(true),
        ..Default::default()
    };
    let mut mounts: Vec<VolumeMount> = users
        .iter()
        .filter(|user| uses_wrapper(user))
        .map(|user| {
            let key = format!("restricted-rsync-{}.sh", user.name);
            mount(wrapper_path(&user.name), key)
        })
        .collect();
    if !mounts.is_empty() {
        mounts.push(mount(SSHD_CONF_PATH.into(), SSHD_CONF_KEY.into()));
    }
    mounts
}

/// The `sshd` command with its ports. The image default is port 22, and `-p` leaves
/// `sshd_config` as it is.
pub(crate) fn sshd_args(ports: &[i32]) -> Vec<String> {
    let mut args: Vec<String> = ["/usr/sbin/sshd", "-D", "-e", "-f", "/etc/ssh/sshd_config"]
        .map(String::from)
        .into();
    for port in ports {
        args.push("-p".into());
        args.push(port.to_string());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(name: &str, mode: SshMode) -> SshUser {
        SshUser {
            name: name.into(),
            uid: 1000,
            gid: 1000,
            mode,
            shell: Some("/bin/sh".into()),
            ..Default::default()
        }
    }

    #[test]
    fn each_rsync_user_gets_a_forced_command() {
        let users = [
            user("alice", SshMode::Rsync),
            user("bob", SshMode::Shell),
            user("carol", SshMode::RestrictedRsync),
        ];
        let conf = sshd_rsync_conf(&users);
        for name in ["alice", "carol"] {
            let block = format!(
                "Match User {name}\n  ForceCommand /usr/local/bin/restricted-rsync-{name}\n"
            );
            assert!(conf.contains(&block), "{conf}");
        }
        assert!(!conf.contains("bob"), "{conf}");
    }

    #[test]
    fn a_custom_shell_does_not_replace_the_wrapper_of_an_rsync_user() {
        let entry = ssh_users_entry(&user("alice", SshMode::RestrictedRsync));
        assert_eq!(
            entry,
            "alice:1000:1000:/usr/local/bin/restricted-rsync-alice"
        );
        let shell_entry = ssh_users_entry(&user("bob", SshMode::Shell));
        assert_eq!(shell_entry, "bob:1000:1000:/bin/sh");
    }

    #[test]
    fn the_sshd_settings_are_mounted_only_with_an_rsync_user() {
        assert!(rsync_mounts(&[user("bob", SshMode::Shell)]).is_empty());
        let mounts = rsync_mounts(&[user("alice", SshMode::Rsync)]);
        let paths: Vec<&str> = mounts.iter().map(|m| m.mount_path.as_str()).collect();
        assert_eq!(
            paths,
            ["/usr/local/bin/restricted-rsync-alice", SSHD_CONF_PATH]
        );
    }
}
