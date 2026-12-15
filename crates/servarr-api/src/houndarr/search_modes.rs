//! The search modes of a new Houndarr instance (#794).

/// Which searches Houndarr runs for an instance. All are on by default, because Houndarr
/// does nothing for an instance with no search mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoundarrSearchModes {
    pub missing: bool,
    pub cutoff: bool,
    pub upgrade: bool,
    /// `None` leaves the field out, so Houndarr uses its own default.
    pub batch_size: Option<u32>,
    pub hourly_cap: Option<u32>,
    pub sonarr_search_mode: Option<&'static str>,
}

impl Default for HoundarrSearchModes {
    fn default() -> Self {
        Self {
            missing: true,
            cutoff: true,
            upgrade: true,
            batch_size: None,
            hourly_cap: None,
            sonarr_search_mode: None,
        }
    }
}

impl HoundarrSearchModes {
    /// The form fields of the enabled modes and of the set values. Houndarr reads an absent
    /// mode as disabled, and an absent value as its default.
    pub(super) fn form_fields(self) -> impl Iterator<Item = (&'static str, String)> {
        let modes = [
            ("missing_enabled", self.missing),
            ("cutoff_enabled", self.cutoff),
            ("upgrade_enabled", self.upgrade),
        ]
        .into_iter()
        .filter(|&(_, enabled)| enabled)
        .map(|(field, _)| (field, "on".to_string()));
        let values = [
            ("batch_size", self.batch_size.map(|v| v.to_string())),
            ("hourly_cap", self.hourly_cap.map(|v| v.to_string())),
            (
                "sonarr_search_mode",
                self.sonarr_search_mode.map(str::to_string),
            ),
        ]
        .into_iter()
        .filter_map(|(field, value)| value.map(|v| (field, v)));
        modes.chain(values)
    }
}

#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::prelude::*;
    use std::collections::HashSet;

    proptest! {
        #[test]
        fn there_is_one_field_for_each_set_value(
            missing: bool,
            cutoff: bool,
            upgrade: bool,
            batch_size: Option<u32>,
            hourly_cap: Option<u32>,
            sonarr in prop::option::of(Just("episode")),
        ) {
            let modes = HoundarrSearchModes {
                missing,
                cutoff,
                upgrade,
                batch_size,
                hourly_cap,
                sonarr_search_mode: sonarr,
            };
            let fields: Vec<_> = modes.form_fields().collect();
            let names: HashSet<_> = fields.iter().map(|(name, _)| *name).collect();
            let set = [
                missing,
                cutoff,
                upgrade,
                batch_size.is_some(),
                hourly_cap.is_some(),
                sonarr.is_some(),
            ];
            prop_assert_eq!(fields.len(), set.iter().filter(|on| **on).count());
            prop_assert_eq!(names.len(), fields.len());
        }
    }
}
