//! Adopt and manage Houndarr registrations for the *arr apps the operator
//! discovers (#924).
//!
//! Houndarr has no JSON API for instance settings, so the operator reads the
//! edit form and writes it back (see `HoundarrClient`). This module keeps a
//! mapping from each source app's Kubernetes UID to the Houndarr instance ID
//! that the operator created or adopted. A later reconcile then updates the
//! same instance instead of registering a duplicate.
//!
//! The mapping lives in a ConfigMap that the Houndarr app owns, so it is
//! garbage-collected with the app and survives an operator restart. A
//! name-only instance that the operator did not create stays unmanaged unless
//! `houndarrSync.adoptExistingRegistrations` is set and the instance matches
//! the app exactly. This module never logs a form payload, an API key, a
//! password, a cookie, or a CSRF value (design #794).

use kube::{Client, ResourceExt};
use servarr_api::{
    ApiError, CrossAppSync, HoundarrClient, InstanceForm, RegisteredArrInstance,
    RegisteredInstance, SearchModeFlags, TenantSafeMessage,
};
use servarr_crds::{AppType, ServarrApp};
use tracing::warn;

use super::DiscoveredApp;
use super::cross_app::{HOUNDARR_KINDS, failure_message, record_failure};

mod registration_map;
use registration_map::{RegistrationMap, read_map, write_map};

/// The three search modes the operator wants on a managed instance, or `None`
/// when the spec sets no `searchDefaults` (#924). A `None` leaves the modes of
/// an existing instance alone.
fn desired_flags(houndarr: &ServarrApp) -> Option<SearchModeFlags> {
    houndarr
        .spec
        .houndarr_sync
        .as_ref()
        .and_then(|sync| sync.search_defaults.as_ref())
        .map(|defaults| SearchModeFlags {
            missing: defaults.missing_enabled,
            cutoff: defaults.cutoff_enabled,
            upgrade: defaults.upgrade_enabled,
        })
}

/// The shared state of one Houndarr sync pass (#924).
///
/// Bundling the clients, the app, the mapping, and the collected results keeps
/// each helper within the positional-argument budget.
struct SyncContext<'a> {
    /// The Kubernetes client, for the registration ConfigMap.
    kube: &'a Client,
    /// The Houndarr app that owns the registration mapping.
    app: &'a ServarrApp,
    /// The logged-in Houndarr API client.
    houndarr: &'a HoundarrClient,
    map: RegistrationMap,
    /// The modes to apply to a managed instance, or `None` to leave them alone.
    desired: Option<SearchModeFlags>,
    /// Whether a name-only instance may be adopted (#924).
    adopt: bool,
    discovered: &'a [DiscoveredApp],
    failed: Vec<String>,
    unmanaged: Vec<String>,
}

