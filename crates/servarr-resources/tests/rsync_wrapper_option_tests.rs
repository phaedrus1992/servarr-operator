//! Tests of the rsync options that the restricted-rsync wrapper accepts.
#![cfg(unix)]

mod rsync_harness;

use rsync_harness::*;
use servarr_crds::SshMode;
use std::path::Path;

/// Run one `rsync --server --sender` command with `options` against an allowed directory.
fn run_with_options(mode: SshMode, options: &str) -> RunResult {
    let (_tmp, wd) = fresh_dir("options");
    let tv = make_dir(&wd, "tv");
    let script = gen_script(mode, vec![tv.display().to_string()]);
    let cmd = format!("rsync --server --sender {options} . {}/", tv.display());
    run_wrapper(&wd, &script, &cmd)
}

#[test]
fn options_that_a_pull_sends_are_accepted() {
    for options in [
        "-vlogDtprze.iLsfxCIvu",
        "-logDtpre.iLsfxCIvu --numeric-ids",
        "-vvnrze.iLsfxCIvu --log-format=%i --bwlimit=100",
        "-de.LsfxCIvu --list-only --timeout=30",
        "-logDtpre.iLsfxCIvu -b --backup-dir .",
    ] {
        let res = run_with_options(SshMode::RestrictedRsync, options);
        assert_eq!(res.status, 0, "{options}: {}", res.stderr);
        assert!(
            res.stdout.contains("ARG:--sender"),
            "{options}: {}",
            res.stdout
        );
    }
}

#[test]
fn options_that_change_the_server_are_rejected_in_both_modes() {
    for mode in [SshMode::Rsync, SshMode::RestrictedRsync] {
        for option in [
            "--remove-source-files",
            "--remove-sent-files",
            "--log-file=/tmp/x",
            "--files-from=/etc/passwd",
            "-se.LsfxC",
            "--not-an-option",
        ] {
            let res = run_with_options(mode.clone(), option);
            assert_ne!(res.status, 0, "{mode:?} must reject {option}");
            assert!(
                res.stderr.contains("Option not allowed"),
                "{option}: {}",
                res.stderr
            );
        }
    }
}

/// rsync takes the next word as the value of a value option, so the wrapper must not
/// read that word as an option of its own.
#[test]
fn a_value_option_cannot_hide_the_next_option() {
    for mode in [SshMode::Rsync, SshMode::RestrictedRsync] {
        for options in [
            "--log-format --backup-dir --remove-source-files",
            "--bwlimit --backup-dir --log-file=/tmp/x",
            "--suffix --backup-dir --copy-links",
            "--timeout 30",
            "--numeric-ids=1",
        ] {
            let res = run_with_options(mode.clone(), options);
            assert_ne!(res.status, 0, "{mode:?} must reject {options}");
            assert!(
                res.stderr.contains("Option not allowed"),
                "{options}: {}",
                res.stderr
            );
        }
    }
}

#[test]
fn link_following_options_are_rejected_only_with_an_allowlist() {
    for option in ["-rL", "-rk", "-rK", "--copy-unsafe-links"] {
        let restricted = run_with_options(SshMode::RestrictedRsync, option);
        assert_ne!(restricted.status, 0, "allowlist mode must reject {option}");
        let open = run_with_options(SshMode::Rsync, option);
        assert_eq!(open.status, 0, "{option}: {}", open.stderr);
    }
}

fn run_forced(workdir: &Path, script: &str, forced: &str, request: &str) -> RunResult {
    let mut command = wrapper_command(workdir, script, forced, "#!/bin/bash\nexit 0\n");
    command.env("SSH_ORIGINAL_COMMAND", request);
    run(command)
}

/// Under a `ForceCommand`, sshd runs `shell -c <forced command>` and puts the request of
/// the client in `SSH_ORIGINAL_COMMAND`.
#[test]
fn a_forced_command_checks_the_request_of_the_client() {
    let (_tmp, wd) = fresh_dir("forced");
    let script = gen_script(SshMode::Rsync, vec![]);
    let forced = "/usr/local/bin/restricted-rsync-backup";

    let pull = run_forced(&wd, &script, forced, "rsync --server --sender . /srv");
    assert_eq!(pull.status, 0, "{}", pull.stderr);

    for request in ["internal-sftp", "sh", "rsync --server . /srv"] {
        let res = run_forced(&wd, &script, forced, request);
        assert_ne!(res.status, 0, "{request}");
        assert!(res.stderr.contains("Error:"), "{request}: {}", res.stderr);
    }
}

#[test]
fn an_option_after_the_path_separator_is_rejected() {
    let (_tmp, wd) = fresh_dir("late-option");
    let script = gen_script(SshMode::Rsync, vec![]);
    let cmd = "rsync --server --sender . /srv --remove-source-files";
    assert_ne!(run_wrapper(&wd, &script, cmd).status, 0);
}

#[test]
fn a_command_without_server_and_sender_first_is_rejected() {
    let (_tmp, wd) = fresh_dir("no-server");
    let script = gen_script(SshMode::Rsync, vec![]);
    for cmd in [
        "rsync --sender . /srv",
        "rsync -r --sender . /srv",
        "rsync --server -r --sender . /srv",
    ] {
        assert_ne!(run_wrapper(&wd, &script, cmd).status, 0, "{cmd}");
    }
}

#[test]
fn a_restricted_user_without_an_allowed_path_gets_nothing() {
    let (_tmp, wd) = fresh_dir("no-paths");
    let script = gen_script(SshMode::RestrictedRsync, vec![]);
    let res = run_wrapper(&wd, &script, "rsync --server --sender . /srv");
    assert_ne!(res.status, 0);
    assert!(res.stderr.contains("No allowed paths"), "{}", res.stderr);
}

#[test]
fn a_comment_character_is_rejected_and_not_dropped() {
    let (_tmp, wd) = fresh_dir("comment");
    let script = gen_script(SshMode::Rsync, vec![]);
    let res = run_wrapper(&wd, &script, "rsync --server --sender . /srv/Show #1");
    assert_ne!(res.status, 0, "{}", res.stdout);
}

#[test]
fn a_path_with_the_text_of_a_placeholder_stays_as_written() {
    let (_tmp, wd) = fresh_dir("placeholder");
    let odd = make_dir(&wd, "__REQUIRE_ALLOWLIST__");
    let script = gen_script(SshMode::RestrictedRsync, vec![odd.display().to_string()]);
    let cmd = format!("rsync --server --sender . {}/", odd.display());
    let res = run_wrapper(&wd, &script, &cmd);
    assert_eq!(res.status, 0, "{}", res.stderr);
}
