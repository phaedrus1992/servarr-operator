//! Remove a deleted app from one Prowlarr or Seerr.
//!
//! One failed instance does not stop the others. A missing API key Secret and a registration
//! that is already absent count as complete. Each other failure keeps the finalizer.

use kube::runtime::events::{EventType, Recorder};
use kube::{Client, ResourceExt};
use servarr_api::TenantSafeMessage;
use servarr_crds::{AppDefaults, AppType, ServarrApp, ServiceSpec};
use tracing::{info, warn};

use super::cleanup_classify::{CleanupFailure, CleanupMapErr, CleanupSeverity, cleanup_err_new};
use super::cleanup_events::publish_cleanup_normal;
use super::cleanup_seerr_kinds::{SeerrKind, seerr_remove_server};
use super::{TenantEvent, publish_event};

/// The deleted app, and what a cleanup call needs.
pub(super) struct Deleted<'a> {
    pub(super) client: &'a Client,
    pub(super) app: &'a ServarrApp,
    pub(super) namespace: &'a str,
    pub(super) recorder: &'a Recorder,
    pub(super) obj_ref: &'a k8s_openapi::api::core::v1::ObjectReference,
    pub(super) base_url_override: Option<&'a str>,
}

/// The name of an instance, with its namespace when that is not the namespace of the app.
fn label(app: &ServarrApp, instance: &ServarrApp) -> String {
    match instance.namespace() {
        Some(ns) if Some(&ns) != app.namespace().as_ref() => {
            format!("{ns}/{}", instance.name_any())
        }
        _ => instance.name_any(),
    }
}

/// Log a failed instance. The kept failure names each instance that must hold the finalizer.
pub(super) fn keep_first(
    kept: &mut Option<CleanupFailure>,
    outcome: Result<(), CleanupFailure>,
    app: &ServarrApp,
    instance: &ServarrApp,
) {
    let Err(mut failure) = outcome else {
        return;
    };
    let name = label(app, instance);
    warn!(app = %app.name_any(), instance = %name, error = %failure.error,
        "cleanup of one instance failed");
    failure.tenant_msg = TenantSafeMessage::new(format!("{name}: {}", failure.tenant_msg));
    match kept {
        None => *kept = Some(failure),
        Some(first) if first.severity == CleanupSeverity::Terminal => *first = failure,
        Some(first) if failure.severity == CleanupSeverity::Transient => {
            first.tenant_msg =
                TenantSafeMessage::new(format!("{}; {}", first.tenant_msg, failure.tenant_msg));
        }
        Some(_) => {}
    }
}

/// `None` when the target of a delete is already absent.
fn tolerate_absent<T>(
    outcome: Result<T, CleanupFailure>,
    instance: &str,
) -> Result<Option<T>, CleanupFailure> {
    match outcome {
        Ok(value) => Ok(Some(value)),
        Err(failure) if failure.severity == CleanupSeverity::Terminal => {
            info!(%instance, error = %failure.error, "the registration is already absent");
            Ok(None)
        }
        Err(failure) => Err(failure),
    }
}

