//! The child apps that a `MediaStack` makes, or why the operator refuses the stack.

use std::collections::HashSet;

use servarr_crds::{AppType, MediaStackSpec, NfsServerSpec, ServarrAppSpec};

use crate::webhook::check_nfs_spec;

/// The reason and the message of the `Valid` condition of a refused stack.
pub(super) type Refusal = (&'static str, String);

/// One child app: its name, its spec, its type and its tier.
pub(super) type Child = (String, ServarrAppSpec, AppType, u8);

/// The `MediaStack` webhook fails open, and a child app takes no `spec.nfs.storageSize`.
pub(super) fn check_nfs(stack: &MediaStackSpec) -> Result<(), Refusal> {
    let mut problems = Vec::new();
    if let Some(ref nfs) = stack.nfs {
        check_nfs_spec(nfs, &mut problems);
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(("InvalidNfs", problems.join("; ")))
}

/// Expand the enabled apps, and their 4K instances.
pub(super) fn expand_apps(
    stack: &MediaStackSpec,
    name: &str,
    namespace: &str,
    nfs: Option<&NfsServerSpec>,
) -> Result<Vec<Child>, Refusal> {
    let mut expanded = Vec::new();
    let mut seen = HashSet::new();
    for app in stack.apps.iter().filter(|app| app.enabled) {
        let pairs = app
            .expand(name, namespace, stack.defaults.as_ref(), nfs)
            .map_err(|message| ("InvalidSplit4k", message))?;
        for (child_name, spec) in pairs {
            if !seen.insert(child_name.clone()) {
                let message = format!("Duplicate app+instance: {child_name}");
                return Err(("DuplicateApp", message));
            }
            let app_type = spec.app.clone();
            expanded.push((child_name, spec, app_type, app.app.tier()));
        }
    }
    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(apps: &[(&str, Option<&str>, bool)]) -> MediaStackSpec {
        let apps: Vec<_> = apps
            .iter()
            .map(|(app, instance, enabled)| {
                serde_json::json!({ "app": app, "instance": instance, "enabled": enabled })
            })
            .collect();
        serde_json::from_value(serde_json::json!({ "apps": apps })).expect("stack")
    }

    #[test]
    fn a_duplicate_app_and_instance_is_refused() {
        let twice = stack(&[("Radarr", None, true), ("Radarr", None, true)]);

        let refusal = expand_apps(&twice, "media", "test", None)
            .map(|_| ())
            .expect_err("two children of one name");

        assert_eq!(refusal.0, "DuplicateApp");
    }

    proptest::proptest! {
        #[test]
        fn the_children_are_the_enabled_apps_with_unique_names(
            apps in proptest::collection::vec(
                (
                    proptest::sample::select(vec!["Radarr", "Sonarr"]),
                    proptest::sample::select(vec![None, Some("a"), Some("b")]),
                    proptest::bool::ANY,
                ),
                0..6,
            ),
        ) {
            let enabled: Vec<_> = apps.iter().filter(|a| a.2).map(|a| (a.0, a.1)).collect();
            let unique: HashSet<_> = enabled.iter().collect();

            let outcome = expand_apps(&stack(&apps), "media", "test", None);

            proptest::prop_assert_eq!(outcome.is_ok(), unique.len() == enabled.len());
            if let Ok(children) = outcome {
                proptest::prop_assert_eq!(children.len(), enabled.len());
            }
        }
    }
}
