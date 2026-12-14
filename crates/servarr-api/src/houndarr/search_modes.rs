//! The search modes of a new Houndarr instance (#794).

/// Which searches Houndarr runs for an instance. All are on by default, because Houndarr
/// does nothing for an instance with no search mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoundarrSearchModes {
    pub missing: bool,
    pub cutoff: bool,
    pub upgrade: bool,
}

impl Default for HoundarrSearchModes {
    fn default() -> Self {
        Self {
            missing: true,
            cutoff: true,
            upgrade: true,
        }
    }
}

impl HoundarrSearchModes {
    /// The form fields of the enabled modes. Houndarr reads an absent field as disabled.
    pub(super) fn form_fields<'a>(self) -> impl Iterator<Item = (&'static str, &'a str)> {
        [
            ("missing_enabled", self.missing),
            ("cutoff_enabled", self.cutoff),
            ("upgrade_enabled", self.upgrade),
        ]
        .into_iter()
        .filter_map(|(field, enabled)| enabled.then_some((field, "on")))
    }
}
