//! The address that the instance of a mapping has (#1044).
//!
//! The map records only an address of the app, so it holds no value that a user typed into
//! Houndarr. A renamed instance that still has the recorded address is the one of the app.

use super::*;

impl SyncContext<'_> {
    /// Check the address of the instance that has the name of the app. A record of the current
    /// address of the app needs no read of the edit form.
    pub(super) async fn check_named_url(
        &mut self,
        app: &DiscoveredApp,
        kind: &str,
        instance_id: i64,
    ) {
        if self.map.urls.get(&app.uid) == Some(&app.base_url()) {
            return;
        }
        match self.houndarr.get_instance_form(instance_id).await {
            Ok(form) => {
                self.check_url(&form, app, kind).await;
            }
            // The search mode update reports a lasting fault, and the next pass reads again.
            Err(e) => warn!(app = %app.name, kind, instance_id, error = %e.log_summary(),
                "cannot read the URL of a Houndarr instance, so no URL is recorded"),
        }
    }

    /// Whether the instance of `form` belongs to `app`: it points at the app, or it still has
    /// the address that the map records. The second case is reported, because the instance
    /// then points at an old address.
    pub(super) async fn check_url(
        &mut self,
        form: &InstanceForm,
        app: &DiscoveredApp,
        kind: &str,
    ) -> bool {
        if same_target(form, app, kind) {
            self.store_url(app, kind).await;
            return true;
        }
        let (_, form_kind, url) = form.identity();
        let ours = form_kind == kind && self.map.urls.get(&app.uid).is_some_and(|u| u == url);
        if ours {
            self.unmanaged.push(format!(
                "{} (Houndarr id {} has an old URL; set it to {})",
                app.name,
                form.instance_id(),
                app.base_url()
            ));
        }
        ours
    }

    /// Record the address of the app for its instance, and write the map when it changed.
    async fn store_url(&mut self, app: &DiscoveredApp, kind: &str) {
        let url = app.base_url();
        if self.map.urls.get(&app.uid) == Some(&url) {
            return;
        }
        self.map.urls.insert(app.uid.clone(), url);
        if let Err(e) = write_map(self.kube, self.app, &self.map).await {
            self.failed.push(format!("{kind} {}: {e}", app.name));
        }
    }
}
