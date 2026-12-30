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

/// The server type that Seerr registers for an app.
#[derive(Debug, Clone, Copy)]
pub(super) enum SeerrKind {
    Sonarr,
    Radarr,
}

/// The fields of one registered server that the cleanup reads.
struct Server {
    /// `None` when the entry carries no usable id. A missing id must never become 0,
    /// because a delete of id 0 addresses the wrong server.
    id: Option<i32>,
    hostname: String,
    port: f64,
}

impl SeerrKind {
    fn name(self) -> &'static str {
        match self {
            Self::Sonarr => "Sonarr",
            Self::Radarr => "Radarr",
        }
    }

    async fn list(
        self,
        client: &servarr_api::SeerrClient,
    ) -> Result<Vec<Server>, servarr_api::ApiError> {
        let server = |id: Option<f64>, hostname, port| Server {
            id: id.and_then(server_id),
            hostname,
            port,
        };
        Ok(match self {
            Self::Sonarr => client
                .list_sonarr()
                .await?
                .into_iter()
                .map(|s| server(s.id, s.hostname, s.port))
                .collect(),
            Self::Radarr => client
                .list_radarr()
                .await?
                .into_iter()
                .map(|s| server(s.id, s.hostname, s.port))
                .collect(),
        })
    }

    async fn delete(
        self,
        client: &servarr_api::SeerrClient,
        id: i32,
    ) -> Result<(), servarr_api::ApiError> {
        match self {
            Self::Sonarr => client.delete_sonarr(id).await,
            Self::Radarr => client.delete_radarr(id).await,
        }
    }
}

/// Remove one registered server (Sonarr or Radarr) matching `app_hostname:port` from Seerr.
/// Returns `true` when a server was removed so the caller publishes the Normal event.
pub(super) async fn seerr_remove_server(
    seerr_client: &servarr_api::SeerrClient,
    app: &ServarrApp,
    app_hostname: &str,
    port: i32,
    kind: SeerrKind,
) -> Result<bool, CleanupFailure> {
    let listed = kind.list(seerr_client).await;
    let hint = listed
        .as_ref()
        .err()
        .map_or("", super::seerr_sync::key_hint);
    let existing = listed
        .cleanup_map_err_transient(
            &format!("failed to list Seerr {} servers", kind.name()),
            |e| e.log_summary(),
        )
        .map_err(|mut failure| {
            if !hint.is_empty() {
                failure.tenant_msg =
                    servarr_api::TenantSafeMessage::new(format!("Seerr refuses the key{hint}"));
            }
            failure
        })?;
    if let Some(registered) = existing
        .iter()
        .find(|s| s.hostname == app_hostname && s.port == f64::from(port))
    {
        let Some(id) = registered.id else {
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
