//! Mount paths and volume names the operator reserves for itself.

use crate::v1alpha1::{AppConfig, AppType, ServarrAppSpec, SshMode};

/// Mount paths the operator injects outside `PersistenceSpec` for certain app
/// types — see `servarr_resources::deployment::build_volume_mounts`, which
/// must inject exactly these paths (plus per-user ones this function
/// deliberately excludes, see below). A user's persistence override must not
/// collide with these either, even though they never appear in
/// `PersistenceSpec` (#402). Scoped to the fixed, non-per-user mounts a real
/// override could plausibly name; per-user paths (SSH bastion's
/// `/home/<user>/.ssh`) are parameterized by user
/// name and not sensible collision targets for a persistence override.
///
/// `servarr-crds` has no compile-time link to `servarr-resources` (the
/// dependency runs the other way), so this list and `build_volume_mounts`'s
/// literals can drift silently if one is updated without the other (#408).
/// `servarr-resources`' `test_operator_reserved_mounts_matches_build_volume_mounts`
/// integration test is the drift guard — it fails if the two fall out of sync.
///
/// `pub` (rather than `pub(crate)`) only so that cross-crate test can call it;
/// not meant as stable public API for downstream consumers of this crate.
#[doc(hidden)]
pub fn operator_reserved_mounts(spec: &ServarrAppSpec) -> Vec<(&'static str, &'static str)> {
    let mut reserved = Vec::new();
    if matches!(spec.app, AppType::Transmission) {
        reserved.push(("/watch", "watch"));
        if spec.admin_credentials.is_some() {
            reserved.push(("/run/secrets/admin", "admin-credentials"));
            reserved.push(("/custom-cont-init.d/99-transmission-auth.sh", "scripts"));
            reserved.push((
                "/etc/s6-overlay/s6-rc.d/init-transmission-config/dependencies.d/init-envfile",
                "scripts",
            ));
        }
    }
    if let Some(AppConfig::Prowlarr(pc)) = &spec.app_config
        && !pc.custom_definitions.is_empty()
    {
        reserved.push(("/config/Definitions/Custom", "prowlarr-definitions"));
    }
    if matches!(spec.app, AppType::FileServer) {
        reserved.push((
            "/etc/ssh/sshd_config.d/10-servarr-files.conf",
            "file-server-config",
        ));
    }
    if let Some(AppConfig::SshBastion(sc)) = &spec.app_config
        && sc
            .users
            .iter()
            .any(|u| u.mode == SshMode::Shell && !u.public_keys.is_empty())
    {
        reserved.push(("/etc/authorized_keys.src", "authorized-keys-src"));
        reserved.push(("/etc/authorized_keys", "authorized-keys"));
    }
    reserved
}

/// Fixed pod-level volume *names* `build_volume_mounts`'s sibling, `build_volumes`, injects
/// that `operator_reserved_mounts` above doesn't cover — either because the volume has no
/// `PersistenceSpec`-relevant mount path at all (a ConfigMap/Secret mounted only inside an
/// init container, e.g. Bazarr's init-script/api-key volumes), because its mount path is
/// per-user while its *name* is fixed (e.g. the `authorized-keys` Secret of a file server),
/// or because the volume itself is unconditional while its *mount path* is only conditionally
/// injected (Transmission's `"scripts"` ConfigMap volume always exists, but the mount at
/// `/custom-cont-init.d/99-transmission-auth.sh` — the only path `operator_reserved_mounts`
/// tracks for it — only appears once `adminCredentials` is set, so that list can't reserve the
/// name unconditionally without also over-reserving the path). Excludes `nfs-<name>` (already
/// covered by `find_volume_name_collision`'s own prefix handling) and `ssh-home-<user>`
/// (parameterized by username, not enumerable statically the same way per-user paths are
/// excluded from `operator_reserved_mounts`). Used only by `find_volume_name_collision` —
/// these names have no meaningful *always-fixed* mount path, so they don't belong in
/// `operator_reserved_mounts`'s path-collision list (#485 follow-up, SEC-001/SEC-002). May
/// overlap with `operator_reserved_mounts`'s names (Transmission's `"scripts"`, conditionally,
/// is in both) — callers must dedupe the combined list before feeding it to
/// `find_volume_name_collision`, or a duplicate reserved entry trips a false self-collision.
#[doc(hidden)]
pub fn operator_reserved_volume_names(spec: &ServarrAppSpec) -> Vec<&'static str> {
    let mut reserved = Vec::new();
    if matches!(spec.app, AppType::Transmission) {
        reserved.push("scripts");
    }
    if matches!(spec.app, AppType::FileServer) {
        reserved.push("authorized-keys");
    }
    if matches!(spec.app, AppType::Bazarr) {
        reserved.push("bazarr-init-scripts");
        reserved.push("bazarr-api-key");
    }
    if matches!(spec.app, AppType::Unpackerr) {
        reserved.push("unpackerr-init-scripts");
    }
    if let Some(AppConfig::Sabnzbd(sc)) = &spec.app_config
        && sc.tar_unpack
    {
        reserved.push("tar-unpack-scripts");
    }
    if matches!(spec.app, AppType::Sabnzbd) {
        reserved.push("sabnzbd-scripts");
    }
    if matches!(spec.app, AppType::Tautulli) && spec.admin_credentials.is_some() {
        reserved.push("tautulli-scripts");
    }
    // The volume that an app gets when nothing is mounted where an init container writes.
    if matches!(
        spec.app,
        AppType::Transmission
            | AppType::Bazarr
            | AppType::Unpackerr
            | AppType::Sabnzbd
            | AppType::Tautulli
            | AppType::Seerr
    ) {
        reserved.push("config-scratch");
    }
    reserved
}
