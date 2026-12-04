# Unattended run report: 2026-12-03

Branch: `unattended/release-1.x`, from `release/1.x` at `2f559ae`.

The integration branch holds one sprint, merged as `0e5003d`. Every commit is signed. The
sprint branch is `fix/874-config-storage-and-rpc-password`, with 14 commits.

## Rules of the run

1. One integration branch, `unattended/release-1.x`, stands in for `main`; the sprint merges
   into it after the full repo gate passes.
2. The gate ran as if pushing: `prek run --all-files --stage pre-push`, which covers fmt,
   actionlint, zizmor, helm lint, clippy, the coverage gate, cargo hawk, the changelog check,
   CRD drift, and the script tests.
3. The full local review ran before the merge: six analyzers, fp-check discipline, every
   finding fixed or filed. No push and no PR until the wrap-up.
4. The two reviewed design docs in `docs/designs/` were authoritative for the implementation.
5. One PR at the end, by request.

## Work merged

Config storage (#820):

- #820 — a protected config claim (Cleanuparr, Houndarr, Unpackerr `/config`) no longer lands
  on the cluster default. New `DEFAULT_CONFIG_STORAGE_CLASS`, `defaultConfigStorageClass`, and
  `PvcVolume.allowClusterDefault`; a `ConfigStorageReady` condition; a migration advisory
  event; a stopped-app migration example in the docs.

Transmission credentials (#848):

- #848 — the init script reads the mounted credential files with `jq --rawfile`, so the value
  never appears in an argument list; the temporary merge files are owner-only and removed on
  every exit path; a failed merge names its cause.
- The salted `rpc-password` format was verified against the pinned
  `linuxserver/transmission:4.1.3` image. Result posted on the issue.

Sprint bookkeeping:

- #874 — the sprint composite.

## CI

PR #876 targets `release/1.x`. On its final head, every check passes except `smoke-test`. That
job fails identically on the base commit (`2f559ae`): `media-transmission` never passes its
startup probe (HTTP 403) and `ssh-bastion` never becomes Available. Both are pre-existing on
the release line and are filed as #879. The Cleanuparr, Houndarr and Unpackerr apps that the
base also failed now reach Ready, because the smoke cluster names its default class.

`cargo deny` started failing mid-run on advisories published after the branch opened: tokio,
url, rustls-webpki and webpki-root-certs are bumped to patched releases, and two unreachable
advisories are recorded with reasons (#877). Two coverage floors were set from a macOS run and
fail on Linux CI; the five files are re-floored at the Linux measurement (#878).

## Work not done

| Issue | State | Why |
|---|---|---|
| #875 | filed | `common::app_name` turns a missing `metadata.name` into the object name `unknown`; pre-existing, outside this diff, filed from the review. |
| #820 part 2 | open, on the issue | The owner's 2026-10-17 decision also asks for an official `/config` backup and restore path modeled on PGO. The reviewed design scopes this sprint to the storage policy, so the backup half still needs its own design. |

## Review of the whole branch

Analyzers that ran: semgrep (11 rulesets), overengineering-reviewer, silent-failure-hunter,
security-audit, variant-bug-hunter, property-test-gap-finder.

- P0: 0.
- P1: 4 — all fixed. The config PVC could be garbage-collected with a renamed child; the
  `StorageClassRequired` condition was discarded for the common first-install case; a blocked
  volume stopped every other claim; Houndarr was never classified as protected.
- P2: 11 — 8 fixed, 1 filed (#875), 1 dismissed (the `DEFAULT_CONFIG_STORAGE_CLASS` strict read
  is a fix, not a variant), 1 fixed in the script (`[ ] != [ ]` is not valid shell).

Semgrep skipped `controller.rs` on two rulesets (parser/timeout); the file's own tests and the
review cover that gap. zizmor's two low findings are in `.github/workflows/release.yaml`, which
this branch does not touch; the local zizmor is newer than the version CI's action pins.

The full gate passed on the final commit, except that pre-existing zizmor drift.

## Lessons

1. `prek run --all-files` runs no hooks here: every hook is `stages: [pre-push]`. Pass
   `--stage pre-push`, or the gate reports nothing and looks green.
2. A build helper that returns a filtered list (claims) must also return the names the caller
   needs for cleanup (every claim, refused ones included), or a rename silently drops data.
3. Classify a config volume by its name, not its mount path: Houndarr mounts `/config` at
   `/data`.
4. A cluster-scoped read needs RBAC the default namespaced install does not have. Make the
   check best-effort (report `Unknown`, create the claim) instead of blocking the app.
5. The linuxserver `/init` rewrites `rpc-authentication-required` from `USER`/`PASS`, so a live
   auth check must start the daemon directly with `--entrypoint`.
6. Transmission checks the credential before the session id: an authenticated call without the
   session header gets 409, a wrong password gets 401.

## What the user must do

1. Review and merge the PR against `release/1.x`.
2. Decide the backup/restore half of #820 (PGO-style, owner design) and file it as its own
   design issue when you want it worked.