impl Deleted<'_> {
    /// The API key and the service of `instance`, or `None` when it names no key Secret.
    async fn connect(
        &self,
        kind: &str,
        instance: &ServarrApp,
    ) -> Result<Option<(String, String)>, CleanupFailure> {
        let name = label(self.app, instance);
        let Some(secret) = instance.spec.api_key_secret.as_deref() else {
            self.skipped(&name, "that app has no apiKeySecret").await;
            return Ok(None);
        };
        let ns = instance
            .namespace()
            .unwrap_or_else(|| self.namespace.into());
        let read = servarr_api::read_secret_key(self.client, &ns, secret, "api-key")
            .await
            .cleanup_map_err(&format!("failed to read {kind} API key of {name}"), |e| {
                e.log_summary()
            })
            .map_err(|mut failure| {
                // The cause can name a Secret, which the owner of another namespace must not see.
                if instance.namespace() != self.app.namespace() {
                    failure.tenant_msg = TenantSafeMessage::new("cannot read its API key");
                }
                failure
            });
        let key = match read {
            Ok(key) => key,
            // A missing Secret does not show that the registration is gone.
            Err(failure) if failure.severity == CleanupSeverity::Terminal => {
                // The owner of another namespace must not learn of its Secrets.
                let why = if instance.namespace() == self.app.namespace() {
                    "its API key Secret does not exist"
                } else {
                    "its API key cannot be read"
                };
                self.skipped(&name, why).await;
                return Err(failure);
            }
            Err(failure) => return Err(failure),
        };
        let url = match self.base_url_override {
            Some(url) => url.to_owned(),
            None => {
                let port = service_of(instance)?.url_port();
                let service = servarr_resources::common::service_name(instance);
                format!("http://{service}.{ns}.svc:{port}")
            }
        };
        Ok(Some((url, key)))
    }

    /// Tell the tenant that a registration stays, because the operator cannot reach it.
    async fn skipped(&self, instance: &str, why: &str) {
        let app = self.app.name_any();
        warn!(%app, %instance, why, "the registration can stay");
        let note = TenantSafeMessage::new(format!(
            "{app} can still be registered in {instance}, because {why}. Check it by hand."
        ));
        let event = TenantEvent {
            type_: EventType::Warning,
            reason: "CleanupSkipped",
            note,
            action: "Finalize",
        };
        publish_event(self.recorder, self.obj_ref, event).await;
    }

    async fn publish(&self, reason: &'static str, from: &str) {
        publish_cleanup_normal(
            self.recorder,
            self.obj_ref,
            reason,
            TenantSafeMessage::new(format!("Removed {} from {from}", self.app.name_any())),
        )
        .await;
    }

    /// Delete the Prowlarr application that holds `app_url`.
    pub(super) async fn remove_from_prowlarr(
        &self,
        prowlarr: &ServarrApp,
        app_url: &str,
    ) -> Result<(), CleanupFailure> {
        let Some((url, key)) = self.connect("Prowlarr", prowlarr).await? else {
            return Ok(());
        };
        let name = label(self.app, prowlarr);
        let client = servarr_api::ProwlarrClient::new(&url, &key)
            .cleanup_map_err("failed to create Prowlarr client", |e| e.log_summary())?;
        let existing = client.list_applications().await.cleanup_map_err_transient(
            &format!("failed to list the applications of {name}"),
            |e| e.log_summary(),
        )?;
        let Some(registered) = existing.iter().find(|a| {
            a.fields
                .iter()
                .any(|f| f.name == "baseUrl" && f.value.as_str() == Some(app_url))
        }) else {
            return Ok(());
        };
        let Some(id) = registered.id else {
            // Deleting id 0 would address the wrong application, and the 404 that
            // follows classifies as Terminal, which would release the finalizer and
            // leave the real registration behind. Fail Transient instead.
            return Err(cleanup_err_new(
                format!("the Prowlarr application for {app_url} has no id"),
                "failed to remove the Prowlarr registration",
            ));
        };
        info!(app = %self.app.name_any(), instance = %name, prowlarr_app_id = id,
            "removing app from Prowlarr on deletion");
        let deleted = client.delete_application(id).await.cleanup_map_err(
            &format!("failed to delete Prowlarr application {id} of {name}"),
            |e| e.log_summary(),
        );
        if tolerate_absent(deleted, &name)?.is_some() {
            self.publish("ProwlarrCleanup", &format!("Prowlarr {name}"))
                .await;
        }
        Ok(())
    }

    /// Delete the Sonarr or Radarr server of `hostname:port` from one Seerr.
    pub(super) async fn remove_from_seerr(
        &self,
        seerr: &ServarrApp,
        hostname: &str,
        port: i32,
    ) -> Result<(), CleanupFailure> {
        // Seerr holds Sonarr and Radarr servers only, so another app needs no call.
        let kind = match self.app.spec.app {
            AppType::Sonarr => SeerrKind::Sonarr,
            AppType::Radarr => SeerrKind::Radarr,
            _ => return Ok(()),
        };
        let Some((url, key)) = self.connect("Seerr", seerr).await? else {
            return Ok(());
        };
        let client = servarr_api::SeerrClient::new(&url, &key);
        let removed = seerr_remove_server(&client, self.app, hostname, port, kind).await;
        if tolerate_absent(removed, &label(self.app, seerr))? == Some(true) {
            let from = format!("Seerr {}", label(self.app, seerr));
            self.publish("SeerrCleanup", &from).await;
        }
        Ok(())
    }
}

/// The service of an instance, from its spec or the defaults of its type.
fn service_of(instance: &ServarrApp) -> Result<ServiceSpec, CleanupFailure> {
    if let Some(service) = instance.spec.service.as_ref() {
        return Ok(service.clone());
    }
    AppDefaults::try_for_app(&instance.spec.app)
        .map(|defaults| defaults.service)
        .map_err(|e| cleanup_err_new(e, "failed to load app defaults"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> ServarrApp {
        ServarrApp::new(name, Default::default())
    }

    fn failure(terminal: bool) -> CleanupFailure {
        let mut failure = cleanup_err_new("cause".to_string(), "it failed");
        if terminal {
            failure.severity = CleanupSeverity::Terminal;
        }
        failure
    }

    proptest::proptest! {
        #[test]
        fn a_transient_failure_of_any_instance_holds_the_finalizer(
            outcomes in proptest::collection::vec(proptest::option::of(proptest::bool::ANY), 0..6),
        ) {
            let mut kept = None;
            for (i, outcome) in outcomes.iter().enumerate() {
                let outcome = outcome.map_or(Ok(()), |terminal| Err(failure(terminal)));
                keep_first(&mut kept, outcome, &app("sonarr"), &app(&format!("p{i}")));
            }

            let transient: Vec<usize> = (0..outcomes.len())
                .filter(|i| outcomes[*i] == Some(false))
                .collect();
            let held = kept
                .as_ref()
                .is_some_and(|k| k.severity == CleanupSeverity::Transient);
            proptest::prop_assert_eq!(held, !transient.is_empty());
            proptest::prop_assert_eq!(kept.is_some(), outcomes.iter().any(Option::is_some));
            if let Some(kept) = kept {
                for i in transient {
                    let named = format!("p{i}: ");
                    proptest::prop_assert!(kept.tenant_msg.to_string().contains(&named));
                }
            }
        }
    }
}
