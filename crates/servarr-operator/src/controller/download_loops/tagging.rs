//! The `looping` tag on the parent of each detected item (#933).

use std::collections::BTreeSet;

use servarr_api::{ApiError, ServarrClient};
use servarr_crds::AppType;

use super::{LOOPING_TAG_LABEL, LoopEntry};

/// The item that holds the tag.
#[derive(Debug, Clone, Copy)]
enum ParentKind {
    Series,
    Movie,
    Artist,
}

impl ParentKind {
    /// Each app type is listed, so that a new one does not compile until it has an answer.
    fn of(app_type: &AppType) -> Result<Self, String> {
        match app_type {
            AppType::Sonarr => Ok(Self::Series),
            AppType::Radarr => Ok(Self::Movie),
            AppType::Lidarr => Ok(Self::Artist),
            AppType::Prowlarr
            | AppType::Sabnzbd
            | AppType::Transmission
            | AppType::Tautulli
            | AppType::Seerr
            | AppType::Maintainerr
            | AppType::Jackett
            | AppType::Jellyfin
            | AppType::Plex
            | AppType::SshBastion
            | AppType::FileServer
            | AppType::Bazarr
            | AppType::Subgen
            | AppType::Unpackerr
            | AppType::Cleanuparr
            | AppType::Houndarr => Err(format!(
                "cannot tag looping items: {app_type} has no item to tag"
            )),
        }
    }
}

/// Sonarr tags the series, Radarr the movie, Lidarr the artist. The tag is added once per
/// unique parent, and every existing tag is kept.
///
/// One failed item does not stop the others. The error names each item that failed.
pub(super) async fn tag_looping_items(
    api: &ServarrClient,
    app_type: AppType,
    entries: &[LoopEntry],
) -> Result<(), String> {
    let kind = ParentKind::of(&app_type)?;
    let tag_id = api
        .ensure_tag(LOOPING_TAG_LABEL)
        .await
        .map_err(|e| e.log_summary())?;

    let mut failed = Vec::new();
    let mut parents = BTreeSet::new();
    for entry in entries {
        let id = entry.content_id;
        let parent = match kind {
            ParentKind::Series => api.episode_series_id(id).await,
            ParentKind::Movie => Ok(id),
            ParentKind::Artist => api.album_artist_id(id).await,
        };
        match parent {
            Ok(parent) => {
                parents.insert(parent);
            }
            Err(e) => failed.push(failure("look up the parent of item", id, &e)),
        }
    }
    for parent in parents {
        let added = match kind {
            ParentKind::Series => api.add_tag_to_series(parent, tag_id).await,
            ParentKind::Movie => api.add_tag_to_movie(parent, tag_id).await,
            ParentKind::Artist => api.add_tag_to_artist(parent, tag_id).await,
        };
        if let Err(e) = added {
            failed.push(failure("tag parent", parent, &e));
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("cannot {}", failed.join("; cannot ")))
    }
}

fn failure(action: &str, id: i32, error: &ApiError) -> String {
    format!("{action} {id}: {}", error.log_summary())
}
