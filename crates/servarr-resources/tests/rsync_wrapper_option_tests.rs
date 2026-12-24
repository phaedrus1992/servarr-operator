//! Tests of the rsync options that the restricted-rsync wrapper accepts.
#![cfg(unix)]

mod rsync_harness;

use rsync_harness::*;
use servarr_crds::SshMode;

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
