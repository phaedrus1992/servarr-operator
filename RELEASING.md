# Releasing

Releases are tag-triggered. `cargo-release` does the local prep; the `v*` tag
fires `.github/workflows/release.yaml`, which builds binaries and publishes the
multi-arch image + Helm charts to GHCR and creates the GitHub Release.

## Steps

1. Make sure `CHANGELOG.md`'s `[Unreleased]` section lists the user-facing
  changes for this release (Keep a Changelog style: Added / Changed / Fixed /
  Removed).

2. Install the tool once:

  ```bash
  cargo install cargo-release
  ```

3. Cut a prep branch off the newest release line (`release/N.x`, e.g.
  `release/2.x`) and run the version bump. This bumps the shared workspace
  version, rolls `CHANGELOG.md`, bumps both `charts/*/Chart.yaml`, and makes a
  single `chore(release): X.Y.Z` commit. It does NOT tag or push.

  ```bash
  git checkout release/2.x && git pull
  git switch -c chore/release-prep
  cargo release <patch|minor|major> --allow-branch chore/release-prep
  ```

  Add `--execute` to actually apply (cargo-release defaults to a dry run).

4. Open a PR for the prep branch into `release/2.x` and merge it.

5. Tag the merged commit on `release/2.x` and push the tag:

  ```bash
  git checkout release/2.x && git pull
  git tag vX.Y.Z
  git push origin vX.Y.Z
  ```

  `release.yaml` then verifies the tag matches the version and changelog,
  builds, and publishes.

  Forward-merging `release/2.x` back into `main` (so `main` carries the
  release fixes) is automated separately — see issue #124.

## Notes

- `cargo-release` is configured with `publish = false`, `tag = false`,
  `push = false` (see `release.toml`) because `main` is protected and there is
  no crates.io publish.
- The CHANGELOG rollover and `Chart.yaml` version bumps are configured on the
  `servarr-operator` crate's `[package.metadata.release]` (this is a virtual
  workspace, so the replacements are anchored to a single crate with `../../`
  paths and run exactly once).
- The **CRD chart** (`servarr-crds`) is versioned independently: cargo-release
  bumps its `appVersion` (to indicate operator compatibility) directly, and its
  `version:` field through a `pre-release-hook`
  (`scripts/bump-crd-chart-version.sh`) that runs on every release. The hook
  diffs `charts/servarr-crds/templates/` against the previous release tag and
  bumps the chart's patch version only when that content changed and nobody
  bumped it by hand already — a manual bump made ahead of the release (as in
  #781) still takes precedence, the hook just no-ops when it finds one. The
  publish pipeline reads the CRD chart version from its own `Chart.yaml`, so
  no CI changes are needed for either a manual or an automatic bump.
- The GitHub Release body is assembled in CI: the curated `CHANGELOG.md`
  section, Helm install/upgrade instructions, the image reference, and the
  auto-generated commit list last.
