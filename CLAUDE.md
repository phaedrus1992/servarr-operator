# servarr-operator — Project Rules

## Versioning and changelog

**MUST NOT write a version number or a `CHANGELOG.md` entry by hand.**
release-please writes both on its release pull request, from the commit messages (`RELEASING.md`).
This rule replaces the global rule to run the `keepachangelog` skill.

- Each commit subject is `type(scope): subject`. A hook and CI refuse other subjects.
- A bump of an image in `image-defaults.toml` uses the type `image`.
- `type!:` or a `BREAKING CHANGE:` footer makes a new major. Put the upgrade step for users in the footer.
- The commit message is the changelog entry, so write it for a user.

## Branches

Issues are in one milestone, `Backlog`. Priority labels decide what is next.

- Work starts from `main`, and the pull request targets `main`.
- A bug that also exists on `release/N.x` (the previous major) is fixed there first. The forward-merge brings the fix to `main`.

## Docs Follow User-Facing Changes

A change that an operator user can notice MUST update the matching docs in the same PR.
Examples of such a change:

- A new or changed CRD field.
- A new `AppType` variant.
- A changed default value.
- A new status condition or metric.
- A changed behavior that an operator user notices.

The matching docs are:

- README tables and the feature list.
- `docs/configuration.md`.
- `docs/examples/`.
- `docs/troubleshooting.md`, when the change affects a symptom or a fix.
- The commit message, which becomes the changelog entry (see above).

A PR that adds an `AppType` variant without a README change MUST be called out in review.

## CI Toolchain Note

CI runs the stable Rust of the runner image, which may enforce stricter Clippy lints than the local toolchain.
The `hawk` job is the exception: `scripts/hawk.sh` pins its toolchain (#1076). Always run
`cargo clippy --all-targets --all-features -- -D warnings` locally before pushing to catch
lint regressions early. Known stricter lints on 1.94: `clippy::bool_comparison`. The 1.94 -> 1.97.1
bump (v1.3.1) surfaced no additional stricter lints against this codebase.

## Module Size

Keep production code (everything outside `#[cfg(test)] mod tests`) under **~500 lines per file**;
treat **~800 lines** as a hard signal to split by concern into submodules, regardless of test code
appended below it. A file holding more than ~15 top-level functions is the same signal in
function-count form — group related functions (e.g. backup/restore, admin-credential sync, status
reporting, cross-app sync) into their own modules under a directory named for the parent (e.g.
`controller/backup.rs`, `controller/status.rs`) rather than adding another function to an
already-large file.

Test code naturally grows large (`#[cfg(test)] mod tests` blocks are exempt from this limit) — the
limit targets production logic, where file size is a proxy for how many unrelated concerns got
bolted onto one module over time. When adding a new function to a file already past ~500 production
lines, prefer creating or extending a submodule over appending to the existing file, unless the new
function is tightly coupled to existing code in that file (shares private helpers, same struct
impl block, etc.).
