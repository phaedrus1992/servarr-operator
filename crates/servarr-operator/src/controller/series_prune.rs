//! Find the apps that are gone, so that their metric series can be removed (#835, #928).
//!
//! The watcher sends no `Delete` for an app that was deleted while the watch was down. It only
//! leaves that app out of the next list.

use std::collections::{HashMap, HashSet};

use kube::ResourceExt;
use kube::runtime::watcher::Event;
use servarr_crds::ServarrApp;

type Key = (String, String);

fn key(app: &ServarrApp) -> Key {
    (app.namespace().unwrap_or_default(), app.name_any())
}

#[derive(Debug, Default)]
pub(super) struct SeenApps {
    apps: HashMap<Key, ServarrApp>,
    listed: HashSet<Key>,
}

impl SeenApps {
    /// Returns the apps that this event shows to be gone.
    pub(super) fn gone(&mut self, event: &Event<ServarrApp>) -> Vec<ServarrApp> {
        match event {
            Event::Init => self.listed.clear(),
            Event::InitApply(app) => {
                self.listed.insert(key(app));
                self.apps.insert(key(app), app.clone());
            }
            Event::InitDone => return self.drop_unlisted(),
            Event::Apply(app) => {
                self.apps.insert(key(app), app.clone());
            }
            Event::Delete(app) => {
                self.apps.remove(&key(app));
                return vec![app.clone()];
            }
        }
        Vec::new()
    }

    fn drop_unlisted(&mut self) -> Vec<ServarrApp> {
        let listed = std::mem::take(&mut self.listed);
        let unlisted: Vec<Key> = self
            .apps
            .keys()
            .filter(|key| !listed.contains(*key))
            .cloned()
            .collect();
        unlisted
            .iter()
            .filter_map(|key| self.apps.remove(key))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use servarr_crds::{AppType, ServarrAppSpec};

    fn app(name: &str) -> ServarrApp {
        ServarrApp::new(
            name,
            ServarrAppSpec {
                app: AppType::Sonarr,
                ..Default::default()
            },
        )
    }

    fn names(apps: &[ServarrApp]) -> Vec<String> {
        apps.iter().map(ResourceExt::name_any).collect()
    }

    proptest::proptest! {
        #[test]
        fn after_each_list_the_tracked_apps_are_the_listed_apps(
            lists in proptest::collection::vec(proptest::collection::btree_set(0u8..6, 0..6), 1..6)
        ) {
            let mut seen = SeenApps::default();
            let mut before = std::collections::BTreeSet::new();
            for list in lists {
                seen.gone(&Event::Init);
                for id in &list {
                    seen.gone(&Event::InitApply(app(&id.to_string())));
                }
                let mut gone = names(&seen.gone(&Event::InitDone));
                gone.sort();
                let expected: Vec<String> =
                    before.difference(&list).map(ToString::to_string).collect();
                proptest::prop_assert_eq!(gone, expected);
                before = list;
            }
        }
    }

    #[test]
    fn an_app_that_a_new_list_leaves_out_is_gone() {
        let mut seen = SeenApps::default();
        for event in [
            Event::Init,
            Event::InitApply(app("kept")),
            Event::InitApply(app("missed")),
            Event::InitDone,
        ] {
            assert!(seen.gone(&event).is_empty());
        }
        seen.gone(&Event::Init);
        seen.gone(&Event::InitApply(app("kept")));
        assert_eq!(names(&seen.gone(&Event::InitDone)), ["missed"]);
    }

    #[test]
    fn a_deleted_app_is_gone_one_time() {
        let mut seen = SeenApps::default();
        seen.gone(&Event::Apply(app("a")));
        assert_eq!(names(&seen.gone(&Event::Delete(app("a")))), ["a"]);
        seen.gone(&Event::Init);
        assert!(seen.gone(&Event::InitDone).is_empty());
    }
}
