//! The Sonarr and Radarr server entries of Seerr, and the removal of one.

use kube::ResourceExt;
use servarr_crds::ServarrApp;
use tracing::info;

use super::cleanup_classify::{CleanupFailure, CleanupMapErr, cleanup_err_new};

/// A Seerr id as an integer. A fraction or a value out of range names no server.
fn server_id(id: f64) -> Option<i32> {
    let whole = id.fract() == 0.0 && (0.0..=f64::from(i32::MAX)).contains(&id);
    whole.then_some(id as i32)
}

/// Uniform view of the Seerr registered-server settings the cleanup path needs, so the
/// Sonarr/Radarr arms share one implementation.
///
/// Stays `pub(super)` against `hawk::unnecessary_restricted_visibility`, which reports it as
/// private-capable (#728). It bounds `SeerrAppKind::Server`, and that trait is `pub(super)`, so
/// making this one private raises rustc's `private_bounds` warning instead. The two visibilities
/// must match.
pub(super) trait SeerrServerSettings {
    fn hostname(&self) -> &str;
    fn port(&self) -> f64;
    /// `None` when the Seerr entry carries no id. A missing id must never become 0,
    /// because a delete of id 0 addresses the wrong server (#review).
    fn id(&self) -> Option<i32>;
}

impl SeerrServerSettings for overseerr::models::SonarrSettings {
    fn hostname(&self) -> &str {
        &self.hostname
    }
    fn port(&self) -> f64 {
        self.port
    }
    fn id(&self) -> Option<i32> {
        self.id.and_then(server_id)
    }
}

impl SeerrServerSettings for overseerr::models::RadarrSettings {
    fn hostname(&self) -> &str {
        &self.hostname
    }
    fn port(&self) -> f64 {
        self.port
    }
    fn id(&self) -> Option<i32> {
        self.id.and_then(server_id)
    }
}

/// Per-app Seerr operations (Sonarr/Radarr) so the cleanup helper is generic over the
/// registered-server settings type.
pub(super) trait SeerrAppKind {
    type Server: SeerrServerSettings;
    fn name(&self) -> &'static str;
    fn list<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
    ) -> futures::future::BoxFuture<'a, Result<Vec<Self::Server>, servarr_api::ApiError>>;
    fn delete<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
        id: i32,
    ) -> futures::future::BoxFuture<'a, Result<(), servarr_api::ApiError>>;
}

pub(super) struct SonarrSeerr;

impl SeerrAppKind for SonarrSeerr {
    type Server = overseerr::models::SonarrSettings;

    fn name(&self) -> &'static str {
        "Sonarr"
    }

    fn list<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
    ) -> futures::future::BoxFuture<'a, Result<Vec<Self::Server>, servarr_api::ApiError>> {
        Box::pin(client.list_sonarr())
    }

    fn delete<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
        id: i32,
    ) -> futures::future::BoxFuture<'a, Result<(), servarr_api::ApiError>> {
        Box::pin(client.delete_sonarr(id))
    }
}

pub(super) struct RadarrSeerr;

impl SeerrAppKind for RadarrSeerr {
    type Server = overseerr::models::RadarrSettings;

    fn name(&self) -> &'static str {
        "Radarr"
    }

    fn list<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
    ) -> futures::future::BoxFuture<'a, Result<Vec<Self::Server>, servarr_api::ApiError>> {
        Box::pin(client.list_radarr())
    }

    fn delete<'a>(
        &'a self,
        client: &'a servarr_api::SeerrClient,
        id: i32,
    ) -> futures::future::BoxFuture<'a, Result<(), servarr_api::ApiError>> {
        Box::pin(client.delete_radarr(id))
    }
}

/// Remove one registered server (Sonarr or Radarr) matching `app_hostname:port` from Seerr.
/// Returns `true` when a server was removed so the caller publishes the Normal event.
pub(super) async fn seerr_remove_server<K>(
    seerr_client: &servarr_api::SeerrClient,
    app: &ServarrApp,
    app_hostname: &str,
    port: i32,
    kind: K,
) -> Result<bool, CleanupFailure>
where
    K: SeerrAppKind,
{
    let existing = kind.list(seerr_client).await.cleanup_map_err_transient(
        &format!("failed to list Seerr {} servers", kind.name()),
        |e| e.log_summary(),
    )?;
    if let Some(registered) = existing
        .iter()
        .find(|s| s.hostname() == app_hostname && s.port() == f64::from(port))
    {
        let Some(id) = registered.id() else {
            // Deleting id 0 would address the wrong server, and the 404 that follows
            // classifies as Terminal, which would release the finalizer and leave the
            // real registration behind. Fail Transient instead.
            return Err(cleanup_err_new(
                format!(
                    "the Seerr {} server for {app_hostname}:{port} has no id",
                    kind.name()
                ),
                "failed to remove the Seerr server registration",
            ));
        };
        info!(
            app = %app.name_any(),
            seerr_server_id = id,
            "removing {} from Seerr on deletion",
            kind.name()
        );
        kind.delete(seerr_client, id).await.cleanup_map_err(
            &format!("failed to delete Seerr {} server {id}", kind.name()),
            |e| e.log_summary(),
        )?;
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::server_id;

    proptest::proptest! {
        #[test]
        fn only_a_whole_id_in_range_names_a_server(id in proptest::num::f64::ANY) {
            match server_id(id) {
                Some(whole) => proptest::prop_assert_eq!(f64::from(whole), id),
                None => proptest::prop_assert!(
                    id.fract() != 0.0 || !(0.0..=f64::from(i32::MAX)).contains(&id)
                ),
            }
        }

        #[test]
        fn each_whole_id_is_kept(id in 0..=i32::MAX) {
            proptest::prop_assert_eq!(server_id(f64::from(id)), Some(id));
        }
    }
}
