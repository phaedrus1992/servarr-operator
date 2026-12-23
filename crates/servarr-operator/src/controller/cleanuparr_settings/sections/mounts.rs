//! The mount check of the orphaned files section.

use std::path::Path;

use serde_json::Value;
use servarr_crds::{AppDefaults, ServarrApp};

use super::super::{Failure, failure};

/// The mount paths of the Cleanuparr volumes that can hold downloads: every volume except
/// the config volume.
pub(super) fn data_mounts(app: &ServarrApp) -> Result<Vec<String>, Failure> {
    let defaults = AppDefaults::try_for_app(&app.spec.app).map_err(|e| {
        failure(
            "ServiceUnavailable",
            format!("failed to load app defaults: {e}"),
        )
    })?;
    let persistence = defaults.resolve_persistence(app).map_err(|e| {
        failure(
            "ServiceUnavailable",
            format!("failed to resolve the volumes: {e}"),
        )
    })?;
    Ok(persistence
        .volumes
        .iter()
        .filter(|v| v.name != "config")
        .map(|v| v.mount_path.clone())
        .chain(persistence.nfs_mounts.iter().map(|m| m.mount_path.clone()))
        .collect())
}

/// The first scan or quarantine directory of the document that is outside every mount.
pub(super) fn outside_mounts(doc: &Value, mounts: &[String]) -> Option<String> {
    let inside = |dir: &str| {
        let path = Path::new(dir);
        // A '..' component can escape the mount, so the path is not inside.
        if path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return false;
        }
        mounts.iter().any(|m| path.starts_with(m))
    };
    let scan = doc.get("scanDirectories")?.as_array()?;
    let quarantine = doc.get("orphanedDirectory").and_then(Value::as_str);
    scan.iter()
        .filter_map(Value::as_str)
        .chain(quarantine)
        .find(|dir| !inside(dir))
        .map(str::to_owned)
}

#[cfg(test)]
mod mount_properties {
    use super::*;
    use proptest::prelude::*;

    fn outside(dir: &str) -> bool {
        let doc = serde_json::json!({ "scanDirectories": [dir] });
        outside_mounts(&doc, &["/data".to_string()]).is_some()
    }

    proptest! {
        #[test]
        fn only_a_directory_under_the_mount_is_inside(
            names in proptest::collection::vec("[a-z]{1,4}", 1..4),
            suffix in "[a-z]{1,4}",
        ) {
            let tail = names.join("/");
            let under = format!("/data/{tail}");
            let escape = format!("/data/{tail}/../{suffix}");
            let sibling = format!("/data{suffix}/{tail}");
            prop_assert!(!outside(&under), "{under}");
            prop_assert!(outside(&escape), "{escape}");
            prop_assert!(outside(&sibling), "{sibling}");
        }
    }
}
