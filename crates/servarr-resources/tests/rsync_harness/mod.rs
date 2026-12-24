//! Shared harness: generate the wrapper and run it under `bash` with a stub `rsync`.

use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use servarr_crds::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

/// Generate the wrapper script for a single user with the given mode + allowed paths.
pub fn gen_script(mode: SshMode, allowed_paths: Vec<String>) -> String {
    let restricted_rsync =
        (mode == SshMode::RestrictedRsync).then_some(RestrictedRsyncConfig { allowed_paths });
    let app = ServarrApp {
        metadata: ObjectMeta {
            name: Some("bastion".into()),
            namespace: Some("infra".into()),
            uid: Some("uid-107".into()),
            ..Default::default()
        },
        spec: ServarrAppSpec {
            app: AppType::SshBastion,
            app_config: Some(AppConfig::SshBastion(SshBastionConfig {
                users: vec![SshUser {
                    name: "backup".into(),
                    uid: 1000,
                    gid: 1000,
                    mode,
                    restricted_rsync,
                    shell: None,
                    public_keys: "ssh-ed25519 AAAA".into(),
                }],
                ..Default::default()
            })),
            ..Default::default()
        },
        status: None,
    };
    let cm = servarr_resources::configmap::build_ssh_bastion_restricted_rsync(&app)
        .expect("rsync-mode user must produce a ConfigMap");
    cm.data
        .expect("ConfigMap must have data")
        .remove("restricted-rsync-backup.sh")
        .expect("script key must exist")
}

/// Create a fresh temp directory unique to this test. The returned `TempDir` guard
/// removes it on drop (including on panic); the `PathBuf` is its canonicalized path,
/// so the allowlist (literal) and the script's `realpath` agree even if the system
/// temp dir contains a symlink component (e.g. macOS `/tmp` -> `/private/tmp`).
pub fn fresh_dir(tag: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("rsync-wrap-{tag}-"))
        .tempdir()
        .expect("create temp dir");
    let canonical = fs::canonicalize(dir.path()).expect("canonicalize temp dir");
    (dir, canonical)
}

/// Create `parent/name` and return its path.
pub fn make_dir(parent: &Path, name: &str) -> PathBuf {
    let p = parent.join(name);
    fs::create_dir_all(&p).expect("create dir");
    p
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).expect("write stub");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod stub");
}

pub struct RunResult {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Write the script to `workdir`, stub out `rsync`/`logger` on PATH, and run the
/// wrapper as a login shell: `bash wrapper.sh -c "<cmd>"`.
pub fn run_wrapper(workdir: &Path, script: &str, cmd: &str) -> RunResult {
    run_wrapper_impl(workdir, script, cmd, "#!/bin/bash\nexit 0\n")
}

/// Like `run_wrapper` but lets the caller choose the logger stub body.
/// Pass `"#!/bin/bash\nexit 1\n"` to simulate syslog unavailability.
pub fn run_wrapper_impl(workdir: &Path, script: &str, cmd: &str, logger_stub: &str) -> RunResult {
    run(wrapper_command(workdir, script, cmd, logger_stub))
}

pub fn wrapper_command(workdir: &Path, script: &str, cmd: &str, logger_stub: &str) -> Command {
    let script_path = workdir.join("wrapper.sh");
    fs::write(&script_path, script).expect("write wrapper");

    let bin = workdir.join("bin");
    fs::create_dir_all(&bin).expect("create bin dir");
    // Stub rsync echoes each received argument so tests can assert on exact parsing.
    write_exec(
        &bin.join("rsync"),
        "#!/bin/bash\nfor a in \"$@\"; do printf 'ARG:%s\\n' \"$a\"; done\n",
    );
    write_exec(&bin.join("logger"), logger_stub);

    let mut command = Command::new("bash");
    command
        .arg(&script_path)
        .arg("-c")
        .arg(cmd)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env_remove("SSH_ORIGINAL_COMMAND")
        .current_dir(workdir);
    command
}

pub fn run(mut command: Command) -> RunResult {
    let out = command
        .output()
        .unwrap_or_else(|e| panic!("failed to run bash: {e}"));

    // A signal kill yields no exit code; treating that as a normal failure would make
    // the `assert_ne!(status, 0)` rejection tests pass vacuously, so fail loudly.
    if let Some(sig) = out.status.signal() {
        panic!(
            "bash killed by signal {sig}; stderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    RunResult {
        status: out.status.code().expect("exit code present (no signal)"),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}
