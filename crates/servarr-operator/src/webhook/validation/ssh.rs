use servarr_crds::{AppConfig, ServarrAppSpec, SshMode};
use tracing::debug;

pub(super) fn validate_ssh_shell_override(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    if let Some(AppConfig::SshBastion(ref sc)) = spec.app_config {
        for user in &sc.users {
            if user.mode == SshMode::RestrictedRsync && user.shell.is_some() {
                debug!(
                    user = %user.name,
                    shell = ?user.shell,
                    "rejecting shell override in restricted-rsync mode"
                );
                errors.push(format!(
                    "appConfig.sshBastion.users[{}].shell cannot be overridden in restricted-rsync mode",
                    user.name
                ));
            }
        }
    }
}

pub(super) fn validate_ssh_security_context(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let Some(AppConfig::SshBastion(_)) = spec.app_config else {
        return;
    };

    let security = spec.security.as_ref();
    let persistence = spec.persistence.as_ref();

    if let Some(sec) = security {
        if sec.read_only_root_filesystem == Some(true) {
            let has_writable_auth_keys = persistence
                .map(|p| p.volumes.iter().any(|v| v.name == "authorized-keys"))
                .unwrap_or(false);

            if !has_writable_auth_keys {
                errors.push(
                    "SshBastion with readOnlyRootFilesystem: true must have a writable \
                     'authorized-keys' volume for the copy-authorized-keys init container"
                        .to_string(),
                );
            }
        }

        if sec.run_as_non_root == Some(true) {
            let has_chown_capability = sec
                .capabilities_add
                .iter()
                .any(|cap| cap.to_uppercase() == "CHOWN");

            if !has_chown_capability {
                errors.push(
                    "SshBastion with runAsNonRoot: true must include CHOWN capability for the \
                     copy-authorized-keys init container to set authorized_keys ownership"
                        .to_string(),
                );
            }
        }
    }
}

pub(super) fn validate_ssh_bastion_inputs(spec: &ServarrAppSpec, errors: &mut Vec<String>) {
    let Some(AppConfig::SshBastion(ref sc)) = spec.app_config else {
        return;
    };
    for user in &sc.users {
        if !is_valid_ssh_username(&user.name) {
            errors.push(format!(
                "appConfig.sshBastion.users[].name {:?} must match ^[a-z_][a-z0-9_-]{{0,31}}$",
                user.name
            ));
        }
        if user.mode == SshMode::RestrictedRsync
            && user
                .restricted_rsync
                .as_ref()
                .is_none_or(|rr| rr.allowed_paths.is_empty())
        {
            errors.push(format!(
                "appConfig.sshBastion.users[{:?}] has mode restricted-rsync and needs at \
                 least one restrictedRsync.allowedPaths entry",
                user.name
            ));
        }
        if let Some(ref rr) = user.restricted_rsync {
            for path in &rr.allowed_paths {
                if !is_valid_allowed_path(path) {
                    errors.push(format!(
                        "appConfig.sshBastion.users[].restrictedRsync.allowedPaths {:?} must be \
                         an absolute path containing no shell metacharacters \
                         and no empty, \".\" or \"..\" segments",
                        path
                    ));
                }
            }
        }
        if let Some(ref shell) = user.shell
            && !is_valid_shell_path(shell)
        {
            errors.push(format!(
                "appConfig.sshBastion.users[].shell {:?} must be an absolute path \
                 containing no colons or shell metacharacters",
                shell
            ));
        }
    }
}

pub(super) fn is_valid_ssh_username(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, 'a'..='z' | '_') {
        return false;
    }
    // All valid chars are ASCII, so byte length == char count.
    name.len() <= 32 && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-'))
}

fn is_valid_allowed_path(path: &str) -> bool {
    path.starts_with('/')
        && !path
            .chars()
            .any(|c| matches!(c, '"' | '\\' | '$' | '`') || c.is_whitespace())
        && has_plain_segments(path)
}

/// One trailing slash is permitted, and `/` alone is the root.
fn has_plain_segments(path: &str) -> bool {
    let inner = path.strip_prefix('/').unwrap_or(path);
    let inner = inner.strip_suffix('/').unwrap_or(inner);
    path == "/" || inner.split('/').all(|seg| !matches!(seg, "" | "." | ".."))
}

fn is_valid_shell_path(shell: &str) -> bool {
    // Colon is also forbidden: shell is embedded in a colon-delimited passwd-format record.
    shell.starts_with('/')
        && !shell
            .chars()
            .any(|c| matches!(c, ':' | '"' | '\\' | '$' | '`') || c.is_whitespace())
}

#[cfg(test)]
#[path = "ssh_tests.rs"]
mod tests;
