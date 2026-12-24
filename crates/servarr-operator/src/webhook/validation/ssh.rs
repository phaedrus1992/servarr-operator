use servarr_crds::{AppConfig, ServarrAppSpec, SshMode, is_valid_ssh_username};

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
        if user.mode != SshMode::Shell {
            errors.push(format!(
                "appConfig.sshBastion.users[{:?}].mode must be shell: the SSH bastion is only a \
                 jump host. To give file access, move this user to a FileServer",
                user.name
            ));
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
