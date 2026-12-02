# Design: Forward-merge cascade has no build caching — every run compiles the workspace from scratch

Issue: [#745](https://github.com/phaedrus1992/servarr-operator/issues/745)

Target: v1.5.0 / `release/1.x`

Status: reviewed specification, 2026-12-01

## Current behavior and corrected scope

`.github/workflows/forward-merge-release.yml` already separates `verify-merge` (read-only) from `forward-merge` (write credentials). The draft's proposed job split duplicates implemented work. Add caching only to `verify-merge`; preserve the existing bundle transfer, independent validation in the push job, stale-target handling, and exact merge commit push.

## Cache contract

Use the same full-SHA-pinned `Swatinem/rust-cache` action as the ordinary CI workflow, inserted before `Verify cascade`. Configure `prefix-key: forward-merge-v1` to isolate this workflow from ordinary CI cache writers, `cache-targets: true`, `cache-bin: false`, and `workspaces: ". -> target"`. Keep dependency/toolchain hashing supplied by the action. Use a branch-specific `key` derived from `github.ref_name`; never interpolate branch names into shell code. Cache Cargo dependency artifacts, not Git metadata, bundles, credentials, or workspace source. Do not enable caching workspace crates in this first version.

The cascade continues to build each merged tree with `cargo build --workspace --tests --locked`. A cache hit never skips that build. The action computes its key from the initial checkout; later cascade targets may have different lockfiles or toolchains. Cargo must invalidate incompatible artifacts normally; a cold rebuild for such a target is correct. Report this limitation rather than claiming every target receives a perfect cache hit.

Set `save-if` from event/ref eligibility available when the cache step starts: only `push` runs on versioned `release/N.x` branches may save. Do not reference later cascade outputs in this input; they do not exist yet. Saving dependency artifacts after a cleanly reported cascade halt is permitted because the cache is not a verification record. Restore failure must fall back to a normal build; save failure must not change the verified commit or permit an unverified push.

## Trust boundary

Do not add a cache action to the write job. The read-only build job has no PAT, no persisted checkout credentials, and no secret-bearing environment. Treat everything it emits, including cache-restored programs and bundle metadata, as untrusted. Preserve the write job's independent commit-graph and branch validation. A cache namespace is defense in depth, not proof that build output is safe. Never execute restored target binaries or scripts from a downloaded bundle in the write job.

## Acceptance

- `actionlint` and `zizmor` pass with all actions pinned.
- Two runs on unchanged dependency/toolchain inputs show dependency reuse and reduced compilation, not merely a reported cache hit.
- Changed lockfile/toolchain inputs rebuild as needed; deleting the cache changes only duration.
- A build failure or cascade halt cannot advance an unverified target, regardless of whether dependency artifacts are cached.
- Inspection of the write job confirms it restores no Cargo cache and executes no workspace build code.

Reference: [rust-cache configuration](https://github.com/Swatinem/rust-cache).