impl SyncContext<'_> {
    /// Sync one *arr kind: list its Houndarr instances, then manage each
    /// discovered app of that kind.
    async fn sync_kind(&mut self, app_type: AppType, kind: &str) {
        let instances = match self.houndarr.list_instances(kind).await {
            Ok(instances) => instances,
            Err(e) => {
                let summary = e.log_summary();
                warn!(app = %self.app.name_any(), kind, error = %summary,
                    "failed to list Houndarr {kind} instances; skipping {kind} to prevent duplicates");
                self.failed.push(format!("{kind} list: {summary}"));
                return;
            }
        };
        for app in self.discovered.iter().filter(|a| a.app_type == app_type) {
            // The registration map is keyed on the uid.
            if app.uid.is_empty() {
                warn!(app = %app.name, kind, "app has no metadata.uid; skipping it in Houndarr");
                self.failed.push(format!(
                    "{kind} {}: no metadata.uid, so it was skipped",
                    app.name
                ));
                continue;
            }
            self.manage_app(app, kind, &instances).await;
        }
        self.report_orphans(kind, &instances);
    }

    /// Manage one discovered app: update a mapped instance, adopt or report a
    /// name-only one, or register a new one.
    async fn manage_app(
        &mut self,
        app: &DiscoveredApp,
        kind: &str,
        instances: &[RegisteredInstance],
    ) {
        if let Some(instance_id) = self.map.entries.get(&app.uid).copied()
            && !self.keep_mapping(app, kind, instances, instance_id).await
        {
            return;
        }
        // A name that matches more than one instance is refused, as in
        // find_instance_id, so the mapping never points at the wrong one.
        let mut same = instances.iter().filter(|i| i.name == app.name);
        let existing = same.next();
        if same.next().is_some() {
            self.failed.push(format!(
                "{kind} {}: Houndarr has more than one instance with this name; \
                 delete or rename the extras",
                app.name
            ));
            return;
        }
        match existing {
            Some(instance) => self.adopt_name_only(app, kind, instance).await,
            None => self.register_and_record(app, kind).await,
        }
    }

    /// Sync the mapped instance, or drop a stale mapping. Returns true when the
    /// app still needs adoption or registration.
    ///
    /// A deleted instance, or a reset Houndarr database, leaves a stale entry. A
    /// rename keeps the ID while no other instance holds the app name. A failed
    /// read keeps the mapping, so the next reconcile tries again.
    async fn keep_mapping(
        &mut self,
        app: &DiscoveredApp,
        kind: &str,
        instances: &[RegisteredInstance],
        instance_id: i64,
    ) -> bool {
        let named_elsewhere = instances.iter().any(|i| i.name == app.name);
        let live = match instances.iter().find(|i| i.id == instance_id) {
            Some(i) if i.name == app.name => {
                self.read_instance_url(app, kind, instance_id).await;
                true
            }
            Some(_) if !named_elsewhere => {
                match self.houndarr.get_instance_form(instance_id).await {
                    Ok(form) => {
                        let ours = self.renamed_is_ours(&form, app, kind);
                        if same_target(&form, app, kind) {
                            self.store_url(app, kind, app.base_url()).await;
                        }
                        ours
                    }
                    Err(e) => {
                        record_failure(
                            &mut self.failed,
                            "read the edit form of",
                            &app.name,
                            Some(e),
                        );
                        return false;
                    }
                }
            }
            _ => false,
        };
        if live {
            self.update_modes(app, instance_id).await;
            return false;
        }
        let id_exists = instances.iter().any(|i| i.id == instance_id);
        tracing::warn!(
            app = %app.name,
            instance_id,
            id_exists,
            named_elsewhere,
            "removing a Houndarr mapping: no instance has this ID, name, kind and URL together"
        );
        // The ID can belong to an unrelated instance of a reset Houndarr database. The report
        // only says that no app manages it, which is true in both cases (#1085).
        if id_exists {
            self.map.orphaned.insert(instance_id, kind.to_owned());
        }
        self.map.entries.remove(&app.uid);
        self.map.urls.remove(&app.uid);
        true
    }

    /// Record the address that the instance has, when the record is absent or is not the
    /// address of the app. The second case covers a user who corrects the instance.
    async fn read_instance_url(&mut self, app: &DiscoveredApp, kind: &str, instance_id: i64) {
        if self.map.urls.get(&app.uid) == Some(&app.base_url()) {
            return;
        }
        // A failed read leaves the record as it is, and the next pass reads again.
        let form = match self.houndarr.get_instance_form(instance_id).await {
            Ok(form) => form,
            Err(e) => {
                warn!(app = %app.name, instance_id, error = %e.log_summary(),
                    "cannot read the URL of a Houndarr instance");
                return;
            }
        };
        let (_, form_kind, url) = form.identity();
        if form_kind == kind {
            self.store_url(app, kind, url.to_owned()).await;
        }
    }

    /// Record the address of the instance of `app`, and write the map when it changed.
    async fn store_url(&mut self, app: &DiscoveredApp, kind: &str, url: String) {
        if self.map.urls.get(&app.uid) == Some(&url) {
            return;
        }
        self.map.urls.insert(app.uid.clone(), url);
        if let Err(e) = write_map(self.kube, self.app, &self.map).await {
            self.failed.push(format!("{kind} {}: {e}", app.name));
        }
    }

    /// Whether the renamed instance of a mapping belongs to `app`: it points at the app, or it
    /// still has the address that the operator mapped. The second case is reported, because
    /// the instance then points at an old address.
    fn renamed_is_ours(&mut self, form: &InstanceForm, app: &DiscoveredApp, kind: &str) -> bool {
        if same_target(form, app, kind) {
            return true;
        }
        let (_, form_kind, url) = form.identity();
        let ours = form_kind == kind && self.map.urls.get(&app.uid).is_some_and(|u| u == url);
        if ours {
            self.failed.push(format!(
                "{kind} {}: Houndarr instance {} has an old URL; set it to {} in Houndarr",
                app.name,
                form.instance_id(),
                app.base_url()
            ));
        }
        ours
    }

    /// Report each instance of one kind that lost its app and that Houndarr still lists
    /// (#1011). An instance that is gone, or that an app manages again, is dropped, and the
    /// next write of the map saves that.
    fn report_orphans(&mut self, kind: &str, instances: &[RegisteredInstance]) {
        // The map keeps the entries of deleted apps, so only a discovered app counts.
        let (entries, apps) = (&self.map.entries, self.discovered);
        let managed = |id: &i64| apps.iter().any(|a| entries.get(&a.uid) == Some(id));
        self.map.orphaned.retain(|id, orphan_kind| {
            if orphan_kind != kind {
                return true;
            }
            let Some(instance) = instances.iter().find(|i| i.id == *id) else {
                return false;
            };
            if managed(id) {
                return false;
            }
            self.unmanaged.push(format!(
                "{} (Houndarr id {id}, not managed by any app)",
                instance.name
            ));
            true
        });
    }

    /// Take over a name-only instance, or report it as unmanaged (#924).
    ///
    /// Adoption needs the flag, an exact name/type/URL match, and a unique
    /// upstream ID. The mapping is written before any settings write, so a
    /// failed update still leaves the instance managed on the next reconcile.
    async fn adopt_name_only(
        &mut self,
        app: &DiscoveredApp,
        kind: &str,
        instance: &RegisteredInstance,
    ) {
        // A pending UID marks a registration of the operator that lost its mapping.
        let lost = self.map.pending.contains(&app.uid) && !self.map.refused.contains(&app.uid);
        if !self.adopt && !lost {
            self.unmanaged.push(app.name.clone());
            return;
        }
        let form = match self.houndarr.get_instance_form(instance.id).await {
            Ok(form) => form,
            Err(e) => {
                record_failure(
                    &mut self.failed,
                    "read the edit form of",
                    &app.name,
                    Some(e),
                );
                return;
            }
        };
        if !identity_matches(&form, app, kind) {
            self.unmanaged.push(app.name.clone());
            return;
        }
        if let Err(e) = self.record(app, instance.id).await {
            self.failed.push(format!("{kind} {}: {e}", app.name));
            return;
        }
        self.update_modes(app, instance.id).await;
    }

    /// Register a new instance, then record its upstream ID (#924).
    ///
    /// The create form carries no ID, so the operator reads `/api/status`
    /// back and finds the new instance by name. A name that matches more than
    /// one instance is refused, so the mapping never points at the wrong one.
    async fn register_and_record(&mut self, app: &DiscoveredApp, kind: &str) {
        let instance = RegisteredArrInstance {
            name: app.name.clone(),
            base_url: app.base_url(),
            api_key: app.api_key.clone(),
        };
        // Saved before the create call, so a lost read-back or write is recovered.
        // A retry after a refusal stays marked until the create call returns (#1055).
        self.map.pending.insert(app.uid.clone());
        if let Err(e) = write_map(self.kube, self.app, &self.map).await {
            self.failed.push(format!("{kind} {}: {e}", app.name));
            return;
        }
        if let Err(e) = self.houndarr.register(kind, &instance).await {
            let refused = is_rejection(&e);
            record_failure(&mut self.failed, "register", &app.name, Some(e));
            self.mark_refused(app, kind, refused).await;
            return;
        }
        // A lost read-back after this point must still adopt the new instance.
        self.mark_refused(app, kind, false).await;
        let instance_id = match self.find_instance_id(kind, &app.name).await {
            Ok(Some(id)) => id,
            Ok(None) => {
                self.failed.push(format!(
                    "{kind} {}: Houndarr accepted the form but reports no instance",
                    app.name
                ));
                return;
            }
            Err(e) => {
                record_failure(&mut self.failed, "read back", &app.name, Some(e));
                return;
            }
        };
        if let Err(e) = self.record(app, instance_id).await {
            self.failed.push(format!("{kind} {}: {e}", app.name));
        }
    }

    /// Record whether Houndarr refused the last registration, so a same-name
    /// instance that a user creates later is not adopted (#1017). The map is
    /// written only when the answer changes.
    async fn mark_refused(&mut self, app: &DiscoveredApp, kind: &str, refused: bool) {
        let changed = if refused {
            self.map.refused.insert(app.uid.clone())
        } else {
            self.map.refused.remove(&app.uid)
        };
        if changed && let Err(e) = write_map(self.kube, self.app, &self.map).await {
            self.failed.push(format!("{kind} {}: {e}", app.name));
        }
    }

    /// Apply the desired modes to a managed instance, when the spec sets them
    /// and they differ from what the instance reports (#924).
    async fn update_modes(&mut self, app: &DiscoveredApp, instance_id: i64) {
        let Some(desired) = self.desired else {
            return;
        };
        if let Err(e) = self
            .houndarr
            .update_instance_search_modes(instance_id, desired)
            .await
        {
            record_failure(
                &mut self.failed,
                "update the search modes of",
                &app.name,
                Some(e),
            );
        }
    }

    /// Record the instance of one app in the mapping and write it out (#924).
    async fn record(&mut self, app: &DiscoveredApp, instance_id: i64) -> Result<(), String> {
        self.map.pending.remove(&app.uid);
        self.map.refused.remove(&app.uid);
        self.map.entries.insert(app.uid.clone(), instance_id);
        self.map.urls.insert(app.uid.clone(), app.base_url());
        write_map(self.kube, self.app, &self.map).await
    }

    /// Find the upstream ID of one instance by name, or `None` when the name
    /// is absent. A name that matches more than one instance is an error.
    async fn find_instance_id(&self, kind: &str, name: &str) -> Result<Option<i64>, ApiError> {
        let matches: Vec<i64> = self
            .houndarr
            .list_instances(kind)
            .await?
            .into_iter()
            .filter(|i| i.name == name)
            .map(|i| i.id)
            .collect();
        match matches.len() {
            0 => Ok(None),
            1 => Ok(Some(matches[0])),
            _ => Err(ApiError::UnexpectedPage(format!(
                "Houndarr reports {name} more than once; delete or rename the extras"
            ))),
        }
    }
}

