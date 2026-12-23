//! The `looping` tag on the parent of each detected item (#933).

use std::collections::BTreeSet;

use servarr_api::{ApiError, ServarrClient};
use servarr_crds::AppType;

use super::{LOOPING_TAG_LABEL, LoopEntry};

/// Sonarr tags the series, Radarr the movie, Lidarr the artist. The tag is added once per
/// unique parent, and every existing tag is kept.
///
/// One failed item does not stop the others. The error names each item that failed.
pub(super) async fn tag_looping_items(
    api: &ServarrClient,
    app_type: AppType,
    entries: &[LoopEntry],
) -> Result<(), String> {
    let tag_id = api
        .ensure_tag(LOOPING_TAG_LABEL)
        .await
        .map_err(|e| e.log_summary())?;

    let mut failed = Vec::new();
    let mut parents = BTreeSet::new();
    for entry in entries {
        let id = entry.content_id;
        let parent = match app_type {
            AppType::Sonarr => api.episode_series_id(id).await,
            AppType::Radarr => Ok(id),
            AppType::Lidarr => api.album_artist_id(id).await,
            _ => return Ok(()),
        };
        match parent {
            Ok(parent) => {
                parents.insert(parent);
            }
            Err(e) => failed.push(failure("look up the parent of item", id, &e)),
        }
    }
    for parent in parents {
        let added = match app_type {
            AppType::Sonarr => api.add_tag_to_series(parent, tag_id).await,
            AppType::Radarr => api.add_tag_to_movie(parent, tag_id).await,
            _ => api.add_tag_to_artist(parent, tag_id).await,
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
