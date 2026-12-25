//! The users of the SSH bastion, which is a jump host.
//! Design: docs/superpowers/specs/2026-12-24-ssh-file-server-design.md

use std::borrow::Cow;

use servarr_crds::{
    AppConfig, ServarrApp, SshMode, SshUser, is_valid_shell_path, is_valid_ssh_username,
};

/// The name goes into a shell script of an init container, and the shell into
/// `SSH_USERS`. The webhook can be off.
fn gets_account(user: &SshUser) -> bool {
    user.mode == SshMode::Shell
        && is_valid_ssh_username(&user.name)
        && user.shell.as_deref().is_none_or(is_valid_shell_path)
}

/// The users that get an account, and the names of the users that do not.
///
/// A stored object can still hold `sftp`, `scp`, `rsync`, or `restricted-rsync`. A shell
/// is more access than each of these gave, so such a user gets nothing.
pub fn shell_users(users: &[SshUser]) -> (Vec<&SshUser>, Vec<&str>) {
    let (kept, skipped): (Vec<&SshUser>, Vec<&SshUser>) =
        users.iter().partition(|user| gets_account(user));
    (
        kept,
        skipped.iter().map(|user| user.name.as_str()).collect(),
    )
}

/// The app without the users that get no account. Each builder that reads the users
/// starts from this, so that no key, mount, or claim is made for a skipped user.
pub(crate) fn jump_host_view(app: &ServarrApp) -> Cow<'_, ServarrApp> {
    let Some(AppConfig::SshBastion(ref config)) = app.spec.app_config else {
        return Cow::Borrowed(app);
    };
    if shell_users(&config.users).1.is_empty() {
        return Cow::Borrowed(app);
    }
    let mut view = app.clone();
    if let Some(AppConfig::SshBastion(ref mut config)) = view.spec.app_config {
        config.users.retain(gets_account);
    }
    Cow::Owned(view)
}

/// One `SSH_USERS` entry: `name:uid:gid:shell`.
pub(crate) fn ssh_users_entry(user: &SshUser) -> String {
    let shell = user.shell.as_deref().unwrap_or("/bin/sh");
    format!("{}:{}:{}:{shell}", user.name, user.uid, user.gid)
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