/// Whether the edit form of an instance points at the discovered app. The name
/// is not compared, so a renamed instance still matches.
fn same_target(form: &InstanceForm, app: &DiscoveredApp, kind: &str) -> bool {
    let (_, form_kind, url) = form.identity();
    form_kind == kind && url == app.base_url()
}

/// Whether the edit form of an instance matches the discovered app exactly
/// (#924). Adoption needs the name, the kind, and the URL to all agree.
fn identity_matches(form: &InstanceForm, app: &DiscoveredApp, kind: &str) -> bool {
    let (name, _, _) = form.identity();
    name == app.name && same_target(form, app, kind)
}

/// Sync the discovered *arr apps into Houndarr, managing each registration
/// (#924). Returns the names of the instances that stay unmanaged, so the
/// caller can report `ExistingRegistrationUnmanaged`.
///
/// A failed list for one kind aborts that kind only, to avoid duplicate
/// registrations on a transient error. A failed register, adopt, or update for
/// one instance is logged and counted but does not abort the rest.
pub(super) async fn adopt_existing(
    client: &Client,
    houndarr_app: &ServarrApp,
    houndarr_client: &HoundarrClient,
    discovered: &[DiscoveredApp],
) -> Result<Vec<String>, TenantSafeMessage> {
    let sync_spec = houndarr_app
        .spec
        .houndarr_sync
        .as_ref()
        .ok_or_else(|| TenantSafeMessage::new("houndarrSync is not set"))?;
    let mut context = SyncContext {
        kube: client,
        app: houndarr_app,
        houndarr: houndarr_client,
        map: read_map(client, houndarr_app)
            .await
            .map_err(TenantSafeMessage::new)?,
        desired: desired_flags(houndarr_app),
        adopt: sync_spec.adopt_existing_registrations,
        discovered,
        failed: Vec::new(),
        unmanaged: Vec::new(),
    };
    for (app_type, kind) in HOUNDARR_KINDS {
        context.sync_kind(app_type.clone(), kind).await;
    }
    if !context.failed.is_empty() {
        let message = failure_message(context.failed.len() as u32, "Houndarr", &context.failed);
        return Err(TenantSafeMessage::new(message));
    }
    Ok(context.unmanaged)
}

/// Tell if the error proves that no instance was created. A timeout or a server
/// error does not, because Houndarr can still finish the request.
fn is_rejection(error: &ApiError) -> bool {
    match error {
        ApiError::Rejected(_) => true,
        // No request reached Houndarr.
        ApiError::Request(error) => error.is_connect(),
        ApiError::ApiResponse { status, .. } => (400..500).contains(status) && *status != 408,
        _ => false,
    }
}

#[cfg(test)]
#[path = "houndarr_adopt_tests.rs"]
mod tests;
